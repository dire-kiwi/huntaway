//! Bringing a branch up to date with what it lands after: once that was merged, and when it was itself restacked.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use tokio::sync::watch;

use super::base::{account, keep_starts, project_of, remote_base};
use super::changes::start_ref;
use super::rebase::{Conflicted, Remote, conflict, move_branch, push, rebase};
use super::run::git;
use super::start::set_merge_base;
use super::uncommitted::uncommitted;
use super::upstream::{self, Note, compare_ref, upstream};
use super::{stacks, worktrees};
use crate::app::{App, Inner, spawn};
use crate::contract::types::*;
use crate::error::Res;
use crate::github::stacks::{self as on_github, Restacked as ByGithub};
use crate::platform::changes::{Actor, Change};
use crate::platform::lock::Lock;
use crate::platform::row::Rows;
use crate::platform::text::plural;
use crate::prompts::restack::{RestackFacts, restack};
use crate::tasks;
use crate::tasks::lanes::{is_merged, stacked_below, stacked_levels};
use crate::tasks::repo::{self, Edit, put};

/// How many of a task's restacks aren't over yet; who waits for the last one hears of it by this going away.
type Waiting = (usize, watch::Sender<()>);
/// The restacks asked for and not over yet, by task.
#[derive(Default)]
pub struct Pending(Mutex<HashMap<String, Waiting>>);
impl Pending {
    fn add(&self, id: &str) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).entry(id.to_owned()).or_default().0 += 1;
    }
    fn over(&self, id: &str) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(p) = all.get_mut(id) {
            p.0 -= 1;
            if p.0 == 0 {
                all.remove(id);
            }
        }
    }
    fn waiter(&self, id: &str) -> Option<watch::Receiver<()>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).get(id).map(|p| p.1.subscribe())
    }
}
/// One restack, over once this is dropped.
struct Asked(App, String);
impl Drop for Asked {
    fn drop(&mut self) {
        self.0.restacks.over(&self.1);
    }
}

/// Until no restack of the task is going on.
pub async fn settled(app: &App, task: &str) {
    if let Some(mut over) = app.restacks.waiter(task) {
        // Its sender goes with the last restack.
        while over.changed().await.is_ok() {}
    }
}

enum Done {
    /// It's where it goes; whether its commits are new ones.
    On {
        moved: bool,
    },
    /// An agent is at work there: once it's done.
    Later,
    Not(Conflicted),
}
impl From<Conflicted> for Done {
    fn from(c: Conflicted) -> Self {
        Self::Not(c)
    }
}

fn say(app: &Inner, id: &str, level: &'static str, text: String, detail: &str) {
    worktrees::note(app, id, &Note::new(level, text).with(detail));
}
async fn write(app: &App, id: &str, set: impl FnOnce(&mut Edit)) -> Option<Task> {
    let decide = |t: &Task| {
        let mut edit = Edit::of(t);
        set(&mut edit);
        Some(edit)
    };
    tasks::change(app, id, Actor::Board, decide).await.ok()
}
async fn not_due(app: &App, id: &str) -> Done {
    write(app, id, |edit| put!(edit.restack = None)).await;
    Done::On { moved: false }
}

/// Restacks one task's branch. Its repository's restacks and its worktree are held.
async fn restack_one(app: &App, id: &str) -> Res<Done> {
    let nothing = Done::On { moved: false };
    let Some((t, project, onto, below)) = app.read(|c| {
        let Some(t) = repo::get(c, id)?.filter(|t| t.restack.is_some() && t.status != Status::Done) else { return Ok(None) };
        let Some(project) = project_of(c, &t)? else { return Ok(None) };
        let onto = stacks::base(c, &t, Some(&project))?;
        let below = stacked_below(&repo::project_tasks(c, &project.id)?, &t).and_then(|l| l.task.cloned());
        Ok(Some((t, project, onto, below)))
    })?
    else {
        return Ok(nothing);
    };
    if t.running || worktrees::agent_in(app, id)? {
        return Ok(Done::Later);
    }
    let dir = app.config.expand(&project.repo_path);
    let g = git(app, &dir);
    let (Some(branch), Some(onto)) = (t.branch.as_deref(), onto) else { return Ok(not_due(app, id).await) };
    let account = account(app, &t)?;
    let account = account.as_deref();
    let local = format!("refs/heads/{branch}");
    let Some(head) = g.commit(&local).await else { return Ok(not_due(app, id).await) };

    let tracked = upstream(g, branch).await;
    let elsewhere = tracked.as_ref().filter(|u| u.remote != "." && u.merge != local);
    let up = tracked.as_ref().filter(|u| u.remote != "." && u.merge == local);
    let pushed = match up {
        Some(up) => g.commit(&up.tracking).await,
        None => None,
    };
    let mut by_github = None;
    if let (Some(stack), Some(pushed), Some(below)) = (t.github_stack, &pushed, &below)
        && (is_merged(below) || below.github_stack == Some(stack))
    {
        by_github = Some(on_github::restacked(app, &t, &dir, pushed, &onto).await);
        if worktrees::agent_in(app, id)? {
            return Ok(Done::Later);
        }
    }
    if let Some(up) = upstream(g, &onto).await
        && let Err(why) = upstream::fetch(g, &up, account).await
    {
        say(app, id, "warning", format!("Couldn't fetch {onto}; restacking onto the copy fetched before"), &why);
    }
    let Some(tip) = g.commit(&compare_ref(g, &onto).await).await else {
        return Ok(conflict(format!("{onto} isn't in the repository")).into());
    };
    if let Some(u) = elsewhere {
        say(app, id, "warning", format!("Not pushing {branch} to {} on {}, which it tracks: that's another branch", u.merge, u.remote), "");
    }
    let mut remote_head = None;
    if let Some(up) = up {
        if let Err(why) = upstream::fetch(g, up, account).await {
            say(app, id, "warning", format!("Couldn't fetch {branch}"), &why);
        }
        remote_head = g.commit(&up.tracking).await;
    }
    let at_github = match (&pushed, &remote_head) {
        (Some(pushed), Some(theirs)) if t.github_stack.is_some() && by_github != Some(ByGithub::Unstacked) && theirs != pushed => {
            g.is_ancestor(pushed, &head).await && (by_github == Some(ByGithub::Rebased) || g.is_ancestor(&tip, theirs).await)
        }
        _ => false,
    };
    if let (Some(theirs), Some(up)) = (&remote_head, up)
        && !at_github
        && !g.is_ancestor(theirs, &head).await
    {
        return Ok(conflict(format!("its branch on {} has commits that aren't in {branch} here", up.remote)).into());
    }
    let wt = g.checked_out_in(&local).await;
    if let Some(wt) = &wt {
        match uncommitted(git(app, wt)).await {
            Err(why) => return Ok(conflict("its worktree couldn't be read").with(why).into()),
            Ok(files) if !files.is_empty() => return Ok(conflict("its worktree has uncommitted changes").into()),
            Ok(_) => {}
        }
    }

    let mut own = 0;
    let new_head = if at_github && let (Some(theirs), Some(pushed)) = (&remote_head, &pushed) {
        if *pushed == head { Ok(theirs.clone()) } else { rebase(g, pushed, &head, theirs).await }
    } else {
        let kept = g.commit(&start_ref(id)).await;
        let start = match &kept {
            Some(kept) if g.is_ancestor(kept, &head).await => Some(kept),
            _ => None,
        };
        let on_tip = g.is_ancestor(&tip, &head).await
            && match start {
                Some(start) => g.is_ancestor(start, &tip).await,
                None => true,
            };
        match (on_tip, start) {
            (true, _) => Ok(head.clone()),
            (false, Some(start)) => {
                own = g.says(&["rev-list", "--count", &format!("{start}..{head}")]).await.and_then(|n| n.parse().ok()).unwrap_or(0);
                rebase(g, start, &head, &tip).await
            }
            (false, None) if kept.is_none() => Err(conflict("where its own work starts isn't known (it has no start ref)")),
            (false, None) => Err(conflict("its branch no longer has the commit where its own work started")),
        }
    };
    let new_head = match new_head {
        Ok(new_head) => new_head,
        Err(c) => return Ok(c.into()),
    };
    if worktrees::agent_in(app, id)? {
        return Ok(Done::Later);
    }
    if g.commit(&local).await.as_ref() != Some(&head) {
        return Ok(conflict(format!("its branch {branch} moved while it was being restacked")).into());
    }
    let moved = new_head != head;
    if moved && let Err(why) = move_branch(g, wt.as_deref(), &local, &new_head, &head).await {
        return Ok(conflict(format!("its branch {branch} couldn't be moved")).with(why).into());
    }
    if let (Some(up), Some(theirs)) = (up, &remote_head)
        && *theirs != new_head
        && let Err(why) = push(g, &Remote { name: &up.remote, merge: &up.merge, head: theirs }, &new_head, account).await
    {
        if moved {
            let _ = move_branch(g, wt.as_deref(), &local, &head, &new_head).await;
        }
        return Ok(conflict(format!("pushing it to {} failed", up.remote)).with(why).into());
    }
    let from = g.merge_base(&tip, &new_head).await;
    g.holds(&["update-ref", &start_ref(id), from.as_deref().unwrap_or(&tip)]).await;

    let to_onto = |edit: &mut Edit| {
        put!(edit.restack = None);
        put!(edit.base_branch = Some(onto.clone()));
    };
    let mut told_pr = String::new();
    if let Some(u) = write(app, id, to_onto).await {
        let base = app.read(|c| stacks::base(c, &u, Some(&project)))?;
        set_merge_base(g, branch, base.as_deref(), project.base_branch.as_deref().filter(|b| !b.is_empty())).await;
        if let Some(url) = &u.pr_url {
            let to = remote_base(app, &u, &project).await?.unwrap_or_else(|| onto.clone());
            match on_github::retarget(app, &u, &dir, url, &to).await {
                Err(why) => say(app, id, "warning", format!("Couldn't change its pull request's base to {to}"), &why),
                Ok(true) => told_pr = format!(", and its pull request targets {to} now"),
                Ok(false) => {}
            }
        }
    }
    let what = if at_github {
        let on_top = if remote_head.as_ref() == Some(&new_head) { "" } else { " (with the commits that weren't pushed yet on top)" };
        format!("GitHub restacked it onto {onto}, and the board took that in{on_top}")
    } else if moved {
        let pushed = up.zip(remote_head.as_ref()).map(|(up, _)| format!(" and pushed to {}", up.remote)).unwrap_or_default();
        format!("Restacked onto {onto}: {} of its own rebased{pushed}", plural(own, "commit"))
    } else {
        format!("It's on {onto} already")
    };
    say(app, id, "info", format!("{what}{told_pr}"), "");
    on_github::link(app, id)?;
    Ok(Done::On { moved })
}

/// Tells of a restack that needs someone: the task's agent the first time, the user after that.
async fn conflicted(app: &App, t: &Task, c: &Conflicted) -> Res<()> {
    let (onto, below) = app.read(|r| {
        let project = project_of(r, t)?;
        let rows = project.as_ref().map(|p| repo::project_tasks(r, &p.id)).transpose()?.unwrap_or_default();
        Ok((stacks::base(r, t, project.as_ref())?, stacked_below(&rows, t).and_then(|l| l.task.map(|b| b.key.clone()))))
    })?;
    let onto = onto.unwrap_or_else(|| "the base branch".into());
    let again = t.restack == Some(AssistantTaskRestack::Conflict);
    let reason = format!("Couldn't restack it onto {onto}: {}", c.conflict);
    let done = t.status == Status::Done;
    write(app, &t.id, |edit| {
        put!(edit.restack = Some(AssistantTaskRestack::Conflict));
        if again && !done {
            put!(edit.remerge = t.merging || t.remerge);
            put!(edit.status = Status::NeedsAttention);
            put!(edit.attention_reason = Some(reason.clone()));
            put!(edit.merging = false);
        }
    })
    .await;
    say(app, &t.id, "warning", reason.clone(), &c.detail);
    if !again && !done {
        let text = restack(&RestackFacts {
            them: below.unwrap_or_else(|| "The task this one lands after".into()),
            onto,
            branch: t.branch.clone().unwrap_or_default(),
            conflict: c.conflict.clone(),
            start_ref: start_ref(&t.id),
            github_stack: t.github_stack.is_some(),
        });
        app.changes.offer(Change::RestackAsk { task: t.id.clone(), text, reason });
    }
    Ok(())
}

/// What a restack's end is to the tasks stacked on it.
async fn after(app: &App, id: &str, done: Done) -> Res<()> {
    let Some(t) = app.read(|c| repo::get(c, id))? else { return Ok(()) };
    let moved = match done {
        Done::Later => return Ok(()),
        Done::Not(c) => return conflicted(app, &t, &c).await,
        Done::On { moved } => moved,
    };
    let Some(project) = &t.project_id else { return Ok(()) };
    let rows = app.read(|c| repo::project_tasks(c, project))?;
    for up in stacked_levels(&rows, id) {
        let due = up.restack == Some(AssistantTaskRestack::Due);
        if up.branch.is_none() || !(moved || due) {
            continue;
        }
        if !due {
            write(app, &up.id, |edit| put!(edit.restack = Some(AssistantTaskRestack::Due))).await;
        }
        schedule(app, &up.id)?;
    }
    Ok(())
}

/// Restacks the task once its repository and its worktree are free.
pub fn schedule(app: &App, id: &str) -> Res<()> {
    let found = app.read(|c| repo::get(c, id)?.map_or(Ok(None), |t| project_of(c, &t)))?;
    let Some(project) = found else { return Ok(()) };
    app.restacks.add(id);
    let asked = Asked(app.clone(), id.to_owned());
    spawn("restack", async move {
        let Asked(app, id) = &asked;
        let done = {
            let _one = app.lock(Lock::Restack, &app.config.expand(&project.repo_path)).await;
            let _tree = app.lock(Lock::Worktree, id).await;
            restack_one(app, id).await
        };
        let done = done.unwrap_or_else(|e| conflict("the restack failed").with(e.text()).into());
        after(app, id, done).await
    });
    Ok(())
}

/// Brings the branches that land after a merged task's onto where it went.
pub async fn dependants(app: &App, merged: &Task) -> Res<()> {
    let Some(project) = &merged.project_id else { return Ok(()) };
    let rows = app.read(|c| repo::project_tasks(c, project))?;
    let levels: Vec<&Task> = stacked_levels(&rows, &merged.id).into_iter().filter(|t| t.branch.is_some()).collect();
    if levels.is_empty() {
        return Ok(());
    }
    keep_starts(app, &merged.id).await;
    for t in levels {
        let Some(u) = write(app, &t.id, |edit| put!(edit.restack = Some(AssistantTaskRestack::Due))).await else { continue };
        let to = app.read(|c| stacks::base(c, &u, project_of(c, &u)?.as_ref()))?;
        let who = if t.github_stack.is_some() { "GitHub restacks it" } else { "restacking it" };
        let onto = to.as_deref().unwrap_or("the base branch");
        say(app, &t.id, "info", format!("{}, which this task lands after, was merged: {who} onto {onto}", merged.key), "");
        schedule(app, &t.id)?;
    }
    Ok(())
}

/// A run ended, and its task's branch may have waited for that.
pub fn after_run(app: &App, id: &str) -> Res<()> {
    let level = app.read(|c| match repo::get(c, id)? {
        Some(Task { kind: TaskKind::Review, parent_id: Some(parent), .. }) => repo::get(c, &parent),
        t => Ok(t),
    })?;
    match level {
        Some(t) if t.restack.is_some() && !worktrees::agent_in(app, &t.id)? => schedule(app, &t.id),
        _ => Ok(()),
    }
}

/// Goes on with the restacks that were due when the server last stopped.
pub fn resume(app: &App) -> Res<()> {
    let due: Vec<String> = app.read(|c| {
        c.list(
            "SELECT t.id FROM tasks t WHERE t.kind = 'task' AND t.restack = 'due' AND t.status != 'done' ORDER BY t.project_id, t.position, t.created_at",
            [],
        )
    })?;
    due.iter().try_for_each(|id| schedule(app, id))
}

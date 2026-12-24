//! Each task's own worktree.

use std::path::Path;

use super::base::{account, forget, keep_starts, project_of};
use super::changes::{forget_start, start_ref};
use super::files::bring_in;
use super::run::{Git, Tried, git};
use super::start::{self, Picked, set_merge_base};
use super::uncommitted::{no_strays, removable_by_hand, uncommitted};
use super::upstream::{self, Note, Start, start_point};
use super::{checkpoints, relocation, scripts, stacks};
use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::error::{Error, Res, conflict, invalid};
use crate::github::pulls;
use crate::platform::changes::Actor;
use crate::platform::lock::Lock;
use crate::platform::row::Rows;
use crate::platform::text::{cut, plural, slug};
use crate::profiles::checks::{blank, is_are, refuse_while_running};
use crate::tasks::repo::{self, Edit, put};
use crate::tasks::tmp;
use crate::{profiles, projects, tasks, threads, warn};

pub const AGENT_IN_WORKTREE: &str = "an agent is working in the worktree (the task's, a reviewer's or its set's lead's); wait for it to finish or stop it";

/// The folder's name: as its branch is named, when that is the board's own kind of name.
pub fn folder_name(project: &Project, title: &str, number: i64, branch: Option<&str>, set: Option<&str>) -> String {
    let on = branch.or(set);
    let one = |rest: &&str| !rest.is_empty() && !rest.contains('/');
    if let Some(on) = on {
        let keys = std::iter::once(&project.key).chain(&project.former_keys);
        let rest = keys.filter_map(|k| on.strip_prefix(&format!("ia/{}-", k.to_lowercase()))).next();
        if let Some(rest) = rest.filter(one) {
            return rest.to_owned();
        }
        if let Some(rest) = on.strip_prefix("ia/").filter(one).filter(|_| Some(on) == set) {
            return format!("{number}-{rest}");
        }
    }
    let slug = slug(title, 40);
    if slug.is_empty() { number.to_string() } else { format!("{number}-{slug}") }
}

pub fn note(app: &Inner, task: &str, note: &Note) {
    let said = app.tx(|t| match note.detail.as_str() {
        "" => threads::notice(t, task, note.level, &note.text),
        detail => threads::notice_with(t, task, note.level, &note.text, detail),
    });
    if let Err(e) = said {
        warn!("worktrees", "task {task}: a note about its worktree: {e}");
    }
}
fn say(app: &Inner, task: &str, level: &'static str, text: impl Into<String>) {
    note(app, task, &Note::new(level, text));
}

async fn write(app: &App, id: &str, set: impl FnOnce(&mut Edit)) -> Res<Task> {
    let decide = |t: &Task| {
        let mut edit = Edit::of(t);
        set(&mut edit);
        Some(edit)
    };
    tasks::change(app, id, Actor::Board, decide).await
}
async fn write_state(app: &App, id: &str, state: WorktreeState) -> Res<Task> {
    write(app, id, |edit| put!(edit.worktree_state = state)).await
}

fn no_setup(why: impl Into<String>) -> Error {
    invalid("worktree", why)
}
fn kept(why: impl Into<String>) -> Error {
    conflict(ConflictReason::WorktreeKept, why)
}

fn load(app: &Inner, id: &str) -> Res<(Task, Project)> {
    app.read(|t| {
        let task = repo::need(t, id)?;
        if task.project_id.is_none() {
            return Err(no_setup("task has no project"));
        }
        let project = project_of(t, &task)?.ok_or_else(|| no_setup("project not found"))?;
        Ok((task, project))
    })
}

/// Whether an agent works in a task's worktree: its own, a reviewer's or its set's lead's.
pub fn agent_in(app: &Inner, id: &str) -> Res<bool> {
    app.read(|t| {
        let task = repo::get(t, id)?;
        let reviewing = repo::review_threads(t, id)?.iter().any(|r| r.running);
        let led = task.as_ref().is_some_and(|x| x.lead_id.is_some());
        Ok(task.is_some_and(|x| x.running) || reviewing || (led && repo::held_by(t, id)?.is_some()))
    })
}
fn idle(app: &Inner, id: &str, wanted: bool) -> Res<()> {
    if wanted && agent_in(app, id)? { Err(conflict(ConflictReason::AgentRunning, AGENT_IN_WORKTREE)) } else { Ok(()) }
}

/// Worktrees being set up for one another: a task can start from another's branch, which is made first.
pub struct Setup {
    app: App,
    inside: Vec<String>,
}

/// The task with its worktree there; `idle` refuses while an agent works in it. Goes on when who asked goes away.
pub async fn setup(app: &App, id: &str, when_idle: bool) -> Res<Task> {
    idle(app, id, when_idle)?;
    let (all, id) = (Setup { app: app.clone(), inside: vec![] }, id.to_owned());
    tokio::spawn(async move { setup_within(&all, &id).await }).await.map_err(crate::error::defect)?
}

pub fn setup_within<'a>(all: &'a Setup, id: &'a str) -> std::pin::Pin<Box<dyn Future<Output = Res<Task>> + Send + 'a>> {
    Box::pin(async move {
        let app = &all.app;
        if all.inside.iter().any(|x| x == id) {
            return Err(no_setup("its worktree can't be set up: the tasks it starts from start from it"));
        }
        let project = app.read(|t| Ok(repo::get(t, id)?.and_then(|t| t.project_id)))?;
        let _there = match &project {
            Some(project) => Some(relocation::hold(app, project).await),
            None => None,
        };
        let _held = app.lock(Lock::Worktree, id).await;
        let mut inside = all.inside.clone();
        inside.push(id.to_owned());
        setup_locked(&Setup { app: app.clone(), inside }, id).await
    })
}

struct Plan<'a> {
    task: &'a Task,
    project: &'a Project,
    g: Git<'a>,
    root: String,
    wt: String,
    branch: String,
    branch_exists: bool,
}

async fn has_branch(g: Git<'_>, branch: &str) -> Res<bool> {
    let args = ["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")];
    Ok(g.command(&args).run().await.map_err(no_setup)?.ok())
}

async fn setup_locked(all: &Setup, id: &str) -> Res<Task> {
    let app = &all.app;
    let (task, project) = load(app, id)?;
    if task.worktree_state == WorktreeState::Ready && task.worktree_path.as_ref().is_some_and(|p| Path::new(p).exists()) {
        return Ok(task);
    }
    let dir = app.config.expand(&project.repo_path);
    let g = git(app, &dir);
    if !g.is_repo().await {
        return Err(no_setup(format!("{} is not a git repository", project.repo_path)));
    }
    projects::record_fingerprint(app, &project.id).await?;
    let root = app.config.expand(&project.worktrees_root);
    g.holds(&["worktree", "prune"]).await;
    let set = task.set_branch.as_deref().filter(|b| !b.is_empty());
    let planned = task.branch.as_deref().or(set);
    let mut name = folder_name(&project, &task.title, task.number, planned, set);
    let ours = |name: &str| format!("ia/{}-{name}", project.key.to_lowercase());
    if planned.is_none() {
        let first = name.clone();
        for n in 2.. {
            if !has_branch(g, &ours(&name)).await? || Path::new(&root).join(&name).exists() {
                break;
            }
            name = format!("{first}-{n}");
        }
    }
    let branch = planned.map_or_else(|| ours(&name), str::to_owned);
    let branch_exists = has_branch(g, &branch).await?;
    let plan = Plan { task: &task, project: &project, g, wt: format!("{root}/{name}"), root, branch, branch_exists };
    write(app, id, |edit| {
        put!(edit.worktree_state = WorktreeState::SettingUp);
        put!(edit.worktree_error = None);
    })
    .await?;
    match make(all, &plan).await {
        Ok(base) => {
            write(app, id, |edit| {
                put!(edit.worktree_state = WorktreeState::Ready);
                put!(edit.worktree_path = Some(plan.wt.clone()));
                put!(edit.branch = Some(plan.branch.clone()));
                put!(edit.base_branch = Some(base));
            })
            .await
        }
        Err(e @ Error::NotFound { .. }) => Err(e),
        Err(e) => {
            let why = e.text();
            let recorded = write(app, id, |edit| {
                put!(edit.worktree_state = WorktreeState::Error);
                put!(edit.worktree_error = Some(why.clone()));
            });
            if recorded.await.is_err() {
                warn!("worktrees", "task {id}: couldn't record the failed worktree setup: it's gone");
            }
            note(app, id, &Note::new("error", "Worktree setup failed").with(why.as_str()));
            Err(no_setup(why))
        }
    }
}

/// Whether a folder that is there already is this task's worktree.
async fn check_existing(at: &Plan<'_>) -> Tried<()> {
    let (wt, dir) = (&at.wt, at.g.dir);
    if !at.g.has_worktree(wt).await {
        return Err(format!("{wt} is in the way: it isn't a worktree of {dir}"));
    }
    let same = |p: &str| projects::canonical(p) == projects::canonical(wt);
    let on = at.g.checked_out_in(&format!("refs/heads/{}", at.branch)).await;
    if on.is_some_and(|p| same(&p)) || at.task.worktree_path.as_ref().is_some_and(|p| same(p)) {
        return Ok(());
    }
    Err(format!("{wt} is in the way: it's a worktree of {dir} on another branch than {}", at.branch))
}

/// Makes the worktree and its branch, and answers with the branch it lands on.
async fn make(all: &Setup, at: &Plan<'_>) -> Res<String> {
    let Plan { task, project, g, root, wt, branch, branch_exists } = at;
    let (app, id, exists) = (&all.app, &task.id, *branch_exists);
    let account = account(app, task)?;
    let fresh = !exists && !Path::new(wt).exists();
    let picked = match &task.start_from {
        Some(from) if fresh || (task.branch.is_none() && task.base_branch.is_none()) => {
            start::pick(*g, task, project, from, account.as_deref(), all).await.map_err(no_setup)?
        }
        _ => Picked::default(),
    };
    let given = picked.base.or_else(|| task.base_branch.clone());
    let base = match &given {
        Some(base) => base.clone(),
        None => start::project_base(*g, project).await.unwrap_or_else(|| "HEAD".into()),
    };
    std::fs::create_dir_all(root).map_err(|e| no_setup(format!("creating {root}: {e}")))?;
    let mut from = base.clone();
    let run = async |args: &[&str]| g.out(args).await.map_err(no_setup);
    if Path::new(wt).exists() {
        check_existing(at).await.map_err(no_setup)?;
    } else if exists {
        run(&["worktree", "add", wt, branch]).await?;
    } else {
        if let Some(said) = &picked.note {
            note(app, id, said);
        }
        let start = match picked.commit {
            Some((rev, from)) => Start { rev, from, notes: vec![] },
            None => start_point(*g, &base, account.as_deref()).await,
        };
        for said in &start.notes {
            note(app, id, said);
        }
        run(&["worktree", "add", "--no-track", "-b", branch, wt, &start.rev]).await?;
        from = start.from;
        if task.start_from.is_some() {
            run(&["update-ref", &start_ref(id), &format!("refs/heads/{branch}")]).await?;
        }
    }
    write(app, id, |edit| {
        put!(edit.worktree_path = Some(wt.clone()));
        put!(edit.branch = Some(branch.clone()));
        put!(edit.base_branch = Some(base.clone()));
    })
    .await?;
    say(app, id, "info", format!("Worktree ready at {wt} on branch {branch} (from {from})"));
    if !exists && given.is_some() {
        set_merge_base(*g, branch, Some(&base), project.base_branch.as_deref()).await;
    }
    match bring_in(app, project, wt).await {
        Ok(report) => {
            if let Some(said) = report.note() {
                note(app, id, &said);
            }
        }
        Err(why) => note(app, id, &Note::new("warning", "Couldn't copy or link the project's files into the worktree").with(why)),
    }
    if !project.setup_script.trim().is_empty() {
        say(app, id, "info", "Running setup script…");
        let env = scripts::env(project, task, wt, branch);
        let log = scripts::run(app, &project.setup_script, wt, &env, scripts::LIMIT).await.map_err(no_setup)?;
        note(app, id, &Note::new("info", "Setup script finished").with(cut(&log, 20_000)));
    }
    Ok(base)
}

pub async fn teardown(app: &App, id: &str, force: bool, delete_branch: bool, when_idle: bool) -> Res<Task> {
    idle(app, id, when_idle)?;
    let _held = app.lock(Lock::Worktree, id).await;
    teardown_locked(app, id, force, delete_branch).await
}

/// What stops a worktree from being removed without losing something.
async fn check_clean(g: Git<'_>, what: &str) -> Tried<()> {
    let files = uncommitted(g).await.map_err(|e| format!("checking the worktree for uncommitted changes: {e}"))?;
    if !files.is_empty() {
        return Err(format!("{what} uncommitted changes:\n{}", cut(files.join("\n").trim(), 2000)));
    }
    no_strays(g).await
}

async fn remove_folder(app: &App, g: Git<'_>, project: &Project, id: &str, wt: &str, force: bool) -> Tried<()> {
    if !force {
        check_clean(git(app, wt), "the teardown script left").await?;
        let out = g.command(&["worktree", "remove", wt]).run().await?;
        let gone = out.ok() || !Path::new(wt).exists();
        return if gone { Ok(()) } else { Err(format!("git worktree remove failed: {}", out.stderr.trim())) };
    }
    let out = g.command(&["worktree", "remove", "--force", wt]).run().await?;
    if out.ok() || !Path::new(wt).exists() {
        return Ok(());
    }
    if removable_by_hand(g, &app.config.expand(&project.worktrees_root), wt).await {
        let _ = std::fs::remove_dir_all(wt);
    } else {
        let why = out.stderr.trim();
        say(app, id, "warning", format!("Left {wt} in place: git won't remove it as a worktree ({why}) and it isn't in the project's worktrees folder"));
    }
    Ok(())
}

async fn teardown_locked(app: &App, id: &str, force: bool, delete_branch: bool) -> Res<Task> {
    let (task, project) = load(app, id).map_err(|e| if let Error::Invalid { reason, .. } = e { kept(reason) } else { e })?;
    let dir = app.config.expand(&project.repo_path);
    let g = git(app, &dir);
    let Some(wt) = &task.worktree_path else { return Err(kept("task has no worktree")) };
    let branch = task.branch.as_deref().unwrap_or_default();
    keep_starts(app, id).await;
    if Path::new(wt).exists() {
        if !force {
            check_clean(git(app, wt), "worktree has").await.map_err(kept)?;
        }
        write_state(app, id, WorktreeState::TearingDown).await?;
        crate::servers::stop_left(app, id, "its worktree is being removed");
        crate::terminal::kill_all(app, id).await;
        tmp::stop_in(app, &task, wt).await;
        let mut done = Ok(());
        if !project.teardown_script.trim().is_empty() {
            let env = scripts::env(&project, &task, wt, branch);
            match scripts::run(app, &project.teardown_script, wt, &env, scripts::LIMIT).await {
                Ok(log) => note(app, id, &Note::new("info", "Teardown script finished").with(cut(&log, 20_000))),
                Err(why) if force => note(app, id, &Note::new("warning", "Teardown script failed (continuing)").with(why)),
                Err(why) => done = Err(why),
            }
        }
        if done.is_ok() {
            done = remove_folder(app, g, &project, id, wt, force).await;
        }
        if let Err(why) = done {
            write_state(app, id, WorktreeState::Ready).await?;
            return Err(kept(why));
        }
    }
    g.holds(&["worktree", "prune"]).await;
    checkpoints::forget(app, id, &dir).await;
    let mut branch_gone = false;
    if delete_branch && !branch.is_empty() {
        match g.run(&["branch", "-D", branch]).await {
            Ok(out) if out.ok() => {
                branch_gone = true;
                say(app, id, "info", format!("Deleted branch {branch}"));
            }
            other => {
                let why = other.map_or_else(|_| "git could not run".into(), |o| o.stderr);
                note(app, id, &Note::new("warning", format!("Could not delete branch {branch}")).with(why));
            }
        }
    }
    say(app, id, "info", "Worktree removed");
    write(app, id, |edit| {
        put!(edit.worktree_state = WorktreeState::None);
        put!(edit.worktree_path = None);
        put!(edit.worktree_error = None);
        if branch_gone {
            put!(edit.branch = None);
        }
    })
    .await
}

/// Where a worktree's commit is merged: the base branch, what that follows, or by its pull request.
async fn merged_into(g: Git<'_>, wt: &str, into: &str, branch: Option<&str>, head: &str, fetch: bool, account: Option<&str>) -> Option<String> {
    if g.is_ancestor(head, &format!("refs/heads/{into}")).await {
        return Some(into.to_owned());
    }
    if let Some(up) = upstream::upstream(g, into).await {
        if fetch {
            let _ = upstream::fetch(g, &up, account).await;
        }
        if g.is_ancestor(head, &up.tracking).await {
            return Some(up.name().to_owned());
        }
    }
    let pr = pulls::view(g.app, wt, account, branch?, None).await.ok()??;
    (pr.state == "MERGED" && pr.head_ref_oid == head).then(|| format!("{} ({})", pr.base_ref_name, pr.url))
}

pub enum Removal {
    Removed { into: String },
    Kept(String),
}

/// Removes a done task's worktree once its work is merged and nothing in it would be lost.
pub async fn remove_if_merged(app: &App, id: &str, fetch: bool) -> Res<Removal> {
    let _held = app.lock(Lock::Worktree, id).await;
    let keep = |why: &str| Ok(Removal::Kept(why.to_owned()));
    let (task, project) = load(app, id)?;
    if task.kind != TaskKind::Task || task.status != Status::Done {
        return keep("it isn't done");
    }
    let ready = task.worktree_path.as_ref().filter(|wt| task.worktree_state == WorktreeState::Ready && Path::new(wt).is_dir());
    let Some(wt) = ready else { return keep("it has no worktree") };
    if agent_in(app, id)? {
        return keep("an agent is working in it");
    }
    let dir = app.config.expand(&project.repo_path);
    let (g, tree) = (git(app, &dir), git(app, wt));
    let Some(into) = app.read(|t| stacks::base(t, &task, Some(&project)))? else { return keep("it has no base branch to be merged into") };
    let left = uncommitted(tree).await.map_err(kept)?.len();
    if left > 0 {
        return Ok(Removal::Kept(format!("it has {}", plural(left, "uncommitted or untracked file"))));
    }
    let head = tree.out(&["rev-parse", "--verify", "HEAD"]).await.map_err(kept)?.trim().to_owned();
    let account = account(app, &task)?;
    let mut found = merged_into(g, wt, &into, task.branch.as_deref(), &head, fetch, account.as_deref()).await;
    let stacked = matches!(task.start_from, Some(StartFrom::Task { .. } | StartFrom::PullRequest { .. }));
    if let Some(main) = project.base_branch.as_ref().filter(|m| found.is_none() && stacked && !m.is_empty() && **m != into) {
        found = merged_into(g, wt, main, None, &head, fetch, account.as_deref()).await;
    }
    let Some(into) = found else { return Ok(Removal::Kept(format!("its work isn't merged into {into}"))) };
    if agent_in(app, id)? {
        return keep("an agent is working in it");
    }
    let what = task.branch.as_ref().map_or_else(|| "The task is".to_owned(), |b| format!("The task and branch {b} are"));
    say(
        app,
        id,
        "info",
        format!(
            "Removing the worktree: its work is merged into {into} and nothing in it is uncommitted. {what} kept; the worktree is set up again if the agent runs again."
        ),
    );
    teardown_locked(app, id, false, false).await?;
    Ok(Removal::Removed { into })
}

/// The same for all of a project's done tasks.
pub async fn remove_merged(app: &App, id: &str) -> Res<Vec<MergedWorktreeResult>> {
    let (project, account, mut done) = app.read(|t| {
        let project = projects::repo::need(t, id)?;
        let profile = profiles::get(t, &project.profile_id)?.and_then(|p| p.github_account);
        let account = blank(project.github_account.as_ref()).or(blank(profile.as_ref()));
        let mut done = repo::project_tasks(t, id)?;
        done.retain(|t| t.status == Status::Done && t.worktree_state == WorktreeState::Ready);
        Ok((project, account, done))
    })?;
    done.sort_by_key(|t| t.number);
    let bases: Vec<_> = app.read(|t| done.iter().map(|x| stacks::base(t, x, Some(&project))).collect::<Res<_>>())?;
    let bases: std::collections::BTreeSet<String> = bases.into_iter().flatten().collect();
    let dir = app.config.expand(&project.repo_path);
    for b in &bases {
        if let Err(why) = upstream::fetch_base(git(app, &dir), b, account.as_deref()).await {
            warn!("worktrees", "project {id}: couldn't fetch {b}'s upstream: {why}");
        }
    }
    let mut results = vec![];
    for t in done {
        let (removed, detail) = match remove_if_merged(app, &t.id, false).await {
            Ok(Removal::Removed { into }) => (true, format!("merged into {into}")),
            Ok(Removal::Kept(why)) => (false, why),
            Err(Error::NotFound { .. }) => (false, "the task was deleted".into()),
            Err(e) => (false, e.text()),
        };
        results.push(MergedWorktreeResult { task_id: t.id, number: t.number, title: t.title, removed, detail });
    }
    Ok(results)
}

/// Takes down the worktree of a task that is being deleted, and its branch if asked.
pub async fn for_deletion(app: &App, task: &Task, delete_branch: bool) -> Res<()> {
    {
        let _held = app.lock(Lock::Worktree, &task.id).await;
        if app.read(|t| repo::get(t, &task.id))?.is_some_and(|t| t.worktree_path.is_some())
            && let Err(e) = teardown_locked(app, &task.id, true, delete_branch).await
        {
            warn!("worktrees", "teardown during delete failed: {e}");
        }
    }
    let now = app.read(|t| repo::get(t, &task.id))?;
    forget(app, now.as_ref().unwrap_or(task)).await
}

async fn remove_all_of(app: &App, project: &Project) -> Res<()> {
    let dir = app.config.expand(&project.repo_path);
    let g = git(app, &dir);
    let mut removed = false;
    for t in app.read(|t| repo::project_tasks(t, &project.id))? {
        if t.start_from.is_some() {
            forget_start(g, &t.id).await;
        }
        let _held = app.lock(Lock::Worktree, &t.id).await;
        let Some(wt) = app.read(|c| repo::get(c, &t.id))?.and_then(|t| t.worktree_path) else { continue };
        removed = true;
        checkpoints::forget(app, &t.id, &dir).await;
        g.holds(&["worktree", "remove", "--force", &wt]).await;
    }
    if removed {
        g.holds(&["worktree", "prune"]).await;
    }
    Ok(())
}

/// Deletes a project with its tasks' worktrees.
pub async fn delete_project(app: &App, id: &str) -> Res<()> {
    let (project, running) = app.read(|t| Ok((projects::repo::need(t, id)?, projects::repo::running(t, id)?)))?;
    refuse_while_running(running, |n| format!("{n} of the project's agents {} running; stop them first", is_are(n)))?;
    remove_all_of(app, &project).await?;
    projects::delete(app, id).await
}
/// Deletes a profile with its projects and their worktrees.
pub async fn delete_profile(app: &App, id: &str) -> Res<()> {
    let (projects, running) = app.read(|t| {
        profiles::need(t, id)?;
        Ok((projects::repo::of_profile(t, id)?, t.count("SELECT COUNT(*) FROM tasks WHERE profile_id = ? AND running = 1", [id])?))
    })?;
    refuse_while_running(running, |n| format!("{n} of the profile's agents {} running; stop them first", is_are(n)))?;
    for project in &projects {
        remove_all_of(app, project).await?;
    }
    profiles::delete(app, id)
}

/// Settles what the server was in the middle of when it stopped.
pub async fn recover(app: &App) -> Res<()> {
    let left = app.read(|t| repo::wanted(t, "t.worktree_state IN ('setting_up', 'tearing_down')", []))?;
    for task in left {
        let there = task.worktree_path.as_ref().is_some_and(|p| Path::new(p).exists());
        let set = |edit: &mut Edit| {
            if task.worktree_state == WorktreeState::SettingUp {
                put!(edit.worktree_state = WorktreeState::Error);
                put!(edit.worktree_error = Some("the server stopped while the worktree was being set up".into()));
            } else if there {
                put!(edit.worktree_state = WorktreeState::Ready);
            } else {
                put!(edit.worktree_state = WorktreeState::None);
                put!(edit.worktree_path = None);
                put!(edit.worktree_error = None);
            }
        };
        tasks::unless_gone(write(app, &task.id, set).await)?;
    }
    Ok(())
}

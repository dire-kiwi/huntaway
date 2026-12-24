//! Where tasks go when what they merge into, or land after, was closed or deleted, and a whole stack merged as one.

use std::collections::HashMap;

use super::{change, first_line, say};
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Error, Res, conflict, invalid};
use crate::git::base::{follow_base, has_work_to_merge, project_of};
use crate::git::changes::start_ref;
use crate::git::run::git;
use crate::git::{restack, stacks};
use crate::github::pulls;
use crate::platform::changes::Actor;
use crate::platform::lock::Lock;
use crate::platform::text::{plural, uuid};
use crate::runs::{self, queue::Outgoing};
use crate::tasks::decide::{PrApproval, retarget};
use crate::tasks::lanes::*;
use crate::tasks::repo::{self, Edit, index, put};
use crate::tasks::{self, kind::is_scratch};

/// What held a task's merge, and the open tasks that share it.
struct Held<'a> {
    /// The level below it in a stack, rather than what it merges into.
    stacked: bool,
    /// The task, unless it was deleted.
    gone: Option<&'a Task>,
    siblings: Vec<&'a Task>,
}
fn held_by<'a>(rows: &'a [Task], t: &'a Task) -> Option<Held<'a>> {
    if target_state(rows, t).is_broken() {
        let first = first_target(rows, t)?;
        return Some(Held { stacked: false, gone: first.task, siblings: reaching(rows, first.id) });
    }
    let below = stacked_below(rows, t).filter(|_| stack_state(rows, t).is_broken())?;
    Some(Held { stacked: true, gone: below.task, siblings: stacked_levels(rows, below.id) })
}

/// Takes a task out of Needs attention that a held merge put there.
fn unflag(edit: &mut Edit) {
    if edit.task.status != Status::NeedsAttention || !is_held_reason(edit.task.attention_reason.as_deref()) {
        return;
    }
    let started = edit.task.session_id.is_some() || edit.task.branch.is_some();
    put!(edit.status = if started { Status::InReview } else { Status::Todo });
    put!(edit.attention_reason = None);
    put!(edit.merging = false);
    put!(edit.remerge = false);
}

/// The open task that those merging into a task go to once it is merged: what it merges into, past those merged since.
fn onward_of<'a>(rows: &'a [Task], t: &Task) -> Option<&'a Task> {
    let find = |id: Option<&String>| id.and_then(|id| rows.iter().find(|x| x.id == *id));
    let mut next = find(t.merges_into.as_ref());
    for _ in 0..16 {
        match next {
            Some(merged) if is_merged(merged) => next = find(merged.merges_into.as_ref()),
            _ => break,
        }
    }
    next.filter(|t| t.status != Status::Done)
}

type Starts = HashMap<String, Option<String>>;

/// Where each task that merged into a closed or deleted one goes: into the heir, or where that one was going. A branch
/// may still have that one's commits, which its merge asks about.
fn retargets(rows: &[Task], held: &Held<'_>, heir: Option<&Task>, starts: &Starts, base: Option<&str>) -> Vec<(Edit, String)> {
    let gone = held.gone.map_or("the deleted task it merged into", |t| t.key.as_str());
    let onward = held.gone.and_then(|t| onward_of(rows, t));
    let all = index(rows);
    let each = |x: &&Task| {
        let is_heir = heir.is_some_and(|h| h.id == x.id);
        let to = heir.filter(|_| !is_heir).or(onward);
        let start = starts.get(&x.id).cloned().flatten();
        let mut edit = Edit::of(x);
        retarget(&mut edit, to, &all, start.as_deref(), false);
        unflag(&mut edit);
        if x.branch.is_some() && start_task(x).is_some() {
            put!(edit.carries = Some(Carries { key: held.gone.map(|t| t.key.clone()), commit: start }));
        }
        let into = to.map_or(base.unwrap_or("the base branch"), |t| t.key.as_str());
        let said = if is_heir { format!("Takes {gone}'s place: merges into {into} now") } else { format!("Merges into {into} now, instead of {gone}") };
        (edit, said)
    };
    held.siblings.iter().map(each).collect()
}

/// Where each level on a closed or deleted one goes: onto the heir, or where that one was going (`went`, unless it was
/// on another level or merged into a task), from where its own work starts. Those with a branch are restacked there.
fn restacks(rows: &[Task], held: &Held<'_>, heir: Option<&Task>, starts: &Starts, went: Option<&str>) -> Vec<(Edit, String)> {
    let gone = held.gone.map_or("the deleted task it was stacked on", |t| t.key.as_str());
    let below = held.gone.and_then(|t| stacked_below(rows, t)?.task).filter(|t| t.status != Status::Done);
    let into = held.gone.filter(|_| below.is_none()).and_then(|t| onward_of(rows, t));
    let each = |x: &&Task| {
        let is_heir = heir.is_some_and(|h| h.id == x.id);
        let branch_of = |t: &Task| t.branch.clone().filter(|_| x.branch.is_some());
        let mut edit = Edit::of(x);
        let text = if let Some(to) = heir.filter(|_| !is_heir).or(below) {
            put!(edit.start_from = Some(StartFrom::Task { task_id: to.id.clone() }));
            put!(edit.base_branch = branch_of(to));
            format!("is stacked on {} now", to.key)
        } else {
            put!(edit.start_from = starts.get(&x.id).cloned().flatten().map(|commit| StartFrom::Commit { commit }));
            if let Some(into) = into {
                put!(edit.merges_into = Some(into.id.clone()));
                put!(edit.base_branch = branch_of(into));
                format!("merges into {} now", into.key)
            } else {
                put!(edit.base_branch = went.filter(|_| x.branch.is_some()).map(str::to_owned));
                format!("goes to {} now", went.unwrap_or("the base branch"))
            }
        };
        if x.branch.is_some() {
            put!(edit.restack = Some(AssistantTaskRestack::Due));
        }
        unflag(&mut edit);
        (edit, if is_heir { format!("Takes {gone}'s place: {text}") } else { format!("Instead of {gone}, it {text}") })
    };
    held.siblings.iter().map(each).collect()
}

/// Says where the open tasks go now that merged into, or were on, the same closed or deleted task as this one: `onward`,
/// `close`, or one of them, which takes its place. The tasks changed.
pub async fn set_target(app: &App, id: &str, to: &str) -> Res<Vec<Task>> {
    let task = tasks::get(app, id)?;
    let to = to.trim();
    if to.is_empty() {
        return Err(invalid("to", r#"to must be "onward", "close" or a task id"#));
    }
    let nothing = |why| conflict(ConflictReason::NothingToChoose, why);
    let (project, rows) = app.read(|t| {
        let project = project_of(t, &task)?.ok_or_else(|| nothing("the task isn't in a project"))?;
        let rows = repo::project_tasks(t, &project.id)?;
        Ok((project, rows))
    })?;
    let held = held_by(&rows, &task).ok_or_else(|| nothing("the task it merges into isn't closed or deleted, so there's nothing to choose"))?;
    let deleted = if held.stacked { "the deleted task it was stacked on" } else { "the deleted task it merged into" };
    let gone = held.gone.map_or(deleted, |t| t.key.as_str());
    let mut out = vec![];
    if to == "close" {
        if let Some(busy) = held.siblings.iter().find(|x| x.running) {
            let why = format!("{}'s agent is running: stop it first, or wait for it to finish", busy.key);
            return Err(conflict(ConflictReason::AgentRunning, why));
        }
        let resolution = held.gone.and_then(|t| t.resolution).filter(|r| *r != Resolution::Done).unwrap_or(Resolution::NotDone);
        for x in &held.siblings {
            let done = TaskPatch { status: Some(Status::Done), resolution: Some(Some(resolution)), ..TaskPatch::default() };
            let Some(closed) = tasks::unless_gone(tasks::update(app, &x.id, &done, &Actor::User).await)? else { continue };
            say(app, &x.id, "info", &format!("Closed as {gone} was"), None);
            out.push(closed);
        }
        return Ok(out);
    }
    let heir = held.siblings.iter().copied().find(|x| x.id == to || x.key == to);
    if to != "onward" && heir.is_none() {
        let on = if held.stacked { "are stacked on" } else { "merge into" };
        return Err(invalid("to", format!("task_id must be one of the open tasks that {on} {gone}")));
    }
    let dir = app.config.expand(&project.repo_path);
    let mut starts = Starts::new();
    for x in held.siblings.iter().filter(|x| x.branch.is_some()) {
        starts.insert(x.id.clone(), git(app, &dir).commit(&start_ref(&x.id)).await);
    }
    let main = project.base_branch.as_deref().filter(|b| !b.is_empty());
    let moves = if held.stacked {
        let went = match held.gone {
            Some(gone) => app.read(|t| stacks::base(t, gone, Some(&project)))?,
            None => None,
        };
        restacks(&rows, &held, heir, &starts, went.as_deref().or(main))
    } else {
        retargets(&rows, &held, heir, &starts, main)
    };
    for (edit, said) in moves {
        let id = edit.task.id.clone();
        let mut failed = None;
        let onto = |now: &Task| edit.onto(now).map_err(|e| failed = Some(e)).ok();
        let moved = change(app, &id, Actor::User, onto).await?;
        if let Some(e) = failed {
            return Err(e);
        }
        let Some(moved) = moved else { continue };
        follow_base(app, &moved).await?;
        say(app, &id, "info", &said, None);
        out.push(moved);
    }
    if held.stacked {
        // The others follow the one that takes its place once that is restacked.
        for x in out.iter().filter(|x| x.restack.is_some() && heir.is_none_or(|h| x.id == h.id || h.branch.is_none())) {
            restack::schedule(app, &x.id)?;
        }
    }
    Ok(out)
}

/// A level as a refusal names it: by its title, as the stack's card does.
fn named(t: &Task) -> String {
    format!("\"{}\"", t.title)
}
/// Why a level isn't through review, if it isn't.
fn not_through(t: &Task) -> Option<String> {
    let name = named(t);
    let why = match (t.status, t.review.as_ref().map(|r| r.state)) {
        (Status::ReadyForMerge, _) => return None,
        (Status::Todo | Status::Backlog, _) => " isn't started",
        (Status::InProgress, _) => " is in progress",
        (Status::NeedsAttention, _) => " needs attention",
        (Status::Done, _) => " is done",
        _ if t.running => "'s agent is still running",
        (_, None | Some(ReviewState::Passed)) => return None,
        (_, Some(ReviewState::Running)) => " is being reviewed",
        (_, Some(ReviewState::Issues)) => "'s review found issues",
        _ => "'s review didn't finish",
    };
    Some(name + why)
}

const NOT_READY: ConflictReason = ConflictReason::StackNotReady;

/// The open levels of a task's stack that merge as one, bottom first, or why they can't yet. Tasks that land beside its
/// main line aren't part of it.
fn stack_to_merge(rows: &[Task], t: &Task) -> Res<Vec<Task>> {
    let line = stack_line(rows, t);
    if line.len() < 2 {
        return Err(invalid("id", "the task isn't in a stack"));
    }
    if !line.iter().any(|x| x.id == t.id) {
        return Err(invalid("id", "the task lands beside its stack, not in it: it merges on its own"));
    }
    let open: Vec<&Task> = line.into_iter().filter(|x| x.status != Status::Done).collect();
    if open.is_empty() {
        return Err(conflict(NOT_READY, "every level of the stack is done already"));
    }
    let mut why = vec![];
    for x in &open {
        why.extend(not_through(x));
        let name = named(x);
        match stacked_below(rows, x).map(|b| b.task) {
            Some(None) => why.push(format!("the task {name} landed after was deleted: choose where it goes first")),
            Some(Some(below)) if below.status == Status::Done && !is_merged(below) => {
                why.push(format!("{}, which {name} lands after, was closed without being merged: choose where it goes first", named(below)));
            }
            _ if x.merges_into.is_none() && merge_held(rows, x) => why.push(format!("{name}'s merge waits for you to choose where it goes")),
            _ => {}
        }
        match reaching(rows, &x.id).into_iter().filter(|i| !is_scratch(i)).count() {
            0 => {}
            1 => why.push(format!("a task merging into {name} isn't done")),
            n => why.push(format!("{n} tasks merging into {name} aren't done")),
        }
    }
    if why.is_empty() && !open.iter().any(|x| x.status == Status::InReview) {
        why.push("its levels are in Ready for merge already".into());
    }
    if why.is_empty() { Ok(open.into_iter().cloned().collect()) } else { Err(cant(&why.join("; "))) }
}
fn cant(why: &str) -> Error {
    conflict(NOT_READY, format!("The stack can't merge yet: {why}"))
}

/// Moves every open level of a task's stack to Ready for merge as one run, bottom first. The levels.
pub async fn merge_stack(app: &App, id: &str) -> Res<Vec<Task>> {
    let task = tasks::get(app, id)?;
    let project = task.project_id.clone().ok_or_else(|| invalid("id", "the task isn't in a stack"))?;
    let levels = || stack_to_merge(&app.read(|t| repo::project_tasks(t, &project))?, &task);
    let open = levels()?;
    // What each move would refuse, before any is made.
    for x in open.iter().filter(|x| x.status == Status::InReview) {
        let name = named(x);
        if !has_work_to_merge(app, x).await? {
            return Err(cant(&format!("{name} has no changes to merge (move it to Done first)")));
        }
        let why = match pulls::approval(app, x, x.pr_url.as_deref()).await? {
            PrApproval::Required { error: Some(e), .. } => format!("{name}'s pull request isn't approved on GitHub ({e})"),
            PrApproval::Required { approved: false, .. } => format!("{name}'s pull request has no approving review on GitHub"),
            _ => continue,
        };
        return Err(conflict(ConflictReason::PrNotApproved, format!("The stack can't merge yet: {why}")));
    }
    {
        // The queue isn't looked at until every level has moved and joined the run.
        let _held = app.lock(Lock::Merges, &project).await;
        let of = |all: &[Task]| all.iter().map(|x| (x.id.clone(), x.status)).collect::<Vec<_>>();
        if !levels().is_ok_and(|again| of(&again) == of(&open)) {
            return Err(conflict(ConflictReason::ChangedMeanwhile, "the stack changed meanwhile; try again"));
        }
        let run = uuid();
        let mut position = app.read(|t| repo::end_position(t, Some(&project), Status::ReadyForMerge))?;
        let mut moved: Vec<String> = vec![];
        for x in &open {
            if x.status != Status::ReadyForMerge {
                let to = TaskPatch { status: Some(Status::ReadyForMerge), position: Some(position), ..TaskPatch::default() };
                position += 1.0;
                if let Err(e) = tasks::update(app, &x.id, &to, &Actor::User).await {
                    let why = format!("({})", first_line(&e.text()));
                    // Those below it merge without it, as levels do.
                    return Err(if moved.is_empty() {
                        cant(&format!("{} couldn't move {why}", named(x)))
                    } else {
                        conflict(NOT_READY, format!("Only {} moved to Ready for merge: {} couldn't {why}", moved.join(", "), named(x)))
                    });
                }
                moved.push(named(x));
            }
            let join = |now: &Task| {
                if now.status != Status::ReadyForMerge || !now.merging {
                    return None;
                }
                let mut edit = Edit::of(now);
                put!(edit.stack_run = Some(run.clone()));
                Some(edit)
            };
            change(app, &x.id, Actor::User, join).await?;
        }
    }
    let text = format!("Merging with its stack: {}, bottom first, with nothing else merging between them", plural(open.len(), "level"));
    open.iter().for_each(|x| say(app, &x.id, "info", &text, None));
    open.iter().map(|x| tasks::get(app, &x.id)).collect()
}

/// The board couldn't restack a level: its agent is asked to, out of the merge queue meanwhile.
pub async fn ask_to_restack(app: &App, id: &str, text: String, reason: String) -> Res<()> {
    let Some(task) = app.read(|t| repo::get(t, id))? else { return Ok(()) };
    if task.merging {
        let step_out = |t: &Task| {
            let mut edit = Edit::of(t);
            put!(edit.status = Status::InProgress);
            put!(edit.merging = false);
            put!(edit.remerge = true);
            Some(edit)
        };
        change(app, id, Actor::Board, step_out).await?;
    }
    let Err(e) = runs::send(app, id, Outgoing::board(text)).await else { return Ok(()) };
    say(app, id, "error", "Couldn't ask the agent to restack it", Some(&e.text()));
    let ask = |t: &Task| {
        let mut edit = Edit::of(t);
        put!(edit.status = Status::NeedsAttention);
        put!(edit.attention_reason = Some(reason));
        put!(edit.remerge = t.merging || t.remerge);
        put!(edit.merging = false);
        Some(edit)
    };
    change(app, id, Actor::Board, ask).await.map(drop)
}

/// Follows a task's change: closed without being merged, what merges into it and the levels on it are held for the user
/// to say where they go now.
pub async fn task_changed(app: &App, before: Option<&Task>, after: &Task) -> Res<()> {
    let closed = tasks::sets::closed_unmerged;
    if closed(after)
        && !before.is_some_and(closed)
        && let Some(project) = &after.project_id
    {
        let rows = app.read(|t| repo::project_tasks(t, project))?;
        hold(app, &reaching(&rows, &after.id), &after.key, false).await?;
        hold(app, &stacked_levels(&rows, &after.id), &after.key, true).await?;
    }
    let reason = after.attention_reason.as_deref().filter(|r| after.status == Status::NeedsAttention && is_held_reason(Some(r)));
    if let Some(reason) = reason.filter(|r| before.and_then(|b| b.attention_reason.as_deref()) != Some(r)) {
        say(app, &after.id, "warning", reason, None);
    }
    // Its pull request goes where it merges now.
    let of = |t: &Task| (t.merges_into.clone(), t.base_branch.clone());
    if after.branch.is_some() && before.is_some_and(|b| of(b) != of(after)) {
        follow_base(app, after).await?;
    }
    Ok(())
}
async fn hold(app: &App, incoming: &[&Task], key: &str, stacked: bool) -> Res<()> {
    let reason = held_reason(Some(key), false, stacked);
    for x in incoming.iter().filter(|x| x.status != Status::Done && x.kind == TaskKind::Task) {
        if x.running {
            // At its run's end it is.
            say(app, &x.id, "warning", &reason, None);
            continue;
        }
        let ask = |t: &Task| {
            if t.running {
                return None;
            }
            let mut edit = Edit::of(t);
            put!(edit.status = Status::NeedsAttention);
            put!(edit.attention_reason = Some(reason.clone()));
            put!(edit.merging = false);
            put!(edit.remerge = false);
            put!(edit.merge_approval = None);
            Some(edit)
        };
        change(app, &x.id, Actor::Board, ask).await?;
    }
    Ok(())
}

//! The merge queue (docs/plan/07-git-merge-review.md, Merge): the agent merges, the board queues, gates and observes.
//! Tasks moved to Ready for merge merge one at a time per lane (the branch they merge into), in the column's order. The
//! queue is worked out from the task rows each time (`tasks::lanes`, `decide`) and never kept.

pub mod decide;
pub mod gate;
pub mod landed;
mod request;
pub mod targets;
#[cfg(test)]
mod tests;

use serde_json::json;

use crate::app::App;
use crate::contract::types::*;
use crate::error::Res;
use crate::git::base::project_of;
use crate::git::stacks::base;
use crate::platform::changes::Actor;
use crate::platform::lock::Lock;
use crate::platform::row::Rows;
use crate::runs::finish::APPROVAL;
use crate::runs::queue::Outgoing;
use crate::tasks::lanes::{is_merged, start_task};
use crate::tasks::repo::{self, Edit, put};
use crate::tasks::sets::{lead_of, waits_for};
use crate::workflows::facts;
use crate::{runs, tasks, telemetry, threads, warn};

/// Says something in a thread, which may be gone.
fn say(app: &App, id: &str, level: &str, text: &str, detail: Option<&str>) {
    let said = app.tx(|t| match detail {
        Some(detail) => threads::notice_with(t, id, level, text, detail),
        None => threads::notice(t, id, level, text),
    });
    if let Err(e) = said {
        warn!("merge", "task {id}: {e}");
    }
}
/// Changes a task, which may be gone by now; whether it was changed can be told from what it is after.
async fn change(app: &App, id: &str, by: Actor, decide: impl FnOnce(&Task) -> Option<Edit>) -> Res<Option<Task>> {
    tasks::unless_gone(tasks::change(app, id, by, decide).await)
}

/// The task needs attention, and still merges: it holds its lane until the user sorts it out.
async fn failed(app: &App, id: &str, why: String) -> Res<()> {
    say(app, id, "error", &why, None);
    let ask = |t: &Task| {
        let mut edit = Edit::of(t);
        put!(edit.status = Status::NeedsAttention);
        put!(edit.attention_reason = Some(why));
        Some(edit)
    };
    change(app, id, Actor::Board, ask).await.map(drop)
}
fn first_line(why: &str) -> &str {
    why.lines().next().unwrap_or("it failed")
}

/// Has the agent of a task whose merge needs the user's approval summarise it, out of the queue until the user decides.
async fn ask_approval(app: &App, id: &str) -> Res<()> {
    let mut asked = false;
    let wait = |t: &Task| {
        if t.merge_approval.is_some() || !t.merging || t.running {
            return None;
        }
        asked = true;
        let mut edit = Edit::of(t);
        put!(edit.merge_approval = Some(AssistantTaskMergeApproval::Pending));
        Some(edit)
    };
    let Some(task) = change(app, id, Actor::Board, wait).await?.filter(|_| asked) else { return Ok(()) };
    say(app, id, "info", "The merge waits for your approval: its agent summarizes what will be merged first", None);
    match gate::request_summary(app, &task).await {
        Ok(_) => Ok(()),
        Err(e) => failed(app, id, format!("Couldn't ask for a summary of the merge: {}", first_line(&e.text()))).await,
    }
}

/// Asks the agent of a task whose turn has come to merge it.
async fn ask_to_merge(app: &App, rows: &[Task], task: &Task) -> Res<()> {
    let text = app.read(|t| {
        let project = project_of(t, task)?;
        let into = base(t, task, project.as_ref())?;
        let (instructions, finish) = (facts::merge_instructions(t, task)?, facts::merge_finish(t, task)?);
        Ok(request::text(rows, task, project.as_ref(), into, instructions, finish))
    })?;
    let sent = match text {
        Ok(text) => runs::send(app, &task.id, Outgoing::board(text)).await.map(drop).map_err(|e| e.text()),
        Err(why) => Err(why),
    };
    match sent {
        Ok(()) => app.tx(|t| {
            let attrs = json!({"base": task.base_branch, "approved": task.merge_approval == Some(AssistantTaskMergeApproval::Approved)});
            telemetry::of_task(t, &task.id, json!({"event": "merge", "outcome": "requested", "attrs": attrs}));
            Ok(())
        }),
        // It still merges, so the lane waits for the user to sort it out.
        Err(why) => failed(app, &task.id, format!("Couldn't start the merge: {}", first_line(&why))).await,
    }
}

/// Whether a task may be in a set across repositories: a follower, or one made as a lead.
fn in_some_set(t: &Task) -> bool {
    t.lead_id.is_some() || t.set_branch.as_ref().is_some_and(|b| !b.is_empty())
}

/// Starts what a project's merge queue is ready for: in each lane that is free, its first task's agent is asked to
/// merge, and the merges that need approval are summarised. Safe to call at any time.
pub async fn reconcile(app: &App, project: &str) -> Res<()> {
    if app.config.no_agents {
        return Ok(());
    }
    // Two looks at a time could both give a lane away.
    let _held = app.lock(Lock::Merges, project).await;
    let found = app.read(|t| {
        let (Some(of), rows) = (crate::projects::repo::get(t, project)?, repo::project_tasks(t, project)?) else { return Ok(None) };
        if rows.is_empty() {
            return Ok(None);
        }
        let mut leads: Vec<&str> = rows.iter().filter(|t| t.status == Status::ReadyForMerge && t.merging && in_some_set(t)).map(lead_of).collect();
        leads.sort_unstable();
        leads.dedup();
        let mut sets = vec![];
        for lead in leads {
            sets.extend(repo::in_set(t, lead)?);
        }
        let facts = decide::Facts {
            tasks: &rows,
            finished: &repo::finished_last(t, project)?,
            archived: of.archived_at.is_some(),
            approval: gate::required(t, &rows[0])?,
            sets: &sets,
        };
        let plan = decide::lanes(&facts);
        Ok(Some((plan, rows)))
    })?;
    let Some((plan, rows)) = found else { return Ok(()) };
    for (id, told) in plan.leave_run {
        let leave = |t: &Task| {
            t.stack_run.as_ref()?;
            let mut edit = Edit::of(t);
            put!(edit.stack_run = None);
            Some(edit)
        };
        if change(app, &id, Actor::Board, leave).await?.is_some() && told {
            let text = "No longer merging with its stack as one: the level below it left the merge. It merges after that one, in its turn";
            say(app, &id, "info", text, None);
        }
    }
    for id in plan.summarise {
        ask_approval(app, &id).await?;
    }
    for id in plan.start {
        // As it is now: one moved out of the queue meanwhile isn't asked.
        let ready = |t: &Task| t.merging && !t.running && t.status == Status::ReadyForMerge && t.merge_approval != Some(AssistantTaskMergeApproval::Pending);
        if let Some(now) = app.read(|t| repo::get(t, &id))?.filter(ready) {
            ask_to_merge(app, &rows, &now).await?;
        }
    }
    Ok(())
}

/// Every project's queue, as the server starts.
pub async fn resume(app: &App) -> Res<()> {
    let projects: Vec<String> = app.read(|t| t.list("SELECT id FROM projects ORDER BY created_at", []))?;
    for id in projects {
        if let Err(e) = reconcile(app, &id).await {
            crate::error!("merge", "project {id}: looking at its merge queue failed: {e}");
        }
    }
    Ok(())
}

/// Whether a change may have freed or taken a lane, or changed who waits for one.
fn lane_moved(before: &Task, after: &Task) -> bool {
    let of = |t: &Task| {
        let merge = (t.merging, t.running, t.merge_approval, t.remerge, t.restack);
        (t.status, t.resolution, merge, t.stack_run.clone(), t.merges_into.clone(), t.lead_id.clone(), start_task(t).map(str::to_owned))
    };
    of(before) != of(after)
}

/// Follows a task's change: its approval's card, its set's threads, and the queues it may have moved.
pub async fn task_changed(app: &App, before: Option<&Task>, after: Option<&Task>) -> Res<()> {
    let is_pending = |t: &Task| t.merge_approval == Some(AssistantTaskMergeApproval::Pending);
    if let Some((was, now)) = before.zip(after) {
        if is_pending(was) && !is_pending(now) {
            app.tx(|t| gate::settle(t, &now.id))?;
        }
        let summarised = was.running && !now.running && now.merging && is_pending(now);
        if summarised && now.status == Status::NeedsAttention && now.attention_reason.as_deref() == Some(APPROVAL) {
            app.tx(|t| gate::ask(t, &now.id))?;
        }
        if !lane_moved(was, now) {
            return Ok(());
        }
    }
    let Some(task) = after.or(before) else { return Ok(()) };
    if let Some(project) = &task.project_id {
        reconcile(app, project).await?;
    }
    if !in_some_set(task) {
        return Ok(());
    }
    let set = app.read(|t| repo::in_set(t, lead_of(task)))?;
    if let Some(after) = after {
        tell_set(app, &set, before, after);
    }
    // One that came, went or failed may let the rest of its set merge, or hold them.
    let mut others: Vec<&String> = set.iter().filter_map(|t| t.project_id.as_ref()).filter(|p| Some(*p) != task.project_id.as_ref()).collect();
    others.sort_unstable();
    others.dedup();
    for project in others {
        reconcile(app, project).await?;
    }
    Ok(())
}

/// Tells a set's threads why one of it waits to merge, or that one's merge failed after others had merged.
fn tell_set(app: &App, set: &[Task], before: Option<&Task>, after: &Task) {
    if set.len() < 2 {
        return;
    }
    if after.status == Status::ReadyForMerge && after.merging && before.is_none_or(|b| b.status != Status::ReadyForMerge) {
        let waits = waits_for(&set.iter().collect::<Vec<_>>(), after);
        if !waits.is_empty() {
            say(app, &after.id, "info", &decide::set_waits(&waits), None);
        }
    }
    if !before.is_some_and(|b| decide::merge_failed(b, after)) {
        return;
    }
    let merged: Vec<&Task> = set.iter().filter(|t| t.id != after.id && is_merged(t)).collect();
    if !merged.is_empty() {
        let lead = set.iter().find(|t| t.id == lead_of(after)).unwrap_or(after);
        say(app, &lead.id, "warning", &decide::set_merge_failed(after, &merged), None);
    }
}

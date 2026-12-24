//! Stopping a workflow's run, and what becomes of its task when it ended without moving it.

use super::engine::{name_of, with_run};
use super::state::RunState;
use super::{facts, store};
use crate::app::App;
use crate::contract::types::*;
use crate::error::Res;
use crate::platform::changes::{Actor, Change};
use crate::platform::time;
use crate::review::{change, say};
use crate::runs::{self, run};
use crate::tasks::repo::{self, Edit, put};
use crate::{tasks, warn};

/// Ends a run and the agents of its steps: whether it was going. With `move_on`, its task goes where it belongs then.
pub async fn stop(app: &App, id: &str, why: &str, move_on: bool) -> Res<bool> {
    let stopped = with_run(app, id, |_, r| {
        if !r.is_running() {
            return Ok(None);
        }
        let at = time::now();
        let threads = r.end_nodes(why, &at);
        r.detail = Some(why.to_owned());
        r.finish(WorkflowRunState::Stopped, &at);
        Ok(Some((r.task_id.clone(), threads)))
    })?;
    let Some((task, threads)) = stopped else { return Ok(false) };
    app.workflows.forget(id);
    for thread in &threads {
        runs::stop(app, thread).await?;
    }
    if move_on {
        app.changes.offer(Change::WorkflowRunSettled { run: id.to_owned(), task, why: None });
    }
    Ok(true)
}
/// Stops a task's runs, but for those that wait for its agent with `keep_waiting`.
pub async fn stop_all(app: &App, task: &str, why: &str, move_on: bool, keep_waiting: bool) -> Res<bool> {
    let mut any = false;
    for r in app.read(|t| store::running(t, Some(task)))? {
        if !keep_waiting || r.waiting_column().is_none() {
            any |= stop(app, &r.id, why, move_on).await?;
        }
    }
    Ok(any)
}

/// Moves a task on, or says why it couldn't be.
async fn moved(app: &App, task: &str, status: Status, by: &Actor, what: &str) -> bool {
    let patch = TaskPatch { status: Some(status), ..TaskPatch::default() };
    match tasks::update(app, task, &patch, by).await {
        Ok(_) => true,
        Err(e) => {
            say(app, task, "warning", what, Some(&e.text()));
            false
        }
    }
}
/// Says what a task needs the user for, while it does.
pub async fn attention(app: &App, task: &str, reason: String) {
    let say = |_: &crate::platform::db::Tx<'_>, t: &Task| {
        let mut edit = Edit::of(t);
        put!(edit.attention_reason = Some(reason));
        Ok((t.status == Status::NeedsAttention).then_some((edit, ())))
    };
    if let Err(e) = change(app, task, say).await {
        warn!("workflows", "task {task}: {e}");
    }
}

/// Whether a task sits in a column with nobody at work on it.
fn idles(app: &App, task: &str, status: Status) -> Res<bool> {
    app.read(|t| {
        let idle = repo::get(t, task)?.is_some_and(|x| x.status == status && !x.running && !x.waiting && !x.merging);
        Ok(idle && !run::has_active(t, task)?)
    })
}
fn goes_on_after_work(app: &App, task: &str, but: Option<&str>) -> Res<bool> {
    let running = app.read(|t| store::running(t, Some(task)))?;
    Ok(running.iter().any(|r| r.source == WorkflowRunSource::Finished && Some(r.id.as_str()) != but))
}

const STUCK: &str = "Couldn't move the task on after its workflow";
/// Moves a task to In review whose agent is done, when no workflow keeps it any more.
pub async fn unheld(app: &App, task: &str) -> Res<()> {
    if idles(app, task, Status::InProgress)? && !goes_on_after_work(app, task, None)? {
        moved(app, task, Status::InReview, &Actor::Board, STUCK).await;
    }
    Ok(())
}
/// Tells the user of a merged task that no workflow moved to Done.
pub async fn merge_left(app: &App, task: &str, reason: String) -> Res<()> {
    let left = app.read(|t| {
        let waits = repo::get(t, task)?.is_some_and(|x| x.status == Status::ReadyForMerge && !x.merging && !x.running);
        Ok(waits && !run::has_active(t, task)?)
    })?;
    if left && moved(app, task, Status::NeedsAttention, &Actor::Board, "Couldn't move the task on after its merge").await {
        attention(app, task, reason).await;
    }
    Ok(())
}

/// A run ended: its task goes on to In review, or to the user when something went wrong, if the run didn't move it.
pub async fn release(app: &App, id: &str, why: Option<&str>) -> Res<()> {
    let Some(r) = app.read(|t| store::run(t, id))? else { return Ok(()) };
    let (name, task) = (name_of(app, &r)?, r.task_id.as_str());
    match r.source {
        WorkflowRunSource::Merged => return merge_left(app, task, r.merge_left_reason(&name, why)).await,
        WorkflowRunSource::Finished if idles(app, task, Status::InProgress)? => {}
        _ => return Ok(()),
    }
    if app.read(|t| facts::ran_since(t, task, r.task_run.as_deref()))? || goes_on_after_work(app, task, Some(id))? {
        return Ok(());
    }
    released(app, &r, &name, why).await;
    Ok(())
}
async fn released(app: &App, r: &RunState, name: &str, why: Option<&str>) {
    let by = Actor::Workflow { run: r.id.clone(), chain: 0 };
    let task = r.task_id.as_str();
    let Some(reason) = r.release_reason(name, why) else {
        say(app, task, "info", &format!("The workflow \"{name}\" ended without moving the task, so it goes to In review"), None);
        moved(app, task, Status::InReview, &by, STUCK).await;
        return;
    };
    if moved(app, task, Status::NeedsAttention, &by, STUCK).await {
        attention(app, task, reason).await;
    }
}

//! Runs of workflows: what each one's steps come to, one after the other (docs/plan/10-automation.md).

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::json;
use tokio::sync::watch;

use super::state::{Done, RunState, latest_runs};
use super::{advance, start, step, stop, store};
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Res, not_found};
use crate::platform::changes::{ReviewOutcome, WorkflowDue};
use crate::platform::db::Tx;
use crate::platform::lock::held;
use crate::platform::time;
use crate::review::model::refused;
use crate::review::say;
use crate::tasks::repo;
use crate::warn;

/// What is known of the runs that go on, until the server stops.
pub struct State {
    /// How many times in a row workflows moved a task, by the run that was started so.
    chains: Mutex<HashMap<String, i64>>,
    /// How much goes on beside the reactor.
    going: watch::Sender<usize>,
}
impl Default for State {
    fn default() -> Self {
        Self { chains: Mutex::default(), going: watch::Sender::new(0) }
    }
}
impl State {
    pub fn chain(&self, run: &str) -> i64 {
        held(&self.chains).get(run).copied().unwrap_or(0)
    }
    pub fn set_chain(&self, run: &str, chain: i64) {
        if chain > 0 {
            held(&self.chains).insert(run.to_owned(), chain);
        }
    }
    pub fn forget(&self, run: &str) {
        held(&self.chains).remove(run);
    }
    /// Until nothing goes on beside the reactor.
    #[cfg(test)]
    pub async fn idle(&self) {
        let _ = self.going.subscribe().wait_for(|n| *n == 0).await;
    }
}

/// Goes on with something for a task without holding up what else changes. What goes wrong is said in its thread.
pub fn beside(app: &App, task: &str, what: String, work: impl Future<Output = Res<()>> + Send + 'static) {
    app.workflows.going.send_modify(|n| *n += 1);
    let (app, task) = (app.clone(), task.to_owned());
    tokio::spawn(async move {
        // In a task of its own, so that a panic isn't work that never ends.
        let done = tokio::spawn(work).await.unwrap_or_else(|e| Err(crate::error::defect(e.to_string())));
        if let Err(e) = done {
            warn!("workflows", "task {task}: {what}: {e}");
            say(&app, &task, "warning", &what, Some(&e.text()));
        }
        app.workflows.going.send_modify(|n| *n -= 1);
    });
}

pub fn runs_changed(t: &Tx<'_>, task: &str) {
    t.emit(json!({"type": "workflow_runs_changed", "task_id": task}));
}
/// Changes a run, unless it is gone or nothing of it changed.
pub fn with_run<A>(app: &App, id: &str, change: impl FnOnce(&Tx<'_>, &mut RunState) -> Res<Option<A>>) -> Res<Option<A>> {
    app.tx(|t| {
        let Some(before) = store::run(t, id)? else { return Ok(None) };
        let mut run = before.clone();
        let out = change(t, &mut run)?;
        if run != before {
            store::save_run(t, &run)?;
            runs_changed(t, &run.task_id);
        }
        Ok(out)
    })
}
/// Records what came of a node, unless the run went on without it.
pub fn record(app: &App, run: &str, node: &str, done: Done) -> Res<bool> {
    let recorded = with_run(app, run, |_, r| Ok(r.runs(node).then(|| r.record(node, done, &time::now()))));
    Ok(recorded?.is_some())
}
pub fn name_of(app: &App, run: &RunState) -> Res<String> {
    app.read(|t| store::name(t, &run.workflow_id))
}

// What the board and its users ask.

/// Runs a workflow on a task by hand.
pub async fn run(app: &App, workflow: &str, task: &str) -> Res<WorkflowRun> {
    let how = start::How { source: WorkflowRunSource::Manual, at: None, chain: 0 };
    let ran = start::start(app, workflow, task, how).await?.ok_or_else(|| refused("the workflow didn't run"))?;
    named(app, &ran)
}
fn named(app: &App, run: &RunState) -> Res<WorkflowRun> {
    let name = app.read(|t| store::get(t, &run.workflow_id))?.map(|w| w.name);
    Ok(WorkflowRun { workflow_name: name, ..run.run.clone() })
}

pub async fn stop_run(app: &App, id: &str) -> Res<bool> {
    app.read(|t| store::run(t, id))?.ok_or_else(|| not_found("workflow run", id))?;
    stop::stop(app, id, "Stopped by the user.", true).await
}
/// The user's Stop of a task: whether anything was running.
pub async fn stop_task(app: &App, task: &str) -> Res<bool> {
    let reviews = crate::review::reviews::stop_task(app, task).await?;
    let workflows = stop::stop_all(app, task, "Stopped by the user.", true, false).await?;
    if workflows {
        say(app, task, "warning", "Workflow stopped", None);
    }
    Ok(reviews || workflows)
}
/// Stops the runs of a workflow that wait for an agent's work in a column.
pub async fn stop_waiting(app: &App, workflow: &str, why: &str) -> Res<()> {
    for r in app.read(|t| store::running(t, None))?.iter().filter(|r| r.workflow_id == workflow && r.waiting_column().is_some()) {
        stop::stop(app, &r.id, why, true).await?;
    }
    Ok(())
}
/// Stops all of its runs: the tasks it ever ran on.
pub async fn stop_workflow(app: &App, workflow: &str, why: &str) -> Res<Vec<String>> {
    for r in app.read(|t| store::running(t, None))?.iter().filter(|r| r.workflow_id == workflow) {
        stop::stop(app, &r.id, why, true).await?;
    }
    app.read(|t| store::tasks_of(t, workflow))
}

pub fn runs_of_task(app: &App, id: &str) -> Res<TaskWorkflowRuns> {
    let (all, workflows) = app.read(|t| {
        let task = repo::need(t, id)?;
        let workflows = task.project_id.as_deref().filter(|_| task.kind == TaskKind::Task).map_or(Ok(vec![]), |p| store::list(t, p))?;
        Ok((store::of_task(t, id)?, workflows))
    })?;
    let runs = latest_runs(&all, true).into_iter().map(|r| named(app, r)).collect::<Res<_>>()?;
    let of = |w: Workflow| TaskWorkflowRunsWorkflow { id: w.id, name: w.name, enabled: w.enabled };
    Ok(TaskWorkflowRuns { runs, workflows: workflows.into_iter().map(of).collect() })
}

// What changed on the board.

/// The run of a step's thread ended.
pub async fn step_ended(app: &App, thread: &str, run: &str, outcome: &ReviewOutcome, attention: Option<&str>) -> Res<()> {
    let Some((id, task)) = step::ended(app, thread, run, outcome, attention)? else { return Ok(()) };
    let own = app.clone();
    beside(app, &task, "Couldn't go on with the workflow".into(), async move { advance::advance(&own, &id).await });
    Ok(())
}
/// The task's agent said its work is done, or that it's merged.
pub async fn work_done(app: &App, task: &str, due: Option<&WorkflowDue>, merge_finished: bool) -> Res<()> {
    if let Some(due) = due {
        start::finished(app, task, due).await?;
    }
    if merge_finished {
        start::merge_finished(app, task).await?;
    }
    Ok(())
}
/// The task's agent works on it again, so what a run made of the work before is out of date.
pub async fn supersede(app: &App, task: &str) -> Res<()> {
    stop::stop_all(app, task, "Stopped because the agent started working on the task again.", false, true).await.map(drop)
}

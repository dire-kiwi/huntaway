//! What starts a workflow on a task: its move to a column, its agent's work being done, its merge, or the user.

use std::collections::BTreeMap;

use super::engine::{beside, record, runs_changed, with_run};
use super::graph::status_label;
use super::state::{Done, RunState, pending};
use super::stop::{merge_left, stop, unheld};
use super::values::Source;
use super::{advance, facts, store};
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Res, invalid};
use crate::git::run::git;
use crate::platform::changes::{Actor, WorkflowDue};
use crate::platform::db::Tx;
use crate::platform::lock::Lock;
use crate::platform::{text::plural, text::uuid, time};
use crate::projects;
use crate::review::{model::refused, say, worked_since};
use crate::runs::{self, queue::Outgoing, run};
use crate::tasks::lanes::is_merged;
use crate::tasks::repo;
use crate::threads;

/// How many times in a row workflows may move a task.
const MAX_CHAIN: i64 = 10;

#[derive(Clone, Debug)]
pub struct How {
    pub source: WorkflowRunSource,
    /// The node to start at, when it's known.
    pub at: Option<String>,
    pub chain: i64,
}
impl How {
    fn by(source: WorkflowRunSource, at: &str) -> Self {
        Self { source, at: Some(at.to_owned()), chain: 0 }
    }
}

/// What a run starts with.
struct Ready {
    w: Workflow,
    task: Task,
    project: Project,
    from: String,
    /// Whether the task's agent has work in the column first.
    waits: bool,
    previous: Option<RunState>,
    task_run: Option<String>,
}

/// Whether the workflow is to run now. Nothing when it isn't, and `Err` says why when the user asked for it.
fn ready(t: &Tx<'_>, workflow: &str, task: &str, how: &How) -> Res<Result<Ready, String>> {
    use WorkflowRunSource as By;
    let (w, task) = (store::need(t, workflow)?, repo::need(t, task)?);
    if task.kind != TaskKind::Task || task.project_id.as_ref() != Some(&w.project_id) {
        return Err(invalid("task_id", "a workflow runs only on its own project's tasks"));
    }
    let project = projects::repo::need(t, &w.project_id)?;
    let no = |why: String| Ok(Err(why));
    let manual = how.source == By::Manual;
    if project.archived_at.is_some() {
        return no("the project is archived".into());
    }
    if !manual && (!w.enabled || !project.use_workflows) {
        return no("it's off".into());
    }
    let own = match how.source {
        By::Finished => Status::InProgress,
        By::Merged => Status::ReadyForMerge,
        By::Status | By::Manual => task.status,
    };
    let from = match &how.at {
        _ if manual => w.graph.trigger().or_else(|| w.graph.column(own)),
        Some(at) => w.graph.node(at),
        None => w.graph.column(own),
    };
    let Some(from) = from else {
        return no(format!("it has no start, nor a node for the task's column ({})", status_label(task.status)));
    };
    let is_there = match how.source {
        By::Manual => true,
        By::Status => from.column() == Some(task.status),
        By::Finished => from.is_column() && task.status != Status::Done && !task.merging,
        By::Merged => from.is_column() && (task.status == Status::Done || (task.status == Status::ReadyForMerge && !task.merging)),
    };
    if !is_there {
        return no("the task isn't there any more".into());
    }
    let waits = how.source == By::Status && w.graph.waits_at(from);
    if !manual && !waits && how.source != By::Finished && w.graph.flow_from(from.id()).next().is_none() {
        return no("nothing comes after it".into());
    }
    if how.source != By::Merged && run::has_active(t, &task.id)? {
        return no("the task's agent is still working".into());
    }
    if store::running(t, Some(&task.id))?.iter().any(|r| r.workflow_id == w.id && r.started_at(from.id())) {
        return no("it's already running on this task".into());
    }
    let previous = store::latest(t, &w.id, &task.id)?;
    let task_run = run::latest(t, &task.id)?.map(|r| r.id);
    if matches!(how.source, By::Finished | By::Merged) && previous.as_ref().is_some_and(|p| p.source == how.source && p.task_run == task_run) {
        return no("it ran after this work already".into());
    }
    let from = from.id().to_owned();
    Ok(Ok(Ready { w, task, project, from, waits, previous, task_run }))
}

/// The run as it starts, and what the task's agent is sent when it has work in the column first.
async fn begin(app: &App, workflow: &str, task: &str, how: &How) -> Res<Option<(RunState, Option<String>)>> {
    let manual = how.source == WorkflowRunSource::Manual;
    let skip = |why: String| if manual { Err(refused(format!("Can't run the workflow: {why}"))) } else { Ok(None) };
    let _held = app.lock(Lock::Workflows, task).await;
    let ready = match app.read(|t| ready(t, workflow, task, how))? {
        Ok(ready) => ready,
        Err(why) => return skip(why),
    };
    let Ready { w, task, project, from, waits, previous, task_run } = ready;
    let head = match task.worktree_path.as_deref().filter(|_| task.worktree_state == WorktreeState::Ready) {
        Some(dir) => git(app, dir).commit("HEAD").await,
        None => None,
    };
    let started = app.tx(|t| {
        if how.source != WorkflowRunSource::Merged && worked_since(t, &task.id, task_run.as_deref())? {
            return Ok(None);
        }
        let at = time::now();
        let mut nodes = pending(&w.graph);
        let is_trigger = matches!(w.graph.node(&from), Some(WorkflowNode::Trigger { .. }));
        let first = WorkflowNodeRun {
            state: if waits { WorkflowNodeRunState::Running } else { WorkflowNodeRunState::Done },
            port: (!waits).then(|| if is_trigger { "out" } else { "done" }.to_owned()),
            start: Some(true),
            started_at: Some(at.clone()),
            finished_at: (!waits).then(|| at.clone()),
            ..WorkflowNodeRun::default()
        };
        nodes.insert(from.clone(), first);
        let run = WorkflowRun {
            id: uuid(),
            workflow_id: w.id.clone(),
            task_id: task.id.clone(),
            source: how.source,
            head,
            graph: w.graph.clone(),
            nodes,
            rounds: previous.filter(|_| !manual).map_or_else(BTreeMap::new, |p| p.run.rounds),
            created_at: at.clone(),
            updated_at: at,
            ..WorkflowRun::default()
        };
        let run = RunState { run, task_run };
        store::insert_run(t, &run)?;
        runs_changed(t, &task.id);
        threads::notice(t, &task.id, "info", &format!("Running the workflow \"{}\"", w.name))?;
        let text = match run.graph.node(&from).filter(|_| waits) {
            Some(column) => Some(Source::of(t, &w, &task, Some(&project), Some(&run))?.column_text(column, "")),
            None => None,
        };
        Ok(Some((run, text)))
    })?;
    let Some((run, text)) = started else { return skip("the task's agent is working again".into()) };
    app.workflows.set_chain(&run.id, how.chain);
    Ok(Some((run, text)))
}

/// Runs a workflow on a task: the run once its first steps started, or nothing when it isn't to run now.
pub async fn start(app: &App, workflow: &str, task: &str, how: How) -> Res<Option<RunState>> {
    let Some((run, text)) = begin(app, workflow, task, &how).await? else { return Ok(None) };
    if let Some(text) = text
        && let Err(why) = runs::send(app, task, Outgoing::board(text)).await
        && let Some(column) = run.start_node()
    {
        record(app, &run.id, column.id(), Done::failed(format!("couldn't send the agent the column's prompt: {}", why.text())))?;
    }
    advance::advance(app, &run.id).await?;
    app.read(|t| store::run(t, &run.id))
}

fn later(app: &App, w: &Workflow, task: &str, how: How) {
    let (own, workflow, id) = (app.clone(), w.id.clone(), task.to_owned());
    let what = format!("Couldn't run the workflow \"{}\"", w.name);
    beside(app, task, what, async move { start(&own, &workflow, &id, how).await.map(drop) });
}

/// Whether a run that ended moved the task to the column it started at itself, so it doesn't start there again.
fn came_back(t: &Tx<'_>, cause: &Actor, w: &Workflow, node: &str) -> Res<bool> {
    let Actor::Workflow { run, .. } = cause else { return Ok(false) };
    let run = store::run(t, run)?.filter(|r| !r.is_running() && r.workflow_id == w.id);
    Ok(run.is_some_and(|r| r.start_node().is_some_and(|n| n.id() == node)))
}

/// A task moved: the runs that waited for its agent where it was end, and those of its new column start.
pub async fn moved(app: &App, task: &Task, cause: &Actor) -> Res<()> {
    let Some(project) = task.project_id.as_deref().filter(|_| task.kind == TaskKind::Task) else { return Ok(()) };
    if matches!(task.task_type, Some(TaskType::Stack | TaskType::Learning)) {
        return Ok(());
    }
    let id = task.id.as_str();
    if !matches!(task.status, Status::InProgress | Status::NeedsAttention) {
        for r in app.read(|t| store::running(t, Some(id)))? {
            if let Some(left) = r.waiting_column().and_then(WorkflowNode::column).filter(|s| *s != task.status) {
                stop(app, &r.id, &format!("Stopped because the task left {}.", status_label(left)), true).await?;
            }
        }
    }
    if matches!(task.status, Status::InProgress | Status::ReadyForMerge) {
        return Ok(());
    }
    let at = |w: &Workflow, status: Status| w.graph.column(status).map(|n| n.id().to_owned()).unwrap_or_default();
    if is_merged(task) {
        for w in app.read(|t| facts::with_column(t, project, Status::ReadyForMerge))? {
            later(app, &w, id, How::by(WorkflowRunSource::Merged, &at(&w, Status::ReadyForMerge)));
        }
    }
    let due = app.read(|t| {
        let mut due = facts::with_column(t, project, task.status)?;
        let mut kept = vec![];
        for w in due.drain(..) {
            if !came_back(t, cause, &w, &at(&w, task.status))? {
                kept.push(w);
            }
        }
        Ok(kept)
    })?;
    let chain = if let Actor::Workflow { chain, .. } = cause { chain + 1 } else { 0 };
    if chain >= MAX_CHAIN && !due.is_empty() {
        let names: Vec<String> = due.iter().map(|w| format!("\"{}\"", w.name)).collect();
        let which = plural(due.len(), "workflow").split_once(' ').map(|(_, w)| w.to_owned()).unwrap_or_default();
        let text = format!("Didn't run the {which} {}: workflows have moved the task {chain} times in a row", names.join(", "));
        let detail =
            "Their steps may be moving the task from column to column and back. Moving the task yourself (or running a workflow by hand) starts again.";
        say(app, id, "warning", &text, Some(detail));
        return Ok(());
    }
    for w in due {
        later(app, &w, id, How { chain, ..How::by(WorkflowRunSource::Status, &at(&w, task.status)) });
    }
    Ok(())
}

/// The task's agent is done in a column: the run that waited for it goes on, or its workflow starts.
pub async fn finished(app: &App, task: &str, due: &WorkflowDue) -> Res<()> {
    let own = app.clone();
    let id = task.to_owned();
    let Some(run) = &due.run_id else {
        let name = app.read(|t| store::name(t, &due.workflow_id))?;
        let (workflow, how) = (due.workflow_id.clone(), How::by(WorkflowRunSource::Finished, &due.node));
        beside(app, task, "Couldn't move the task on after its workflow".into(), async move {
            match start(&own, &workflow, &id, how).await {
                Ok(Some(_)) => return Ok(()),
                Ok(None) => {}
                Err(why) => {
                    let name = if name.is_empty() { &workflow } else { &name };
                    say(&own, &id, "warning", &format!("Couldn't run the workflow \"{name}\""), Some(&why.text()));
                }
            }
            unheld(&own, &id).await
        });
        return Ok(());
    };
    let goes_on = with_run(app, run, |t, r| {
        if !r.runs(&due.node) {
            return Ok(None);
        }
        r.source = WorkflowRunSource::Finished;
        r.task_run = run::latest(t, task)?.map(|r| r.id);
        r.record(&due.node, Done::port("done"), &time::now());
        Ok(Some(()))
    })?;
    if goes_on.is_none() {
        return unheld(app, task).await;
    }
    let run = run.clone();
    beside(app, task, "Couldn't go on with the workflow".into(), async move { advance::advance(&own, &run).await });
    Ok(())
}

/// The task's agent said it's merged, which its workflow moves to Done.
pub async fn merge_finished(app: &App, id: &str) -> Res<()> {
    let found = app.read(|t| {
        let Some(task) = repo::get(t, id)? else { return Ok(None) };
        Ok(Some(facts::moves_merged(t, &task)?))
    })?;
    let w = match found {
        None => return Ok(()),
        Some(None) => return merge_left(app, id, "The agent said the task is merged, but no workflow that's on moves it to Done now".into()).await,
        Some(Some((w, _))) => w,
    };
    let node = w.graph.column(Status::ReadyForMerge).map(|n| n.id().to_owned()).unwrap_or_default();
    let (own, task) = (app.clone(), id.to_owned());
    beside(app, id, "Couldn't move the task on after its merge".into(), async move {
        let name = &w.name;
        let reason = match start(&own, &w.id, &task, How::by(WorkflowRunSource::Merged, &node)).await {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => format!("The workflow \"{name}\" didn't start after the merge, so it didn't move the task to Done"),
            Err(why) => format!("Couldn't run the workflow \"{name}\" after the merge: {}", why.text().lines().next().unwrap_or_default()),
        };
        merge_left(&own, &task, reason).await
    });
    Ok(())
}

/// Takes up the runs there were when the server stopped. What was at work on something then has failed.
pub async fn resume(app: &App) -> Res<()> {
    let running = app.read(|t| store::running(t, None))?;
    for r in &running {
        with_run(app, &r.id, |t, now| {
            let at = time::now();
            let steps: Vec<WorkflowNode> = now.steps().filter(|n| now.runs(n.id())).cloned().collect();
            for n in steps {
                let is_agent = matches!(n, WorkflowNode::Agent { .. });
                let thread = now.nodes.get(n.id()).and_then(|r| r.thread_id.clone());
                let at_work = match thread.filter(|_| is_agent) {
                    Some(thread) => run::has_active(t, &thread)?,
                    None => n.is_column() && now.started_at(n.id()),
                };
                if !at_work {
                    let what = if is_agent { "the server stopped before this step's agent started" } else { "the server stopped while this ran" };
                    now.record(n.id(), Done::failed(format!("Interrupted: {what}.")), &at);
                }
            }
            Ok(Some(()))
        })?;
        let (own, id) = (app.clone(), r.id.clone());
        beside(app, &r.task_id, "Couldn't go on with the workflow".into(), async move { advance::advance(&own, &id).await });
    }
    let handed_over = app.read(|t| {
        let mut out = vec![];
        for p in projects::repo::all(t)? {
            let finished = repo::finished_last(t, &p.id)?;
            let waits = |t: &Task| t.status == Status::ReadyForMerge && !t.merging && !t.running && finished.contains(&t.id);
            if !finished.is_empty() {
                out.extend(repo::project_tasks(t, &p.id)?.into_iter().filter(waits).map(|t| t.id));
            }
        }
        Ok(out)
    })?;
    for id in handed_over {
        if !running.iter().any(|r| r.task_id == id && r.source == WorkflowRunSource::Merged) {
            merge_finished(app, &id).await?;
        }
    }
    Ok(())
}

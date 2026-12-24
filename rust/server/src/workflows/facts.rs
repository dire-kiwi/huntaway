//! What a project's workflow says about a task that starts, merges or finishes.

use rusqlite::Connection;

use super::graph::asks_finish;
use super::state::RunState;
use super::store;
use super::values::{Source, project_start};
use crate::contract::types::{Project, Status, Task, TaskKind, Workflow, WorkflowNode};
use crate::error::Res;
use crate::platform::text::some;
use crate::projects;
use crate::prompts::workflow_done::workflow_merge_finish;
use crate::runs::run;
use crate::tasks::kind::{self, Thread};
use crate::tasks::repo;

/// What its workflow does once the task's agent is done in a column.
#[derive(Clone, Debug)]
pub struct FinishDue {
    pub workflow_id: String,
    pub node: String,
    pub status: Status,
    pub run_id: Option<String>,
    /// Whether the agent must say that it is done.
    pub asks_finish: bool,
    pub note: String,
}

fn project_of(c: &Connection, id: &str) -> Res<Option<Project>> {
    projects::repo::get(c, id)
}
/// The project's workflows that are on and have a column.
pub fn with_column(c: &Connection, project: &str, status: Status) -> Res<Vec<Workflow>> {
    if !project_of(c, project)?.is_some_and(|p| p.use_workflows) {
        return Ok(vec![]);
    }
    Ok(store::list(c, project)?.into_iter().filter(|w| w.enabled && w.graph.column(status).is_some()).collect())
}
/// The workflow in whose column the task's agent works.
pub fn working(c: &Connection, task: &Task, status: Status) -> Res<Option<Workflow>> {
    let Some(project) = task.project_id.as_deref().filter(|_| task.kind == TaskKind::Task) else { return Ok(None) };
    let works = |w: &Workflow| w.graph.column(status).is_some_and(|n| w.graph.waits_at(n));
    Ok(with_column(c, project, status)?.into_iter().find(works))
}
/// Whether a task's first prompt has its project's instructions.
pub fn takes_start(task: &Task) -> bool {
    kind::of(task) == Thread::Code
}
/// Whether the task's agent has run again since a run.
pub fn ran_since(c: &Connection, task: &str, last: Option<&str>) -> Res<bool> {
    Ok(run::latest(c, task)?.is_some_and(|r| Some(r.id.as_str()) != last))
}
/// The workflow that moves the merged task to Done, and what else it does then.
pub fn moves_merged(c: &Connection, task: &Task) -> Res<Option<(Workflow, Vec<String>)>> {
    let Some(w) = working(c, task, Status::ReadyForMerge)? else { return Ok(None) };
    let then = w.graph.column(Status::ReadyForMerge).and_then(|n| w.graph.merge_finish(n));
    Ok(then.map(|then| (w, then)))
}

fn text_of(c: &Connection, task: &Task, w: &Workflow, text: impl FnOnce(&Source<'_>, &WorkflowNode) -> String, status: Status) -> Res<Option<String>> {
    let project = task.project_id.as_deref().map_or(Ok(None), |p| project_of(c, p))?;
    let source = Source::of(c, w, task, project.as_ref(), None)?;
    Ok(w.graph.column(status).map(|n| text(&source, n)))
}
/// What its workflow starts it with, instead of the project's instructions.
pub fn start_instructions(c: &Connection, task: &Task) -> Res<Option<String>> {
    if !takes_start(task) || !repo::exists(c, &task.id)? {
        return Ok(None);
    }
    let Some(w) = working(c, task, Status::InProgress)? else { return Ok(None) };
    text_of(c, task, &w, |s, n| s.column_text(n, &project_start(s.project)), Status::InProgress)
}
/// Whether the board opens its pull request itself.
pub fn board_opens_pr(c: &Connection, task: &Task) -> Res<bool> {
    if task.merging || task.remerge {
        return Ok(false);
    }
    let found = working(c, task, Status::InProgress)?;
    Ok(found.is_some_and(|w| w.graph.column(Status::InProgress).is_some_and(|n| w.graph.opens_pr(n.id()))))
}
/// How its workflow has its agent merge it.
pub fn merge_instructions(c: &Connection, task: &Task) -> Res<Option<String>> {
    let Some(w) = working(c, task, Status::ReadyForMerge)? else { return Ok(None) };
    let own = |s: &Source<'_>, n: &WorkflowNode| match n {
        WorkflowNode::Column { id, prompt, .. } => s.input(id, "prompt", prompt),
        _ => String::new(),
    };
    Ok(text_of(c, task, &w, own, Status::ReadyForMerge)?.as_deref().and_then(some))
}
/// How the agent says it's merged, when its workflow then moves it to Done.
pub fn merge_finish(c: &Connection, task: &Task) -> Res<Option<String>> {
    Ok(moves_merged(c, task)?.map(|(_, then)| workflow_merge_finish(&then)))
}

pub fn finish_due(c: &Connection, task: &Task) -> Res<Option<FinishDue>> {
    let Some(id) = task.project_id.as_deref().filter(|_| task.kind == TaskKind::Task) else { return Ok(None) };
    if project_of(c, id)?.is_none_or(|p| p.archived_at.is_some()) {
        return Ok(None);
    }
    let due = |w: &str, g: &crate::contract::types::WorkflowGraph, n: &WorkflowNode, run: Option<&RunState>| FinishDue {
        workflow_id: w.to_owned(),
        node: n.id().to_owned(),
        status: n.column().unwrap_or_default(),
        run_id: run.map(|r| r.id.clone()),
        asks_finish: asks_finish(n, takes_start(task)),
        note: g.done_note(n),
    };
    for r in store::running(c, Some(&task.id))? {
        if let Some(n) = r.waiting_column()
            && ran_since(c, &task.id, r.task_run.as_deref())?
        {
            return Ok(Some(due(&r.workflow_id, &r.graph, n, Some(&r))));
        }
    }
    let goes_on = |w: &&Workflow| w.graph.column(Status::InProgress).is_some_and(|n| n.finishes() || w.graph.flow_from(n.id()).next().is_some());
    let found = with_column(c, id, Status::InProgress)?;
    Ok(found.iter().find(goes_on).and_then(|w| Some(due(&w.id, &w.graph, w.graph.column(Status::InProgress)?, None))))
}

/// A message to its agent, with how to say that the work is done.
pub fn with_finish(c: &Connection, task: &Task, text: String) -> Res<String> {
    let Some(w) = working(c, task, Status::InProgress)?.filter(|_| takes_start(task)) else { return Ok(text) };
    let note = w.graph.column(Status::InProgress).filter(|n| n.finishes()).map(|n| w.graph.done_note(n));
    Ok(noted(text, &note.unwrap_or_default()))
}
pub fn with_due_finish(c: &Connection, task: &Task, due: Option<&FinishDue>, text: String) -> Res<String> {
    match due.filter(|d| d.asks_finish) {
        Some(due) => Ok(noted(text, &due.note)),
        None => with_finish(c, task, text),
    }
}
fn noted(text: String, note: &str) -> String {
    if note.is_empty() || text.contains(note) { text } else { format!("{text}\n\n{note}") }
}

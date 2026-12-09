//! The workflows' rows as values (apps/server/src/workflows/WorkflowStore.ts over `huntaway_store::rows::workflow`):
//! a workflow and a run read leniently from their JSON columns (a column that doesn't read is the column's fallback, as
//! `JsonColumn` does) and written as the TypeScript writes them (`JSON.stringify`, a run's nodes and rounds by key).
//! The events that tell the board to read them again are here too.

use huntaway_platform::db::Tx;
use huntaway_protocol::contracts::{
    Workflow, WorkflowGraph, WorkflowNodeRun, WorkflowRunSource, WorkflowRunState,
};
use huntaway_store::rows::workflow::{self as rows, RunRow, WorkflowRow};
use indexmap::IndexMap;
use rusqlite::Connection;
use serde_json::{Value, json};

use super::graph::{RunState, js_sorted};

fn empty_graph() -> WorkflowGraph {
    WorkflowGraph {
        nodes: vec![],
        edges: vec![],
    }
}

fn graph_of(text: &str) -> WorkflowGraph {
    huntaway_protocol::json_text::from_str(text).unwrap_or_else(|_| empty_graph())
}

/// JSON text as `JSON.stringify` writes it.
pub fn json_text<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

pub fn workflow_of(r: WorkflowRow) -> Workflow {
    Workflow {
        graph: graph_of(&r.graph),
        id: r.id,
        project_id: r.project_id,
        name: r.name,
        enabled: r.enabled,
        created_at: r.created_at,
        updated_at: r.updated_at,
    }
}

pub fn workflow_row(w: &Workflow) -> WorkflowRow {
    WorkflowRow {
        id: w.id.clone(),
        project_id: w.project_id.clone(),
        name: w.name.clone(),
        enabled: w.enabled,
        graph: json_text(&w.graph),
        created_at: w.created_at.clone(),
        updated_at: w.updated_at.clone(),
    }
}

/// A run's row read; None for one whose source or state isn't the contract's (`RunRow`'s schema refuses it).
pub fn run_of(r: RunRow) -> Option<RunState> {
    let source: WorkflowRunSource = serde_json::from_value(json!(r.source)).ok()?;
    let state: WorkflowRunState = serde_json::from_value(json!(r.state)).ok()?;
    let nodes: IndexMap<String, WorkflowNodeRun> =
        huntaway_protocol::json_text::from_str(&r.nodes).unwrap_or_default();
    let rounds: IndexMap<String, i64> =
        huntaway_protocol::json_text::from_str(&r.rounds).unwrap_or_default();
    Some(RunState {
        graph: graph_of(&r.graph),
        id: r.id,
        workflow_id: r.workflow_id,
        task_id: r.task_id,
        source,
        state,
        head: r.head,
        task_run: r.task_run,
        nodes,
        rounds,
        detail: r.detail,
        created_at: r.created_at,
        updated_at: r.updated_at,
        finished_at: r.finished_at,
    })
}

fn text_of<T: serde::Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(Value::String(s)) => s,
        _ => String::new(),
    }
}

pub fn run_row(r: &RunState) -> RunRow {
    RunRow {
        id: r.id.clone(),
        workflow_id: r.workflow_id.clone(),
        task_id: r.task_id.clone(),
        source: text_of(&r.source),
        state: text_of(&r.state),
        head: r.head.clone(),
        task_run: r.task_run.clone(),
        graph: json_text(&r.graph),
        nodes: json_text(&js_sorted(&r.nodes)),
        rounds: json_text(&js_sorted(&r.rounds)),
        detail: r.detail.clone(),
        created_at: r.created_at.clone(),
        updated_at: r.updated_at.clone(),
        finished_at: r.finished_at.clone(),
    }
}

type Q<T> = huntaway_store::Result<T>;

pub fn list(c: &Connection, project: &str) -> Q<Vec<Workflow>> {
    Ok(rows::list(c, project)?
        .into_iter()
        .map(workflow_of)
        .collect())
}

pub fn get(c: &Connection, id: &str) -> Q<Option<Workflow>> {
    Ok(rows::get(c, id)?.map(workflow_of))
}

pub fn get_run(c: &Connection, id: &str) -> Q<Option<RunState>> {
    Ok(rows::get_run(c, id)?.and_then(run_of))
}

fn runs(found: Vec<RunRow>) -> Vec<RunState> {
    found.into_iter().filter_map(run_of).collect()
}

pub fn latest_run(c: &Connection, workflow: &str, task: &str) -> Q<Option<RunState>> {
    Ok(rows::latest_run(c, workflow, task)?.and_then(run_of))
}

pub fn earlier_runs(
    c: &Connection,
    workflow: &str,
    task: &str,
    except: &str,
    done: bool,
) -> Q<Vec<RunState>> {
    Ok(runs(rows::earlier_runs(c, workflow, task, except, done)?))
}

pub fn running(c: &Connection, task: Option<&str>) -> Q<Vec<RunState>> {
    Ok(runs(rows::running(c, task)?))
}

pub fn runs_of_task(c: &Connection, task: &str) -> Q<Vec<RunState>> {
    Ok(runs(rows::runs_of_task(c, task)?))
}

/// `workflows_changed`: the board reads the project's workflows again.
pub fn emit_workflows_changed(tx: &mut Tx<'_>, project: &str, workflow: &str) {
    tx.emit(
        "workflows_changed",
        [
            ("project_id".to_owned(), json!(project)),
            ("workflow_id".to_owned(), json!(workflow)),
        ],
    );
}

/// `workflow_runs_changed`: the board reads the task's workflow runs again.
pub fn emit_runs_changed(tx: &mut Tx<'_>, task: &str) {
    tx.emit(
        "workflow_runs_changed",
        [("task_id".to_owned(), json!(task))],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name cut inside an emoji, as the TypeScript host's `JSON.stringify` writes it: the graph is still the graph, not
    /// an empty one the next save would keep.
    #[test]
    fn a_graph_with_half_an_emoji_in_it_is_read() {
        let w = workflow_of(WorkflowRow {
            id: "w".into(),
            project_id: "p".into(),
            name: "n".into(),
            enabled: true,
            graph: r#"{"nodes":[],"edges":[{"from":"a","port":"cut \ud83d","to":"b"}]}"#.into(),
            created_at: String::new(),
            updated_at: String::new(),
        });
        assert_eq!(w.graph.edges.len(), 1);
        assert!(workflow_row(&w).graph.contains("cut \u{fffd}"));
    }
}

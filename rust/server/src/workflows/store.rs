//! Workflows and their runs as they are kept.

use rusqlite::{Connection, params};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::state::RunState;
use crate::contract::types::*;
use crate::error::{Res, not_found};
use crate::platform::json;
use crate::platform::row::{Cols, Rows};

/// How many of its runs on a task a workflow keeps.
const KEPT_RUNS: i64 = 20;
const WORKFLOW: &str = "id, project_id, name, enabled, graph, created_at, updated_at";
const RUN: &str = "id, workflow_id, task_id, source, state, head, task_run, graph, nodes, rounds, detail, created_at, updated_at, finished_at";

/// What isn't what it should be reads as nothing there.
fn or_empty<T: DeserializeOwned + Default>(text: &str) -> T {
    json::from_str(text).unwrap_or_default()
}
fn workflows(c: &Connection, rest: &str, with: &str) -> Res<Vec<Workflow>> {
    #[derive(Deserialize)]
    struct Row {
        id: String,
        project_id: String,
        name: String,
        enabled: bool,
        graph: String,
        created_at: String,
        updated_at: String,
    }
    let read = |r: Row| Workflow {
        id: r.id,
        project_id: r.project_id,
        name: r.name,
        enabled: r.enabled,
        graph: or_empty(&r.graph),
        created_at: r.created_at,
        updated_at: r.updated_at,
    };
    Ok(c.rows(&format!("SELECT {WORKFLOW} FROM workflows WHERE {rest}"), [with])?.into_iter().map(read).collect())
}
pub fn list(c: &Connection, project: &str) -> Res<Vec<Workflow>> {
    workflows(c, "project_id = ? ORDER BY created_at, id", project)
}
pub fn get(c: &Connection, id: &str) -> Res<Option<Workflow>> {
    Ok(workflows(c, "id = ?", id)?.pop())
}
pub fn need(c: &Connection, id: &str) -> Res<Workflow> {
    get(c, id)?.ok_or_else(|| not_found("workflow", id))
}
pub fn name(c: &Connection, id: &str) -> Res<String> {
    Ok(get(c, id)?.map(|w| w.name).unwrap_or_default())
}
pub fn insert(c: &Connection, w: &Workflow) -> Res<()> {
    let row = Cols::new()
        .set("id", &w.id)
        .set("project_id", &w.project_id)
        .set("name", &w.name)
        .set("enabled", w.enabled)
        .json("graph", &w.graph)
        .set("created_at", &w.created_at)
        .set("updated_at", &w.updated_at);
    c.insert("workflows", &row)
}
pub fn update(c: &Connection, w: &Workflow) -> Res<()> {
    let row = Cols::new().set("name", &w.name).set("enabled", w.enabled).json("graph", &w.graph).set("updated_at", &w.updated_at);
    c.update("workflows", &w.id, &row).map(drop)
}
pub fn delete(c: &Connection, id: &str) -> Res<()> {
    c.run("DELETE FROM workflows WHERE id = ?", [id]).map(drop)
}

#[derive(Deserialize)]
struct RunRow {
    id: String,
    workflow_id: String,
    task_id: String,
    source: WorkflowRunSource,
    state: WorkflowRunState,
    head: Option<String>,
    task_run: Option<String>,
    graph: String,
    nodes: String,
    rounds: String,
    detail: Option<String>,
    created_at: String,
    updated_at: String,
    finished_at: Option<String>,
}
fn runs(c: &Connection, rest: &str, with: impl rusqlite::Params) -> Res<Vec<RunState>> {
    let read = |r: RunRow| RunState {
        task_run: r.task_run,
        run: WorkflowRun {
            id: r.id,
            workflow_id: r.workflow_id,
            workflow_name: None,
            task_id: r.task_id,
            source: r.source,
            state: r.state,
            head: r.head,
            graph: or_empty(&r.graph),
            nodes: or_empty(&r.nodes),
            rounds: or_empty(&r.rounds),
            detail: r.detail,
            created_at: r.created_at,
            updated_at: r.updated_at,
            finished_at: r.finished_at,
        },
    };
    Ok(c.rows(&format!("SELECT {RUN} FROM workflow_runs WHERE {rest}"), with)?.into_iter().map(read).collect())
}
pub fn run(c: &Connection, id: &str) -> Res<Option<RunState>> {
    Ok(runs(c, "id = ?", [id])?.pop())
}
pub fn insert_run(c: &Connection, r: &RunState) -> Res<()> {
    let row = Cols::new()
        .set("id", &r.id)
        .set("workflow_id", &r.workflow_id)
        .set("task_id", &r.task_id)
        .set("head", &r.head)
        .json("graph", &r.graph)
        .set("created_at", &r.created_at);
    c.insert("workflow_runs", &changing(row, r))?;
    c.run(
        "DELETE FROM workflow_runs WHERE workflow_id = ?1 AND task_id = ?2 AND state != 'running' AND seq NOT IN
            (SELECT seq FROM workflow_runs WHERE workflow_id = ?1 AND task_id = ?2 ORDER BY seq DESC LIMIT ?3)",
        params![r.workflow_id, r.task_id, KEPT_RUNS],
    )
    .map(drop)
}
/// What changes of a run while it goes on.
fn changing(row: Cols, r: &RunState) -> Cols {
    row.set("source", r.source)
        .set("state", r.state)
        .set("task_run", &r.task_run)
        .json("nodes", &r.nodes)
        .json("rounds", &r.rounds)
        .set("detail", &r.detail)
        .set("updated_at", &r.updated_at)
        .set("finished_at", &r.finished_at)
}
pub fn save_run(c: &Connection, r: &RunState) -> Res<()> {
    c.update("workflow_runs", &r.id, &changing(Cols::new(), r)).map(drop)
}
pub fn latest(c: &Connection, workflow: &str, task: &str) -> Res<Option<RunState>> {
    Ok(runs(c, "workflow_id = ? AND task_id = ? ORDER BY seq DESC LIMIT 1", [workflow, task])?.pop())
}
/// Its runs on a task but for one, the latest first; only those that got to their end with `done`.
pub fn earlier(c: &Connection, workflow: &str, task: &str, except: &str, done: bool) -> Res<Vec<RunState>> {
    let done = if done { "AND state = 'done'" } else { "" };
    let rest = format!("workflow_id = ? AND task_id = ? AND id != ? {done} ORDER BY seq DESC LIMIT {KEPT_RUNS}");
    runs(c, &rest, [workflow, task, except])
}
pub fn running(c: &Connection, task: Option<&str>) -> Res<Vec<RunState>> {
    runs(c, "state = 'running' AND (?1 IS NULL OR task_id = ?1) ORDER BY seq", [task])
}
/// All of a task's, the latest first.
pub fn of_task(c: &Connection, task: &str) -> Res<Vec<RunState>> {
    runs(c, "task_id = ? ORDER BY seq DESC", [task])
}
pub fn tasks_of(c: &Connection, workflow: &str) -> Res<Vec<String>> {
    c.list("SELECT DISTINCT task_id FROM workflow_runs WHERE workflow_id = ?", [workflow])
}

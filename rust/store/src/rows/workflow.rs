//! The `workflows` and `workflow_runs` tables (apps/server/src/workflows/WorkflowStore.ts; docs/plan/04-database.md;
//! inventory 06, 3.1), and an agent step thread's MCP servers it doesn't get (`thread_tools.disabled_mcp_servers`). A
//! run's state is one row: its graph, nodes and rounds as JSON text, rewritten whole by [`save_run`]. The JSON is the
//! flow area's to read and write (huntaway-flow's `workflows::store`); statements only, so any of them may run in a
//! transaction.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::Result;

/// How many finished runs a workflow keeps on each task (`KEPT_RUNS`).
pub const KEPT_RUNS: i64 = 20;

/// A `workflows` row; `graph` is its JSON text.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowRow {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub enabled: bool,
    pub graph: String,
    pub created_at: String,
    pub updated_at: String,
}

impl WorkflowRow {
    fn from_row(r: &Row) -> rusqlite::Result<Self> {
        Ok(WorkflowRow {
            id: r.get(0)?,
            project_id: r.get(1)?,
            name: r.get(2)?,
            enabled: r.get::<_, i64>(3)? != 0,
            graph: r.get(4)?,
            created_at: r.get(5)?,
            updated_at: r.get(6)?,
        })
    }
}

/// A `workflow_runs` row; `graph`, `nodes` and `rounds` are JSON text.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRow {
    pub id: String,
    pub workflow_id: String,
    pub task_id: String,
    pub source: String,
    pub state: String,
    pub head: Option<String>,
    pub task_run: Option<String>,
    pub graph: String,
    pub nodes: String,
    pub rounds: String,
    pub detail: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub finished_at: Option<String>,
}

impl RunRow {
    fn from_row(r: &Row) -> rusqlite::Result<Self> {
        Ok(RunRow {
            id: r.get(0)?,
            workflow_id: r.get(1)?,
            task_id: r.get(2)?,
            source: r.get(3)?,
            state: r.get(4)?,
            head: r.get(5)?,
            task_run: r.get(6)?,
            graph: r.get(7)?,
            nodes: r.get(8)?,
            rounds: r.get(9)?,
            detail: r.get(10)?,
            created_at: r.get(11)?,
            updated_at: r.get(12)?,
            finished_at: r.get(13)?,
        })
    }
}

const WORKFLOW_COLUMNS: &str = "id, project_id, name, enabled, graph, created_at, updated_at";
const RUN_COLUMNS: &str = "id, workflow_id, task_id, source, state, head, task_run, graph, nodes, rounds, detail, created_at, updated_at, finished_at";

fn workflows(c: &Connection, sql: &str, args: impl rusqlite::Params) -> Result<Vec<WorkflowRow>> {
    let mut s = c.prepare(sql)?;
    let rows = s
        .query_map(args, WorkflowRow::from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn runs(c: &Connection, sql: &str, args: impl rusqlite::Params) -> Result<Vec<RunRow>> {
    let mut s = c.prepare(sql)?;
    let rows = s
        .query_map(args, RunRow::from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// A project's workflows, oldest first.
pub fn list(c: &Connection, project: &str) -> Result<Vec<WorkflowRow>> {
    workflows(
        c,
        &format!(
            "SELECT {WORKFLOW_COLUMNS} FROM workflows WHERE project_id = ?1 ORDER BY created_at, id"
        ),
        params![project],
    )
}

pub fn get(c: &Connection, id: &str) -> Result<Option<WorkflowRow>> {
    Ok(workflows(
        c,
        &format!("SELECT {WORKFLOW_COLUMNS} FROM workflows WHERE id = ?1"),
        params![id],
    )?
    .into_iter()
    .next())
}

pub fn insert(c: &Connection, w: &WorkflowRow) -> Result<()> {
    c.execute(
        "INSERT INTO workflows (id, project_id, name, enabled, graph, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            w.id,
            w.project_id,
            w.name,
            w.enabled as i64,
            w.graph,
            w.created_at,
            w.updated_at
        ],
    )?;
    Ok(())
}

/// Writes its name, graph, whether it's on, and when.
pub fn update(c: &Connection, w: &WorkflowRow) -> Result<()> {
    c.execute(
        "UPDATE workflows SET name = ?2, graph = ?3, enabled = ?4, updated_at = ?5 WHERE id = ?1",
        params![w.id, w.name, w.graph, w.enabled as i64, w.updated_at],
    )?;
    Ok(())
}

pub fn delete(c: &Connection, id: &str) -> Result<()> {
    c.execute("DELETE FROM workflows WHERE id = ?1", params![id])?;
    Ok(())
}

pub fn get_run(c: &Connection, id: &str) -> Result<Option<RunRow>> {
    Ok(runs(
        c,
        &format!("SELECT {RUN_COLUMNS} FROM workflow_runs WHERE id = ?1"),
        params![id],
    )?
    .into_iter()
    .next())
}

/// Adds a run; the workflow's finished runs on the task beyond the newest [`KEPT_RUNS`] go.
pub fn insert_run(c: &Connection, r: &RunRow) -> Result<()> {
    c.execute(
        "INSERT INTO workflow_runs (id, workflow_id, task_id, source, state, head, task_run, graph, nodes, rounds,
           detail, created_at, updated_at, finished_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            r.id,
            r.workflow_id,
            r.task_id,
            r.source,
            r.state,
            r.head,
            r.task_run,
            r.graph,
            r.nodes,
            r.rounds,
            r.detail,
            r.created_at,
            r.updated_at,
            r.finished_at
        ],
    )?;
    // Each workflow keeps its latest runs on each task.
    c.execute(
        "DELETE FROM workflow_runs WHERE workflow_id = ?1 AND task_id = ?2 AND state != 'running'
           AND seq NOT IN (SELECT seq FROM workflow_runs WHERE workflow_id = ?1 AND task_id = ?2
             ORDER BY seq DESC LIMIT ?3)",
        params![r.workflow_id, r.task_id, KEPT_RUNS],
    )?;
    Ok(())
}

/// Writes a run's state, nodes, rounds, source and `task_run`.
pub fn save_run(c: &Connection, r: &RunRow) -> Result<()> {
    c.execute(
        "UPDATE workflow_runs SET state = ?2, nodes = ?3, rounds = ?4, detail = ?5, updated_at = ?6, finished_at = ?7,
           source = ?8, task_run = ?9 WHERE id = ?1",
        params![
            r.id,
            r.state,
            r.nodes,
            r.rounds,
            r.detail,
            r.updated_at,
            r.finished_at,
            r.source,
            r.task_run
        ],
    )?;
    Ok(())
}

/// The workflow's latest run on the task.
pub fn latest_run(c: &Connection, workflow: &str, task: &str) -> Result<Option<RunRow>> {
    Ok(runs(
        c,
        &format!(
            "SELECT {RUN_COLUMNS} FROM workflow_runs WHERE workflow_id = ?1 AND task_id = ?2 ORDER BY seq DESC LIMIT 1"
        ),
        params![workflow, task],
    )?
    .into_iter()
    .next())
}

/// The workflow's latest runs on the task but `except`, newest first (at most [`KEPT_RUNS`]). With `done`, only
/// finished ones.
pub fn earlier_runs(
    c: &Connection,
    workflow: &str,
    task: &str,
    except: &str,
    done: bool,
) -> Result<Vec<RunRow>> {
    let only = if done { "AND state = 'done'" } else { "" };
    runs(
        c,
        &format!(
            "SELECT {RUN_COLUMNS} FROM workflow_runs WHERE workflow_id = ?1 AND task_id = ?2 AND id != ?3
               {only} ORDER BY seq DESC LIMIT ?4"
        ),
        params![workflow, task, except, KEPT_RUNS],
    )
}

/// Runs in progress, on one task or every one, oldest first.
pub fn running(c: &Connection, task: Option<&str>) -> Result<Vec<RunRow>> {
    match task {
        None => runs(
            c,
            &format!(
                "SELECT {RUN_COLUMNS} FROM workflow_runs WHERE state = 'running' ORDER BY seq"
            ),
            [],
        ),
        Some(t) => runs(
            c,
            &format!(
                "SELECT {RUN_COLUMNS} FROM workflow_runs WHERE state = 'running' AND task_id = ?1 ORDER BY seq"
            ),
            params![t],
        ),
    }
}

/// Every run on a task, newest first.
pub fn runs_of_task(c: &Connection, task: &str) -> Result<Vec<RunRow>> {
    runs(
        c,
        &format!("SELECT {RUN_COLUMNS} FROM workflow_runs WHERE task_id = ?1 ORDER BY seq DESC"),
        params![task],
    )
}

/// The tasks a workflow has runs on.
pub fn tasks_of(c: &Connection, workflow: &str) -> Result<Vec<String>> {
    let mut s = c.prepare("SELECT DISTINCT task_id FROM workflow_runs WHERE workflow_id = ?1")?;
    let rows = s
        .query_map(params![workflow], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(rows)
}

/// The project's MCP servers an agent step's thread doesn't get (`names` as JSON text).
pub fn set_disabled_mcp_servers(c: &Connection, thread: &str, names: &str) -> Result<()> {
    c.execute(
        "INSERT INTO thread_tools (task_id, disabled_mcp_servers) VALUES (?1, ?2)
         ON CONFLICT(task_id) DO UPDATE SET disabled_mcp_servers = excluded.disabled_mcp_servers",
        params![thread, names],
    )?;
    Ok(())
}

/// Whether a workflow `id` is there (a read for the tools' resolving).
pub fn exists(c: &Connection, id: &str) -> Result<bool> {
    Ok(
        c.query_row("SELECT 1 FROM workflows WHERE id = ?1", params![id], |_| {
            Ok(())
        })
        .optional()?
        .is_some(),
    )
}

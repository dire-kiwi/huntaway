//! `desktop_ops`: the desktop's journal (apps/server/src/desktop/DesktopOpRepo.ts): what each task's agent did on the
//! host's desktop through the `desktop` server (its actions, launches and clipboard use, not its reads). Each row
//! records the process that started it (`boot`): one still `running` with another's was cut short by a restart, and
//! the desktop area reads it as `interrupted`. Statements only.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::Result;

/// A `desktop_ops` row as the journal reads it (all but `args`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopOpRow {
    pub id: String,
    pub task_id: String,
    pub run_id: Option<String>,
    pub op_id: Option<String>,
    /// `act`, `launch` or `clipboard`.
    pub tool: String,
    pub summary: String,
    /// `running`, `ok` or `failed`.
    pub status: String,
    pub result: Option<String>,
    pub boot: String,
    pub created_at: String,
    pub finished_at: Option<String>,
}

/// An op as it starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewOp {
    pub id: String,
    pub task_id: String,
    pub run_id: Option<String>,
    pub op_id: Option<String>,
    pub tool: String,
    pub summary: String,
    /// The agent's arguments as given, as JSON text.
    pub args: String,
    pub boot: String,
    pub now: String,
}

const SELECT: &str = "SELECT id, task_id, run_id, op_id, tool, summary, status, result, boot, created_at, finished_at FROM desktop_ops";

impl DesktopOpRow {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(DesktopOpRow {
            id: row.get("id")?,
            task_id: row.get("task_id")?,
            run_id: row.get("run_id")?,
            op_id: row.get("op_id")?,
            tool: row.get("tool")?,
            summary: row.get("summary")?,
            status: row.get("status")?,
            result: row.get("result")?,
            boot: row.get("boot")?,
            created_at: row.get("created_at")?,
            finished_at: row.get("finished_at")?,
        })
    }
}

/// Task `task`'s op that the agent named `op_id`.
pub fn find(conn: &Connection, task: &str, op_id: &str) -> Result<Option<DesktopOpRow>> {
    Ok(conn
        .query_row(
            &format!("{SELECT} WHERE task_id = ?1 AND op_id = ?2"),
            params![task, op_id],
            DesktopOpRow::from_row,
        )
        .optional()?)
}

/// Records an op as it starts: `(true, the op)`, or for an `op_id` the task already has, `(false, that op)`. To be
/// run in one transaction, so two calls with one `op_id` can't both start it.
pub fn start(conn: &Connection, op: &NewOp) -> Result<(bool, DesktopOpRow)> {
    if let Some(op_id) = &op.op_id
        && let Some(there) = find(conn, &op.task_id, op_id)?
    {
        return Ok((false, there));
    }
    conn.execute(
        "INSERT INTO desktop_ops (id, task_id, run_id, op_id, tool, summary, args, status, boot, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'running', ?8, ?9)",
        params![
            op.id, op.task_id, op.run_id, op.op_id, op.tool, op.summary, op.args, op.boot, op.now
        ],
    )?;
    let made = conn.query_row(
        &format!("{SELECT} WHERE id = ?1"),
        params![op.id],
        DesktopOpRow::from_row,
    )?;
    Ok((true, made))
}

/// An op's end: `ok` or `failed`, with its result's text.
pub fn finish(conn: &Connection, id: &str, status: &str, result: &str, now: &str) -> Result<()> {
    conn.execute(
        "UPDATE desktop_ops SET status = ?1, result = ?2, finished_at = ?3 WHERE id = ?4",
        params![status, result, now, id],
    )?;
    Ok(())
}

/// A task's latest ops, newest first.
pub fn of_task(conn: &Connection, task: &str, limit: i64) -> Result<Vec<DesktopOpRow>> {
    let mut stmt = conn.prepare(&format!(
        "{SELECT} WHERE task_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2"
    ))?;
    let rows = stmt
        .query_map(params![task, limit], DesktopOpRow::from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

//! `permission_requests`: what an agent's run, or the board itself, asks the user to allow (`PermissionRepo`). The
//! board's own requests (kind other than `tool`: a merge, an automation, a workflow) are its approvals.

use rusqlite::Connection;

use crate::Result;

/// The columns of a request the board's approvals show.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalRow {
    pub id: String,
    pub task_id: String,
    pub tool_name: String,
    /// JSON as stored.
    pub input: String,
    pub status: String,
    pub kind: String,
    pub note: Option<String>,
    pub created_at: String,
}

/// The board's own requests (not tool prompts) still pending, oldest first (`Permissions.approvals`).
pub fn pending_approvals(conn: &Connection) -> Result<Vec<ApprovalRow>> {
    let mut statement = conn.prepare_cached(
        "SELECT id, task_id, tool_name, input, status, kind, note, created_at FROM permission_requests
          WHERE kind != 'tool' AND status = 'pending' ORDER BY created_at, rowid",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok(ApprovalRow {
                id: row.get("id")?,
                task_id: row.get("task_id")?,
                tool_name: row.get("tool_name")?,
                input: row.get("input")?,
                status: row.get("status")?,
                kind: row.get("kind")?,
                note: row.get("note")?,
                created_at: row.get("created_at")?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

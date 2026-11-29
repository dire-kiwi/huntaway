//! `documents`: the versions of a task's documents (a plan, an artifact, a diagram), one per turn that changed it
//! (`TaskDocumentRepo`).

use rusqlite::{Connection, params};

use crate::Result;

/// A version of a task's document.
#[derive(Debug, Clone, PartialEq)]
pub struct DocumentRow {
    pub task_id: String,
    pub label: String,
    pub version: i64,
    pub content: String,
    /// Still taking the turn's changes.
    pub open: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Adds a version (its `id` is the table's next).
pub fn insert(conn: &Connection, d: &DocumentRow) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO documents (task_id, label, version, content, open, created_at, updated_at)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        d.task_id,
        d.label,
        d.version,
        d.content,
        d.open,
        d.created_at,
        d.updated_at
    ])?;
    Ok(())
}

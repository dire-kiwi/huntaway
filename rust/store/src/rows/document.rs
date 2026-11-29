//! `documents`: the versions of a task's documents (a plan, an artifact, a diagram), one per turn that changed it
//! (`TaskDocumentRepo`).

use rusqlite::{Connection, OptionalExtension, params};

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

/// The latest version of a document, as a keep decides on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Latest {
    pub version: i64,
    pub content: String,
    pub open: bool,
    pub created_at: String,
}

/// A version as listed: its length in characters (SQLite's `length`, which counts code points).
#[derive(Debug, Clone, PartialEq)]
pub struct VersionRow {
    pub version: i64,
    pub open: bool,
    pub created_at: String,
    pub updated_at: String,
    pub size: i64,
}

pub fn latest(conn: &Connection, task: &str, label: &str) -> Result<Option<Latest>> {
    Ok(conn
        .prepare_cached(
            "SELECT version, content, open, created_at FROM documents WHERE task_id = ?1 AND label = ?2
              ORDER BY version DESC LIMIT 1",
        )?
        .query_row(params![task, label], |r| {
            Ok(Latest {
                version: r.get(0)?,
                content: r.get(1)?,
                open: r.get::<_, i64>(2)? == 1,
                created_at: r.get(3)?,
            })
        })
        .optional()?)
}

/// The version's content, as the file has it now.
pub fn update(
    conn: &Connection,
    task: &str,
    label: &str,
    version: i64,
    content: &str,
    open: bool,
    at: &str,
) -> Result<()> {
    conn.prepare_cached(
        "UPDATE documents SET content = ?4, open = ?5, updated_at = ?6
          WHERE task_id = ?1 AND label = ?2 AND version = ?3",
    )?
    .execute(params![task, label, version, content, open as i64, at])?;
    Ok(())
}

/// Closes the task's open versions (`label`'s only, if given).
pub fn close(conn: &Connection, task: &str, label: Option<&str>) -> Result<()> {
    match label {
        None => conn
            .prepare_cached("UPDATE documents SET open = 0 WHERE task_id = ?1 AND open = 1")?
            .execute(params![task])?,
        Some(l) => conn
            .prepare_cached(
                "UPDATE documents SET open = 0 WHERE task_id = ?1 AND label = ?2 AND open = 1",
            )?
            .execute(params![task, l])?,
    };
    Ok(())
}

/// The versions of a document, oldest first.
pub fn versions(conn: &Connection, task: &str, label: &str) -> Result<Vec<VersionRow>> {
    let mut st = conn.prepare_cached(
        "SELECT version, open, created_at, updated_at, length(content) AS size FROM documents
          WHERE task_id = ?1 AND label = ?2 ORDER BY version",
    )?;
    let rows = st.query_map(params![task, label], |r| {
        Ok(VersionRow {
            version: r.get(0)?,
            open: r.get::<_, i64>(1)? == 1,
            created_at: r.get(2)?,
            updated_at: r.get(3)?,
            size: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn content(conn: &Connection, task: &str, label: &str, version: i64) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached(
            "SELECT content FROM documents WHERE task_id = ?1 AND label = ?2 AND version = ?3",
        )?
        .query_row(params![task, label, version], |r| r.get(0))
        .optional()?)
}

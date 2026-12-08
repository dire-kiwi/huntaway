//! `project_images` (apps/server/src/images/ImageRepo.ts; HE-148, docs/plan/07-agents.md, Generated images): the images
//! agents generated, each project's gallery. `id` is the image's attachment, whose file it is. A row goes with its
//! project, and stays when the task that generated it is deleted (`task_id` is then null).
//!
//! Single statements over a connection. The aspect ratio is its stored text (this crate doesn't know the contract's).

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::Result;
use crate::columns::bit;

/// A `project_images` row: every column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRow {
    pub id: String,
    pub project_id: String,
    pub task_id: Option<String>,
    /// It's shown with that task, besides in the gallery.
    pub attached: bool,
    pub title: String,
    pub prompt: String,
    pub aspect_ratio: Option<String>,
    /// Its file's name.
    pub name: String,
    pub size: i64,
    pub created_at: String,
}

const SELECT: &str = "SELECT id, project_id, task_id, attached, title, prompt, aspect_ratio, name, size, created_at FROM project_images";

impl ImageRow {
    fn from_row(r: &Row) -> rusqlite::Result<ImageRow> {
        Ok(ImageRow {
            id: r.get("id")?,
            project_id: r.get("project_id")?,
            task_id: r.get("task_id")?,
            attached: bit(r, "attached")?,
            title: r.get("title")?,
            prompt: r.get("prompt")?,
            aspect_ratio: r.get("aspect_ratio")?,
            name: r.get("name")?,
            size: r.get("size")?,
            created_at: r.get("created_at")?,
        })
    }
}

fn images_where(c: &Connection, filter: &str, id: &str) -> Result<Vec<ImageRow>> {
    let mut s = c.prepare_cached(&format!("{SELECT} {filter}"))?;
    let rows = s.query_map([id], ImageRow::from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// A project's, the newest first.
pub fn list(c: &Connection, project: &str) -> Result<Vec<ImageRow>> {
    images_where(
        c,
        "WHERE project_id = ?1 ORDER BY created_at DESC, rowid DESC",
        project,
    )
}

/// Those attached to a task, the newest first.
pub fn of_task(c: &Connection, task: &str) -> Result<Vec<ImageRow>> {
    images_where(
        c,
        "WHERE task_id = ?1 AND attached = 1 ORDER BY created_at DESC, rowid DESC",
        task,
    )
}

pub fn get(c: &Connection, id: &str) -> Result<Option<ImageRow>> {
    Ok(
        c.query_row(&format!("{SELECT} WHERE id = ?1"), [id], ImageRow::from_row)
            .optional()?,
    )
}

pub fn insert(c: &Connection, r: &ImageRow) -> Result<()> {
    c.execute(
        "INSERT INTO project_images (id, project_id, task_id, attached, title, prompt, aspect_ratio, name, size, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            r.id,
            r.project_id,
            r.task_id,
            r.attached,
            r.title,
            r.prompt,
            r.aspect_ratio,
            r.name,
            r.size,
            r.created_at
        ],
    )?;
    Ok(())
}

pub fn attach(c: &Connection, id: &str, attached: bool) -> Result<()> {
    c.execute(
        "UPDATE project_images SET attached = ?2 WHERE id = ?1",
        params![id, attached],
    )?;
    Ok(())
}

pub fn delete(c: &Connection, id: &str) -> Result<()> {
    c.execute("DELETE FROM project_images WHERE id = ?1", [id])?;
    Ok(())
}

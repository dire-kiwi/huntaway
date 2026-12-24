//! The projects' rows.

use rusqlite::{Connection, params};

use crate::contract::types::Project;
use crate::error::{Res, not_found};
use crate::platform::row::Rows;

pub fn get(c: &Connection, id: &str) -> Res<Option<Project>> {
    c.row("SELECT * FROM projects WHERE id = ?", [id])
}
pub fn need(c: &Connection, id: &str) -> Res<Project> {
    get(c, id)?.ok_or_else(|| not_found("project", id))
}
/// A profile's, those that are archived too.
pub fn of_profile(c: &Connection, profile: &str) -> Res<Vec<Project>> {
    c.rows("SELECT * FROM projects WHERE profile_id = ? ORDER BY name COLLATE NOCASE, rowid", [profile])
}
pub fn all(c: &Connection) -> Res<Vec<Project>> {
    c.rows("SELECT * FROM projects ORDER BY created_at, rowid", [])
}

pub fn running(c: &Connection, id: &str) -> Res<i64> {
    c.count("SELECT COUNT(*) FROM tasks WHERE (project_id = ?1 OR assistant_project_id = ?1) AND running = 1", [id])
}

pub fn delete(c: &Connection, id: &str) -> Res<()> {
    c.run("DELETE FROM tasks WHERE project_id = ? AND kind = 'review'", [id])?;
    c.run("DELETE FROM tasks WHERE project_id = ?", [id])?;
    c.run("DELETE FROM tasks WHERE assistant_project_id = ?", [id])?;
    c.run("DELETE FROM projects WHERE id = ?", [id])?;
    Ok(())
}

/// What its repository was when it was last looked at (`fingerprint`).
pub fn repo_root(c: &Connection, id: &str) -> Res<Option<String>> {
    c.one("SELECT repo_root FROM projects WHERE id = ?", [id])
}
pub fn record_root(c: &Connection, id: &str, repo_path: &str, root: &str) -> Res<()> {
    c.run("UPDATE projects SET repo_root = ? WHERE id = ? AND repo_path = ?", params![root, id, repo_path])?;
    Ok(())
}

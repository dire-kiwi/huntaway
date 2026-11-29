//! What relocating a project reads and writes besides the projects' own rows (apps/server/src/git/RelocationRepo.ts and
//! ProjectRepo.ts' `folders`, `unrecorded` and `recordRoot`; 6.11).

use rusqlite::{Connection, OptionalExtension, params};

use super::task::{self, TaskRow};
use crate::Result;

/// A project's folder, as `folders` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub repo_path: String,
}

/// Every project's folder, in any profile.
pub fn folders(c: &Connection) -> Result<Vec<Folder>> {
    let mut st = c.prepare("SELECT id, name, repo_path FROM projects")?;
    let rows = st
        .query_map([], |r| {
            Ok(Folder {
                id: r.get(0)?,
                name: r.get(1)?,
                repo_path: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The projects whose `repo_root` isn't a history yet (null, "" or `git`): (id, repo_path, repo_root).
pub fn unrecorded(c: &Connection) -> Result<Vec<(String, String, Option<String>)>> {
    let mut st = c.prepare(
        "SELECT id, repo_path, repo_root FROM projects WHERE repo_root IS NULL OR repo_root IN ('', 'git')",
    )?;
    let rows = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Records `root` as what the project's folder is, unless the project has moved to another folder meanwhile.
pub fn record_root(c: &Connection, id: &str, repo_path: &str, root: &str) -> Result<()> {
    c.execute(
        "UPDATE projects SET repo_root = ?1 WHERE id = ?2 AND repo_path = ?3",
        params![root, id, repo_path],
    )?;
    Ok(())
}

/// The project's `repo_root`.
pub fn repo_root(c: &Connection, id: &str) -> Result<Option<String>> {
    Ok(
        c.query_row("SELECT repo_root FROM projects WHERE id = ?1", [id], |r| {
            r.get::<_, Option<String>>(0)
        })
        .optional()?
        .flatten(),
    )
}

fn tasks_of(c: &Connection, sql: &str, arg: &str) -> Result<Vec<TaskRow>> {
    let ids: Vec<String> = c
        .prepare(sql)?
        .query_map([arg], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(t) = task::get(c, &id)? {
            out.push(t);
        }
    }
    Ok(out)
}

/// The project's tasks and their review threads.
pub fn threads(c: &Connection, project: &str) -> Result<Vec<TaskRow>> {
    tasks_of(
        c,
        "SELECT id FROM tasks WHERE project_id = ?1 AND kind IN ('task', 'review') ORDER BY rowid",
        project,
    )
}

/// The tasks that work in the folder `dir` (`work_dir`): the scratch chats that were the project's.
pub fn in_work_dir(c: &Connection, dir: &str) -> Result<Vec<TaskRow>> {
    tasks_of(
        c,
        "SELECT id FROM tasks WHERE work_dir = ?1 ORDER BY rowid",
        dir,
    )
}

/// The config folder the thread's conversation `session` started in, as its first run recorded it ("" for the
/// default).
pub fn session_config_dir(c: &Connection, task: &str, session: &str) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT config_dir FROM runs WHERE task_id = ?1 AND session_id = ?2 ORDER BY seq LIMIT 1",
        params![task, session],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()?
    .flatten())
}

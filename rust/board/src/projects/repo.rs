//! What the projects area reads and writes beyond `huntaway_store::rows::project` (apps/server/src/projects/
//! ProjectRepo.ts, and ProfileRepo.ts's `usedPaths`).

use rusqlite::Connection;

use crate::Fail;

fn count(c: &Connection, sql: &str, id: &str) -> Result<i64, Fail> {
    Ok(c.prepare_cached(sql)?.query_row([id], |r| r.get(0))?)
}

/// How many of its tasks have an agent running.
pub fn running(c: &Connection, id: &str) -> Result<i64, Fail> {
    count(
        c,
        "SELECT COUNT(*) AS n FROM tasks WHERE project_id = ?1 AND running = 1",
        id,
    )
}

/// Deletes the project and its tasks: review threads first, then the rest, then the row.
pub fn delete(c: &Connection, id: &str) -> Result<(), Fail> {
    c.execute(
        "DELETE FROM tasks WHERE project_id = ?1 AND kind = 'review'",
        [id],
    )?;
    c.execute("DELETE FROM tasks WHERE project_id = ?1", [id])?;
    c.execute("DELETE FROM projects WHERE id = ?1", [id])?;
    Ok(())
}

fn strings(c: &Connection, sql: &str) -> Result<Vec<String>, Fail> {
    let mut s = c.prepare_cached(sql)?;
    let rows = s
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Every folder the board's rows name: projects' repositories, scratch and worktree folders, tasks' worktrees and
/// working folders (`ProfileRepo.usedPaths`). **Moves to `huntaway-board::profiles`** with that area.
pub fn used_paths(c: &Connection) -> Result<Vec<String>, Fail> {
    strings(
        c,
        "SELECT repo_path AS p FROM projects UNION SELECT scratch_path FROM projects UNION SELECT worktrees_root FROM projects
         UNION SELECT worktree_path FROM tasks WHERE worktree_path IS NOT NULL UNION SELECT work_dir FROM tasks WHERE work_dir IS NOT NULL",
    )
}

/// Every project's id.
pub fn ids(c: &Connection) -> Result<Vec<String>, Fail> {
    strings(c, "SELECT id FROM projects")
}

/// The projects not archived that want worktrees and whose folder wasn't ready for them when last looked at.
pub fn unready(c: &Connection) -> Result<Vec<String>, Fail> {
    strings(
        c,
        "SELECT id FROM projects WHERE use_worktrees = 1 AND (is_git = 0 OR has_commits = 0) AND archived_at IS NULL",
    )
}

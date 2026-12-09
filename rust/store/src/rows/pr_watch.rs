//! The pull requests' rows (apps/server/src/github/PrWatchRepo.ts): what each task's agent has been told about each of
//! its pull requests (`pr_watches`, its `state` the github area's JSON), the state of a task's pull request the merged
//! watcher last acted on (`pr_states`), and the tasks the two watchers read. Statements only.

use rusqlite::{Connection, OptionalExtension, params};

use crate::Result;

/// The `state` of what task `task`'s agent has been told about pull request `pr` (its key), if anything.
pub fn get(c: &Connection, task: &str, pr: &str) -> Result<Option<String>> {
    Ok(
        c.prepare_cached("SELECT state FROM pr_watches WHERE task_id = ?1 AND pr = ?2")?
            .query_row(params![task, pr], |r| r.get::<_, String>(0))
            .optional()?,
    )
}

pub fn put(c: &Connection, task: &str, pr: &str, state: &str, now: &str) -> Result<()> {
    c.prepare_cached(
        "INSERT INTO pr_watches (task_id, pr, state, updated_at) VALUES (?1, ?2, ?3, ?4)
              ON CONFLICT(task_id, pr) DO UPDATE SET state = excluded.state, updated_at = excluded.updated_at",
    )?
    .execute(params![task, pr, state, now])?;
    Ok(())
}

/// The state of task `task`'s pull request at `url` the merged watcher last acted on.
pub fn pr_state(c: &Connection, task: &str, url: &str) -> Result<Option<String>> {
    Ok(
        c.prepare_cached("SELECT state FROM pr_states WHERE task_id = ?1 AND pr_url = ?2")?
            .query_row(params![task, url], |r| r.get::<_, String>(0))
            .optional()?,
    )
}

pub fn set_pr_state(c: &Connection, task: &str, url: &str, state: &str, now: &str) -> Result<()> {
    c.prepare_cached(
        "INSERT INTO pr_states (task_id, pr_url, state, updated_at) VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(task_id, pr_url) DO UPDATE SET state = excluded.state, updated_at = excluded.updated_at",
    )?
    .execute(params![task, url, state, now])?;
    Ok(())
}

/// The tasks in In review with a pull request, in projects that watch theirs (not archived), with the project's
/// `watch_pull_requests`.
pub fn in_review(c: &Connection) -> Result<Vec<(String, String)>> {
    let mut s = c.prepare_cached(
        "SELECT t.id AS id, p.watch_pull_requests AS mode FROM tasks t JOIN projects p ON p.id = t.project_id
          WHERE t.kind = 'task' AND t.status = 'in_review' AND COALESCE(t.pr_url, '') != ''
            AND p.watch_pull_requests != 'off' AND p.archived_at IS NULL
          ORDER BY t.project_id, t.number",
    )?;
    let rows = s
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The tasks in In review or Needs attention with a pull request, not merging or running, in projects done when their
/// pull request is merged: the merged watcher's.
pub fn with_open_prs(c: &Connection) -> Result<Vec<String>> {
    let mut s = c.prepare_cached(
        "SELECT t.id AS id FROM tasks t JOIN projects p ON p.id = t.project_id
            WHERE t.kind = 'task' AND t.status IN ('in_review', 'needs_attention') AND t.pr_url IS NOT NULL AND t.merging = 0 AND t.running = 0
              AND t.task_type IS NULL AND p.done_when_merged = 1
            ORDER BY t.project_id, t.number",
    )?;
    let rows = s
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

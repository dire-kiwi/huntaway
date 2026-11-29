//! What the fan-out compare view reads that isn't on the tasks (apps/server/src/review/FanoutRepo.ts: the old
//! `db/tasks/read.ts` `fanout_tasks` and `run_time`).

use rusqlite::{Connection, params};

use crate::Result;

/// The tasks made from one prompt (`fanout_id`) in a profile, in the order they were made.
pub fn siblings(c: &Connection, profile: &str, fanout: &str) -> Result<Vec<String>> {
    let mut st = c.prepare(
        "SELECT id FROM tasks WHERE profile_id = ?1 AND fanout_id = ?2 AND kind = 'task' ORDER BY created_at, number",
    )?;
    let ids = st
        .query_map(params![profile, fanout], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(ids)
}

/// How long a task's agent has run over all of its runs, in seconds (one still going counts up to `now`), and how many
/// runs.
pub fn run_time(c: &Connection, task: &str, now: &str) -> Result<(f64, i64)> {
    Ok(c.query_row(
        "SELECT COALESCE(SUM(MAX(0, julianday(COALESCE(ended_at, ?2)) - julianday(created_at))), 0) * 86400 AS secs,
           COUNT(*) AS runs
         FROM runs WHERE task_id = ?1",
        params![task, now],
        |r| Ok((r.get::<_, f64>(0)?, r.get::<_, i64>(1)?)),
    )?)
}

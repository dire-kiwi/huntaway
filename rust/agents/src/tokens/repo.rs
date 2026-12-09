//! The token counting's rows (agents/TokenRepo.ts; huntaway's agent/tokens.ts): `token_usage`, and the `usage_*`
//! columns of `runs` that hold the running totals the next run is counted against (`RunRepo` leaves them to this).
//! Statements only, word for word the TypeScript's, on a caller's connection or transaction.

use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OptionalExtension, params};

use super::count::{Before, Counted};
use super::counts::{by_model_json, by_model_of, split_columns};

/// A JavaScript number as the TypeScript binds it: a whole one as an integer (the tables are `STRICT`).
pub fn sql_number(n: f64) -> SqlValue {
    if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
        SqlValue::Integer(n as i64)
    } else {
        SqlValue::Real(n)
    }
}

fn opt_number(n: Option<f64>) -> SqlValue {
    n.map_or(SqlValue::Null, sql_number)
}

/// A run that has ended and has not been counted.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingRun {
    pub id: String,
    pub task_id: String,
    pub seq: i64,
    pub cost_usd: f64,
    pub created_at: String,
}

/// What an earlier counted run saved: the session it was counted in, its snapshot and tail as JSON text.
#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    pub usage_session: Option<String>,
    pub usage_snapshot: String,
    pub usage_tail: Option<String>,
}

/// What the latest of `saved` (latest first) has for session (or Codex thread) `key`: the run counted in that session,
/// or one counted with no session whose snapshot names it (a Codex run's threads).
pub fn saved_for<'a>(saved: &'a [Saved], key: &str) -> Option<&'a Saved> {
    let quoted = format!("\"{key}\"");
    saved.iter().find(|s| {
        s.usage_session.as_deref() == Some(key)
            || (s.usage_session.is_none() && s.usage_snapshot.contains(&quoted))
    })
}

/// What an earlier run saved, as the counting reads it; None if its snapshot can't be read.
pub fn before_of(saved: &Saved) -> Option<Before> {
    let totals = by_model_of(&saved.usage_snapshot)?;
    let tail = saved
        .usage_tail
        .as_deref()
        .and_then(by_model_of)
        .unwrap_or_default();
    Some(Before { totals, tail })
}

/// The runs that have exited and have not been counted (only `task`'s, if given), oldest first for each task.
pub fn pending(c: &Connection, task: Option<&str>) -> rusqlite::Result<Vec<PendingRun>> {
    let mut st = c.prepare_cached(
        "SELECT id, task_id, seq, cost_usd, created_at FROM runs WHERE status = 'exited' AND usage_at IS NULL
                AND (?1 IS NULL OR task_id = ?1) ORDER BY task_id, seq",
    )?;
    st.query_map(params![task], |r| {
        Ok(PendingRun {
            id: r.get(0)?,
            task_id: r.get(1)?,
            seq: r.get(2)?,
            cost_usd: r.get(3)?,
            created_at: r.get(4)?,
        })
    })?
    .collect()
}

/// What the task's counted runs before `seq` saved, latest first.
pub fn saved_before(c: &Connection, task: &str, seq: i64) -> rusqlite::Result<Vec<Saved>> {
    let mut st = c.prepare_cached(
        "SELECT usage_session, usage_snapshot, usage_tail FROM runs WHERE task_id = ?1 AND seq < ?2 AND usage_snapshot IS NOT NULL
                ORDER BY seq DESC",
    )?;
    st.query_map(params![task, seq], |r| {
        Ok(Saved {
            usage_session: r.get(0)?,
            usage_snapshot: r.get(1)?,
            usage_tail: r.get(2)?,
        })
    })?
    .collect()
}

/// Marks a run counted with nothing saved: one that could not be counted, so it isn't tried again and again.
pub fn mark_counted(c: &Connection, run: &str, at: &str) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE runs SET usage_at = ?1 WHERE id = ?2",
        params![at, run],
    )?;
    Ok(())
}

/// Keeps what a run used and its totals, unless a count that started before this one has counted it already: whether
/// it did. In a transaction.
pub fn save(c: &Connection, run: &str, counted: &Counted, at: &str) -> rusqlite::Result<bool> {
    let open: i64 = c.query_row(
        "SELECT COUNT(*) AS n FROM runs WHERE id = ?1 AND usage_at IS NULL",
        params![run],
        |r| r.get(0),
    )?;
    if open == 0 {
        return Ok(false);
    }
    for (model, n) in &counted.models {
        let (one_hour, five_minutes) = split_columns(&counted.runtime, n);
        c.execute(
            "INSERT OR REPLACE INTO token_usage (run_id, model, runtime, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
              reasoning_tokens, cost_usd, estimated, cache_write_1h_tokens, cache_write_5m_tokens)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                run,
                model,
                counted.runtime,
                sql_number(n.input),
                sql_number(n.output),
                sql_number(n.cache_read),
                sql_number(n.cache_write),
                sql_number(n.reasoning),
                if counted.runtime == "claude" {
                    SqlValue::Real(n.cost)
                } else {
                    SqlValue::Null
                },
                i64::from(counted.estimated),
                opt_number(one_hour),
                opt_number(five_minutes),
            ],
        )?;
    }
    let snapshot =
        (!counted.snapshot.is_empty()).then(|| by_model_json(&counted.snapshot).to_string());
    let tail = (!counted.tail.is_empty()).then(|| by_model_json(&counted.tail).to_string());
    c.execute(
        "UPDATE runs SET usage_at = ?1, usage_session = ?2, usage_snapshot = ?3, usage_tail = ?4 WHERE id = ?5",
        params![at, counted.session, snapshot, tail, run],
    )?;
    Ok(true)
}

/// The model a run's turns were recorded on (`context_stats`), if any.
pub fn run_model(c: &Connection, run: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT model FROM context_stats WHERE run_id = ?1 AND model IS NOT NULL ORDER BY id DESC LIMIT 1",
        params![run],
        |r| r.get(0),
    )
    .optional()
}

/// The agent of a config (`claude`, `codex`), if it is there.
pub fn config_agent(c: &Connection, config: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT agent FROM agent_configs WHERE id = ?1",
        params![config],
        |r| r.get(0),
    )
    .optional()
}

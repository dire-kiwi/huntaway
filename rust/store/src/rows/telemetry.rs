//! Telemetry's rows (apps/server/src/platform/TelemetryRepo.ts): the outbox `telemetry_outbox`, and what its rows carry
//! of a task, a profile and the host. Its settings are `settings`' (`rows::settings`; the password stored as typed,
//! not trimmed: [`set_setting`]). Statements only; `huntaway-platform`'s `Telemetry` decides.

use rusqlite::{Connection, OptionalExtension, params};

use crate::Result;

/// The settings telemetry keeps in `settings`.
pub mod keys {
    pub const URL: &str = "telemetry_url";
    pub const DATABASE: &str = "telemetry_database";
    pub const USER: &str = "telemetry_user";
    pub const PASSWORD: &str = "telemetry_password";
    pub const LOGS: &str = "telemetry_logs";
    pub const AGENTS: &str = "telemetry_agents";
    pub const INFLIGHT: &str = "telemetry_inflight";
    pub const DROPPED: &str = "telemetry_dropped";
    /// When this host first sent: `huntaway telemetry backfill` sends its history from before then.
    pub const SINCE: &str = "telemetry_since";
}

/// A setting as stored (untrimmed).
pub fn setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    super::settings::get(conn, key)
}

/// Stores a setting as given (a password is not trimmed); None or empty deletes it.
pub fn set_setting(conn: &Connection, key: &str, value: Option<&str>) -> Result<()> {
    match value {
        None | Some("") => {
            conn.prepare_cached("DELETE FROM settings WHERE key = ?1")?
                .execute([key])?;
        }
        Some(v) => {
            conn.prepare_cached(
                "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )?
            .execute([key, v])?;
        }
    }
    Ok(())
}

/// An outbox row: its id, its JSON and when it was added.
#[derive(Debug, Clone, PartialEq)]
pub struct OutboxRow {
    pub id: i64,
    pub row: String,
    pub at: String,
}

pub fn add(conn: &Connection, target: &str, row: &str, at: &str) -> Result<()> {
    conn.prepare_cached("INSERT INTO telemetry_outbox (target, row, at) VALUES (?1, ?2, ?3)")?
        .execute([target, row, at])?;
    Ok(())
}

/// How many rows wait, and their size (SQLite's `LENGTH`, in characters).
pub fn size(conn: &Connection) -> Result<(i64, i64)> {
    Ok(conn
        .prepare_cached(
            "SELECT COUNT(*) AS n, COALESCE(SUM(LENGTH(row)), 0) AS bytes FROM telemetry_outbox",
        )?
        .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?)
}

/// How many rows wait for each table.
pub fn queued(conn: &Connection) -> Result<Vec<(String, i64)>> {
    let mut s =
        conn.prepare_cached("SELECT target, COUNT(*) AS n FROM telemetry_outbox GROUP BY target")?;
    let rows = s
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// The table of the oldest row, if any.
pub fn oldest_target(conn: &Connection) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached("SELECT target FROM telemetry_outbox ORDER BY id LIMIT 1")?
        .query_row([], |r| r.get(0))
        .optional()?)
}

fn outbox(conn: &Connection, sql: &str, p: impl rusqlite::Params) -> Result<Vec<OutboxRow>> {
    let mut s = conn.prepare_cached(sql)?;
    let rows = s
        .query_map(p, |r| {
            Ok(OutboxRow {
                id: r.get(0)?,
                row: r.get(1)?,
                at: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// The oldest `limit` rows of `target`.
pub fn rows_of(conn: &Connection, target: &str, limit: i64) -> Result<Vec<OutboxRow>> {
    outbox(
        conn,
        "SELECT id, row, at FROM telemetry_outbox WHERE target = ?1 ORDER BY id LIMIT ?2",
        params![target, limit],
    )
}

/// `target`'s rows with ids in `[first, last]`.
pub fn rows_between(
    conn: &Connection,
    target: &str,
    first: i64,
    last: i64,
) -> Result<Vec<OutboxRow>> {
    outbox(
        conn,
        "SELECT id, row, at FROM telemetry_outbox WHERE target = ?1 AND id BETWEEN ?2 AND ?3 ORDER BY id",
        params![target, first, last],
    )
}

pub fn delete_between(conn: &Connection, target: &str, first: i64, last: i64) -> Result<()> {
    conn.prepare_cached("DELETE FROM telemetry_outbox WHERE target = ?1 AND id BETWEEN ?2 AND ?3")?
        .execute(params![target, first, last])?;
    Ok(())
}

pub fn delete_target(conn: &Connection, target: &str) -> Result<()> {
    conn.prepare_cached("DELETE FROM telemetry_outbox WHERE target = ?1")?
        .execute([target])?;
    Ok(())
}

pub fn delete_all(conn: &Connection) -> Result<()> {
    conn.prepare_cached("DELETE FROM telemetry_outbox")?
        .execute([])?;
    Ok(())
}

/// The id of the `n`th oldest row (from 1), if there are that many.
pub fn nth_id(conn: &Connection, n: i64) -> Result<Option<i64>> {
    Ok(conn
        .prepare_cached("SELECT id FROM telemetry_outbox ORDER BY id LIMIT 1 OFFSET ?1")?
        .query_row([n - 1], |r| r.get(0))
        .optional()?)
}

/// Deletes the rows up to `id`: how many.
pub fn delete_up_to(conn: &Connection, id: i64) -> Result<i64> {
    Ok(conn
        .prepare_cached("DELETE FROM telemetry_outbox WHERE id <= ?1")?
        .execute([id])? as i64)
}

/// The columns a task's rows carry.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskContext {
    pub profile: String,
    pub project_id: String,
    pub project_key: String,
    pub task_id: String,
    pub task_key: String,
    pub task_title: String,
}

/// A task's columns, if its profile sends (None when it doesn't, or the task is gone).
pub fn task_context(conn: &Connection, task: &str) -> Result<Option<TaskContext>> {
    let found = conn
        .prepare_cached(
            "SELECT t.id, t.project_id, t.number, t.title, p.key, f.name, f.telemetry, f.telemetry_titles
               FROM tasks t JOIN profiles f ON f.id = t.profile_id LEFT JOIN projects p ON p.id = t.project_id WHERE t.id = ?1",
        )?
        .query_row([task], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
            ))
        })
        .optional()?;
    let Some((id, project_id, number, title, key, name, telemetry, titles)) = found else {
        return Ok(None);
    };
    if telemetry == 0 {
        return Ok(None);
    }
    let key = key.unwrap_or_default();
    Ok(Some(TaskContext {
        profile: name,
        project_id: project_id.unwrap_or_default(),
        task_key: if key.is_empty() {
            String::new()
        } else {
            format!("{key}-{}", js_number(number))
        },
        project_key: key,
        task_id: id,
        task_title: if titles == 0 { String::new() } else { title },
    }))
}

/// A number as JavaScript writes it in a template (`1`, `1.5`).
pub fn js_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// A profile that sends: its name, whether titles go and its configs (JSON text). None when it doesn't (or is gone).
pub fn profile(conn: &Connection, id: &str) -> Result<Option<(String, bool, String)>> {
    let found = conn
        .prepare_cached(
            "SELECT name, telemetry, telemetry_titles, claude_config_ids FROM profiles WHERE id = ?1",
        )?
        .query_row([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .optional()?;
    Ok(found.and_then(|(name, telemetry, titles, configs)| {
        (telemetry != 0).then_some((name, titles != 0, configs))
    }))
}

/// The first profile that sends and has the config (by when it was made).
pub fn profile_with_config(conn: &Connection, config: &str) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached(
            "SELECT p.id FROM profiles p WHERE p.telemetry = 1
              AND EXISTS (SELECT 1 FROM json_each(p.claude_config_ids) j WHERE j.value = ?1) ORDER BY p.created_at, p.rowid LIMIT 1",
        )?
        .query_row([config], |r| r.get(0))
        .optional()?)
}

pub fn run_task(conn: &Connection, run: &str) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached("SELECT task_id FROM runs WHERE id = ?1")?
        .query_row([run], |r| r.get(0))
        .optional()?)
}

/// The tasks needing attention and the runs going, for the minute's metrics.
pub fn counts(conn: &Connection) -> Result<(i64, i64)> {
    let attention = conn
        .prepare_cached("SELECT COUNT(*) AS n FROM tasks WHERE status = 'needs_attention'")?
        .query_row([], |r| r.get(0))?;
    let running = conn
        .prepare_cached("SELECT COUNT(*) AS n FROM runs WHERE status != 'exited'")?
        .query_row([], |r| r.get(0))?;
    Ok((attention, running))
}

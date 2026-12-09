//! `automations` and `automation_runs` (apps/server/src/automations/AutomationRepo.ts): a project's automations and a
//! profile's routines, and their runs. Single statements and small groups; nothing here waits. An automation's `token`
//! and `secret` and a run's `batch_key` and `payload` are read only here, and never go on the wire. The trigger, action
//! and active hours are JSON text, read leniently by `huntaway-flow`.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::Result;
use crate::columns::bit;

/// An `automations` row, every column.
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationRow {
    pub id: String,
    pub profile_id: String,
    /// None for a profile's routine.
    pub project_id: Option<String>,
    pub name: String,
    pub enabled: bool,
    /// JSON (`TriggerInput`), keys sorted.
    pub trigger: String,
    /// JSON (`ActionInput`), keys sorted.
    pub action: String,
    /// The secret part of its webhook URL.
    pub token: String,
    pub secret: Option<String>,
    pub next_run_at: Option<String>,
    pub last_run_at: Option<String>,
    /// JSON (`ActiveHours`), or none.
    pub active_hours: Option<String>,
    pub precheck: Option<String>,
    pub budget_usd: Option<f64>,
    pub created_at: String,
    pub updated_at: String,
}

impl AutomationRow {
    pub fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(AutomationRow {
            id: row.get("id")?,
            profile_id: row.get("profile_id")?,
            project_id: row.get("project_id")?,
            name: row.get("name")?,
            enabled: bit(row, "enabled")?,
            trigger: row.get("trigger")?,
            action: row.get("action")?,
            token: row.get("token")?,
            secret: row.get("secret")?,
            next_run_at: row.get("next_run_at")?,
            last_run_at: row.get("last_run_at")?,
            active_hours: row.get("active_hours")?,
            precheck: row.get("precheck")?,
            budget_usd: row.get("budget_usd")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
        })
    }
}

/// An `automation_runs` row, every column.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRow {
    pub id: String,
    pub automation_id: String,
    pub source: String,
    pub status: String,
    pub detail: Option<String>,
    pub outcome: Option<String>,
    pub cost_usd: Option<f64>,
    pub task_id: Option<String>,
    pub delivery_id: Option<String>,
    pub event: Option<String>,
    pub count: i64,
    pub batch_id: Option<String>,
    pub due_at: Option<String>,
    pub created_at: String,
    pub finished_at: Option<String>,
    pub agent_run_id: Option<String>,
    pub batch_key: Option<String>,
    pub payload: Option<String>,
}

impl RunRow {
    /// A new run of `automation`: `source`, `status`, created `at`, nothing else said of it.
    pub fn new(id: &str, automation: &str, source: &str, status: &str, at: &str) -> RunRow {
        RunRow {
            id: id.to_owned(),
            automation_id: automation.to_owned(),
            source: source.to_owned(),
            status: status.to_owned(),
            detail: None,
            outcome: None,
            cost_usd: None,
            task_id: None,
            delivery_id: None,
            event: None,
            count: 1,
            batch_id: None,
            due_at: None,
            created_at: at.to_owned(),
            finished_at: None,
            agent_run_id: None,
            batch_key: None,
            payload: None,
        }
    }

    pub fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(RunRow {
            id: row.get("id")?,
            automation_id: row.get("automation_id")?,
            source: row.get("source")?,
            status: row.get("status")?,
            detail: row.get("detail")?,
            outcome: row.get("outcome")?,
            cost_usd: row.get("cost_usd")?,
            task_id: row.get("task_id")?,
            delivery_id: row.get("delivery_id")?,
            event: row.get("event")?,
            count: row.get("count")?,
            batch_id: row.get("batch_id")?,
            due_at: row.get("due_at")?,
            created_at: row.get("created_at")?,
            finished_at: row.get("finished_at")?,
            agent_run_id: row.get("agent_run_id")?,
            batch_key: row.get("batch_key")?,
            payload: row.get("payload")?,
        })
    }
}

const RUN: &str = "id, automation_id, source, status, detail, outcome, cost_usd, task_id, delivery_id, event, count, batch_id, due_at, created_at,
  finished_at, agent_run_id, batch_key, payload";

/// What a run's cost is counted as: as it recorded it, else its routine thread's so far, else its share of the agent run
/// that took its message in so far.
const COST: &str = "COALESCE(SUM(COALESCE(r.cost_usd, t.cost_usd, x.cost_usd / (SELECT COUNT(*) FROM automation_runs y WHERE y.agent_run_id = r.agent_run_id), 0)), 0) AS cost
  FROM automation_runs r
    LEFT JOIN tasks t ON t.id = r.task_id AND t.task_type = 'routine'
    LEFT JOIN runs x ON x.id = r.agent_run_id";

fn automations(
    conn: &Connection,
    sql: &str,
    args: &[&dyn rusqlite::ToSql],
) -> Result<Vec<AutomationRow>> {
    let mut s = conn.prepare_cached(sql)?;
    let rows = s
        .query_map(args, AutomationRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn runs_of(conn: &Connection, sql: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<RunRow>> {
    let mut s = conn.prepare_cached(sql)?;
    let rows = s
        .query_map(args, RunRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<AutomationRow>> {
    Ok(conn
        .prepare_cached("SELECT * FROM automations WHERE id = ?1")?
        .query_row([id], AutomationRow::from_row)
        .optional()?)
}

/// A project's automations, oldest first.
pub fn list(conn: &Connection, project: &str) -> Result<Vec<AutomationRow>> {
    automations(
        conn,
        "SELECT * FROM automations WHERE project_id = ?1 ORDER BY created_at, id",
        &[&project],
    )
}

/// A profile's routines (its automations in no project), oldest first.
pub fn list_routines(conn: &Connection, profile: &str) -> Result<Vec<AutomationRow>> {
    automations(
        conn,
        "SELECT * FROM automations WHERE profile_id = ?1 AND project_id IS NULL ORDER BY created_at, id",
        &[&profile],
    )
}

/// Every automation, oldest first.
pub fn all(conn: &Connection) -> Result<Vec<AutomationRow>> {
    automations(
        conn,
        "SELECT * FROM automations ORDER BY created_at, id",
        &[],
    )
}

/// The automations that are on and have a next run, each with whether its project is archived (a routine never is).
pub fn scheduled(conn: &Connection) -> Result<Vec<(AutomationRow, bool)>> {
    let mut s = conn.prepare_cached(
        "SELECT a.*, COALESCE(p.archived_at IS NOT NULL, 0) AS archived FROM automations a LEFT JOIN projects p ON p.id = a.project_id
          WHERE a.enabled = 1 AND a.next_run_at IS NOT NULL ORDER BY a.created_at, a.id",
    )?;
    let rows = s
        .query_map([], |r| {
            Ok((AutomationRow::from_row(r)?, bit(r, "archived")?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Adds an automation, every column as given.
pub fn insert(conn: &Connection, a: &AutomationRow) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO automations (id, profile_id, project_id, name, enabled, trigger, action, token, secret, next_run_at, last_run_at,
          active_hours, precheck, budget_usd, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
    )?
    .execute(params![
        a.id,
        a.profile_id,
        a.project_id,
        a.name,
        a.enabled as i64,
        a.trigger,
        a.action,
        a.token,
        a.secret,
        a.next_run_at,
        a.last_run_at,
        a.active_hours,
        a.precheck,
        a.budget_usd,
        a.created_at,
        a.updated_at,
    ])?;
    Ok(())
}

/// Writes every column but its id, owner and creation (an update writes what it read, changed).
pub fn update(conn: &Connection, a: &AutomationRow) -> Result<()> {
    conn.prepare_cached(
        "UPDATE automations SET updated_at = ?2, name = ?3, enabled = ?4, trigger = ?5, action = ?6, secret = ?7, token = ?8,
          next_run_at = ?9, active_hours = ?10, precheck = ?11, budget_usd = ?12 WHERE id = ?1",
    )?
    .execute(params![
        a.id,
        a.updated_at,
        a.name,
        a.enabled as i64,
        a.trigger,
        a.action,
        a.secret,
        a.token,
        a.next_run_at,
        a.active_hours,
        a.precheck,
        a.budget_usd,
    ])?;
    Ok(())
}

pub fn delete(conn: &Connection, id: &str) -> Result<()> {
    conn.prepare_cached("DELETE FROM automations WHERE id = ?1")?
        .execute([id])?;
    Ok(())
}

/// When it last ran (not a change to it: `updated_at` stays).
pub fn set_last_run(conn: &Connection, id: &str, at: &str) -> Result<()> {
    conn.prepare_cached("UPDATE automations SET last_run_at = ?2 WHERE id = ?1")?
        .execute(params![id, at])?;
    Ok(())
}

/// Claims a scheduled run: its next run moved on to `next` (and for `once`, the automation turned off), if it's still on
/// and still due at `due`. False if something else claimed it first.
pub fn claim(
    conn: &Connection,
    id: &str,
    due: &str,
    next: Option<&str>,
    once: bool,
) -> Result<bool> {
    let n = conn
        .prepare_cached(
            "UPDATE automations SET next_run_at = ?3, enabled = CASE WHEN ?4 = 1 THEN 0 ELSE enabled END
              WHERE id = ?1 AND next_run_at = ?2 AND enabled = 1",
        )?
        .execute(params![id, due, next, once as i64])?;
    Ok(n > 0)
}

pub fn insert_run(conn: &Connection, r: &RunRow) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO automation_runs (id, automation_id, source, status, detail, task_id, agent_run_id, delivery_id, event, count, batch_key,
          batch_id, payload, due_at, outcome, cost_usd, created_at, finished_at)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
    )?
    .execute(params![
        r.id,
        r.automation_id,
        r.source,
        r.status,
        r.detail,
        r.task_id,
        r.agent_run_id,
        r.delivery_id,
        r.event,
        r.count,
        r.batch_key,
        r.batch_id,
        r.payload,
        r.due_at,
        r.outcome,
        r.cost_usd,
        r.created_at,
        r.finished_at,
    ])?;
    Ok(())
}

pub fn get_run(conn: &Connection, id: &str) -> Result<Option<RunRow>> {
    Ok(runs_of(
        conn,
        &format!("SELECT {RUN} FROM automation_runs WHERE id = ?1"),
        &[&id],
    )?
    .into_iter()
    .next())
}

/// An automation's latest runs, newest first.
pub fn runs(conn: &Connection, automation: &str, limit: i64) -> Result<Vec<RunRow>> {
    runs_of(
        conn,
        &format!(
            "SELECT {RUN} FROM automation_runs WHERE automation_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2"
        ),
        &[&automation, &limit],
    )
}

/// Ends a run: its status, the task it made or messaged (kept if none), why, and when.
pub fn finish_run(
    conn: &Connection,
    id: &str,
    status: &str,
    task: Option<&str>,
    detail: Option<&str>,
    at: &str,
) -> Result<()> {
    conn.prepare_cached(
        "UPDATE automation_runs SET status = ?2, task_id = COALESCE(?3, task_id), detail = ?4, finished_at = ?5 WHERE id = ?1",
    )?
    .execute(params![id, status, task, detail, at])?;
    Ok(())
}

/// Links a run to the task it made or messaged (None: none after all).
pub fn set_run_task(conn: &Connection, id: &str, task: Option<&str>) -> Result<()> {
    conn.prepare_cached("UPDATE automation_runs SET task_id = ?2 WHERE id = ?1")?
        .execute(params![id, task])?;
    Ok(())
}

/// How a routine thread's run ended, and what it cost.
pub fn set_outcome(conn: &Connection, id: &str, outcome: &str, cost: Option<f64>) -> Result<()> {
    conn.prepare_cached("UPDATE automation_runs SET outcome = ?2, cost_usd = ?3 WHERE id = ?1")?
        .execute(params![id, outcome, cost])?;
    Ok(())
}

/// Runs left `running` by a server that stopped become failed, and aren't run again. How many.
pub fn mark_interrupted(conn: &Connection, at: &str) -> Result<usize> {
    Ok(conn
        .prepare_cached(
            "UPDATE automation_runs SET status = 'failed', finished_at = ?1,
              detail = 'Interrupted: the server stopped while this ran, so it may or may not have taken effect. It is not run again.'
              WHERE status = 'running'",
        )?
        .execute([at])?)
}

/// Runs kept per automation: up to `keep_runs`, of those older than `cutoff` only `keep_recent`, payloads for
/// `keep_payloads`; never pending or running ones, nor those since `costs_since` that cost something or made a task.
pub fn prune(
    conn: &Connection,
    cutoff: &str,
    costs_since: &str,
    keep_runs: i64,
    keep_recent: i64,
    keep_payloads: i64,
) -> Result<()> {
    let ids: Vec<String> = {
        let mut s = conn.prepare_cached("SELECT id FROM automations")?;
        s.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    let newest = "SELECT id FROM automation_runs WHERE automation_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2";
    let kept = "(created_at >= ?3 AND (COALESCE(cost_usd, 0) > 0 OR (status = 'ok' AND task_id IS NOT NULL)))";
    for id in ids {
        conn.prepare_cached(&format!(
            "DELETE FROM automation_runs WHERE automation_id = ?1 AND status NOT IN ('pending', 'running')
              AND id NOT IN ({newest}) AND NOT {kept}"
        ))?
        .execute(params![id, keep_runs, costs_since])?;
        conn.prepare_cached(&format!(
            "DELETE FROM automation_runs WHERE automation_id = ?1 AND status NOT IN ('pending', 'running') AND created_at < ?4
              AND id NOT IN ({newest}) AND NOT {kept}"
        ))?
        .execute(params![id, keep_recent, costs_since, cutoff])?;
        conn.prepare_cached(
            "UPDATE automation_runs SET payload = NULL WHERE automation_id = ?1 AND payload IS NOT NULL
              AND status NOT IN ('pending', 'running') AND id NOT IN
              (SELECT id FROM automation_runs WHERE automation_id = ?1 AND payload IS NOT NULL ORDER BY created_at DESC, rowid DESC LIMIT ?2)",
        )?
        .execute(params![id, keep_payloads])?;
    }
    Ok(())
}

fn first_id(conn: &Connection, sql: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached(sql)?
        .query_row(args, |r| r.get(0))
        .optional()?)
}

/// The earlier run with this delivery id since `since` that counts (pending, coalesced, running or ok), if any.
pub fn seen_delivery(
    conn: &Connection,
    automation: &str,
    delivery: &str,
    since: &str,
) -> Result<Option<String>> {
    first_id(
        conn,
        "SELECT id FROM automation_runs WHERE automation_id = ?1 AND delivery_id = ?2 AND created_at >= ?3
          AND status IN ('pending', 'coalesced', 'running', 'ok') ORDER BY created_at LIMIT 1",
        &[&automation, &delivery, &since],
    )
}

/// The pending run deliveries with this coalescing key join, if any.
pub fn pending_batch(conn: &Connection, automation: &str, key: &str) -> Result<Option<String>> {
    first_id(
        conn,
        "SELECT id FROM automation_runs WHERE automation_id = ?1 AND status = 'pending' AND COALESCE(batch_key, '') = ?2 LIMIT 1",
        &[&automation, &key],
    )
}

/// A delivery joins a pending batch: one more, which runs with the latest delivery's values.
pub fn join_batch(
    conn: &Connection,
    batch: &str,
    payload: &str,
    delivery: Option<&str>,
    event: Option<&str>,
) -> Result<()> {
    conn.prepare_cached(
        "UPDATE automation_runs SET count = count + 1, payload = ?2, delivery_id = COALESCE(delivery_id, ?3), event = ?4 WHERE id = ?1",
    )?
    .execute(params![batch, payload, delivery, event])?;
    Ok(())
}

pub fn pending_count(conn: &Connection, automation: &str) -> Result<i64> {
    Ok(conn
        .prepare_cached(
            "SELECT COUNT(*) FROM automation_runs WHERE automation_id = ?1 AND status = 'pending'",
        )?
        .query_row([automation], |r| r.get(0))?)
}

/// The pending runs whose window has closed by `at`, oldest first.
pub fn pending_due(conn: &Connection, at: &str) -> Result<Vec<RunRow>> {
    runs_of(
        conn,
        &format!(
            "SELECT {RUN} FROM automation_runs WHERE status = 'pending' AND due_at <= ?1 ORDER BY due_at"
        ),
        &[&at],
    )
}

/// Claims a pending run: `running`, or `skipped` with why. The run as claimed, or None if it isn't pending any more.
pub fn claim_pending(
    conn: &Connection,
    id: &str,
    status: &str,
    detail: Option<&str>,
    at: &str,
) -> Result<Option<RunRow>> {
    let finished = (status == "skipped").then_some(at);
    let n = conn
        .prepare_cached(
            "UPDATE automation_runs SET status = ?2, detail = ?3, finished_at = ?4 WHERE id = ?1 AND status = 'pending'",
        )?
        .execute(params![id, status, detail, finished])?;
    if n == 0 {
        return Ok(None);
    }
    get_run(conn, id)
}

/// The latest delivery kept, for the next test delivery.
pub fn latest_payload(conn: &Connection, automation: &str) -> Result<Option<String>> {
    first_id(
        conn,
        "SELECT payload FROM automation_runs WHERE automation_id = ?1 AND payload IS NOT NULL ORDER BY created_at DESC, rowid DESC LIMIT 1",
        &[&automation],
    )
}

/// What an automation's runs kept have cost, since `since` (all of them for None).
pub fn spent(conn: &Connection, automation: &str, since: Option<&str>) -> Result<f64> {
    let cost: Option<f64> = match since {
        None => conn
            .prepare_cached(&format!("SELECT {COST} WHERE r.automation_id = ?1"))?
            .query_row([automation], |r| r.get(0))
            .optional()?
            .flatten(),
        Some(since) => conn
            .prepare_cached(&format!(
                "SELECT {COST} WHERE r.automation_id = ?1 AND r.created_at >= ?2"
            ))?
            .query_row([automation, since], |r| r.get(0))
            .optional()?
            .flatten(),
    };
    Ok(cost.unwrap_or(0.0))
}

/// A run's share of the agent run that took its message in, so far.
pub fn share_so_far(conn: &Connection, run: &str) -> Result<Option<f64>> {
    Ok(conn
        .prepare_cached(
            "SELECT x.cost_usd / (SELECT COUNT(*) FROM automation_runs y WHERE y.agent_run_id = x.id) AS cost
              FROM automation_runs r JOIN runs x ON x.id = r.agent_run_id WHERE r.id = ?1",
        )?
        .query_row([run], |r| r.get::<_, Option<f64>>(0))
        .optional()?
        .flatten())
}

/// The routine thread of an earlier run that's still working or waiting for its usage limit, if any.
pub fn still_running(conn: &Connection, automation: &str) -> Result<Option<String>> {
    first_id(
        conn,
        "SELECT t.id AS id FROM automation_runs r JOIN tasks t ON t.id = r.task_id
          WHERE r.automation_id = ?1 AND t.task_type = 'routine' AND (t.running = 1 OR t.waiting = 1) ORDER BY r.created_at DESC LIMIT 1",
        &[&automation],
    )
}

/// The run a routine thread is for.
pub fn run_of_task(conn: &Connection, task: &str) -> Result<Option<RunRow>> {
    Ok(runs_of(
        conn,
        &format!(
            "SELECT {RUN} FROM automation_runs WHERE task_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1"
        ),
        &[&task],
    )?
    .into_iter()
    .next())
}

/// An agent run ended: the automation runs it took the messages of record what it cost, split evenly between them. The
/// automations whose runs those are.
pub fn agent_run_ended(conn: &Connection, run: &str) -> Result<Vec<String>> {
    conn.prepare_cached(
        "UPDATE automation_runs SET cost_usd = (SELECT cost_usd FROM runs WHERE id = ?1)
          / (SELECT COUNT(*) FROM automation_runs WHERE agent_run_id = ?1) WHERE agent_run_id = ?1",
    )?
    .execute([run])?;
    let mut s = conn.prepare_cached(
        "SELECT DISTINCT automation_id FROM automation_runs WHERE agent_run_id = ?1",
    )?;
    let ids = s
        .query_map([run], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// Routine threads not running nor waiting whose last activity was before `cutoff`.
pub fn old_routine_threads(conn: &Connection, cutoff: &str) -> Result<Vec<String>> {
    let mut s = conn.prepare_cached(
        "SELECT id FROM tasks WHERE task_type = 'routine' AND running = 0 AND waiting = 0 AND last_activity_at < ?1 ORDER BY created_at",
    )?;
    let ids = s
        .query_map([cutoff], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// The id of the profile's assistant thread, if it has one.
pub fn assistant_of(conn: &Connection, profile: &str) -> Result<Option<String>> {
    first_id(
        conn,
        "SELECT id FROM tasks WHERE profile_id = ?1 AND task_type = 'assistant' LIMIT 1",
        &[&profile],
    )
}

/// A link's name, by id.
pub fn link_name(conn: &Connection, id: &str) -> Result<Option<String>> {
    first_id(conn, "SELECT name FROM links WHERE id = ?1", &[&id])
}

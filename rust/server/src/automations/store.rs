//! Automations and their runs, as the database has them.

use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::Value;

use super::delivery::sorted_json;
use super::schedule::DAY;
use crate::contract::types::*;
use crate::error::{Res, not_found};
use crate::platform::row::{Cols, Rows};
use crate::platform::time;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stored {
    pub id: String,
    pub profile_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub enabled: bool,
    pub trigger: Trigger,
    pub action: Action,
    pub token: String,
    pub secret: Option<String>,
    pub next_run_at: Option<String>,
    pub last_run_at: Option<String>,
    pub active_hours: Option<ActiveHours>,
    pub precheck: Option<String>,
    pub budget_usd: Option<f64>,
    pub created_at: String,
    pub updated_at: String,
}
impl Stored {
    pub fn hook_path(&self) -> String {
        format!("/api/hooks/{}/{}", self.id, self.token)
    }
    pub fn is_signed(&self) -> bool {
        self.secret.as_ref().is_some_and(|s| !s.is_empty())
    }
    /// Whether each of its runs is a new thread of the assistant's.
    pub fn is_fresh(&self) -> bool {
        matches!(self.action, Action::MessageAssistant { mode: AssistantMode::Fresh, .. })
    }
}

#[derive(Deserialize)]
struct Row {
    id: String,
    profile_id: String,
    project_id: Option<String>,
    name: String,
    enabled: bool,
    trigger: Value,
    action: Value,
    token: String,
    secret: Option<String>,
    next_run_at: Option<String>,
    last_run_at: Option<String>,
    active_hours: Option<ActiveHours>,
    precheck: Option<String>,
    budget_usd: Option<f64>,
    created_at: String,
    updated_at: String,
}

fn trigger(t: Value) -> Option<Trigger> {
    Some(match serde_json::from_value(t).ok()? {
        TriggerInput::Interval { every_minutes } => Trigger::Interval { every_minutes },
        TriggerInput::Daily { time, weekdays } => {
            Trigger::Daily { time, weekdays: weekdays.iter().flatten().filter_map(|d| Weekday::read(&d.to_lowercase())).collect() }
        }
        TriggerInput::Cron { expr } => Trigger::Cron { expr },
        TriggerInput::At { at } => Trigger::At { at },
        TriggerInput::Webhook { filters, coalesce_seconds, coalesce_key } => Trigger::Webhook {
            filters: filters.into_iter().flatten().map(|f| Filter { path: f.path, op: f.op, value: f.value.unwrap_or_default() }).collect(),
            coalesce_seconds: coalesce_seconds.unwrap_or(0),
            coalesce_key: coalesce_key.unwrap_or_default(),
        },
    })
}
fn action(a: Value) -> Option<Action> {
    Some(match serde_json::from_value(a).ok()? {
        ActionInput::MessageAssistant { message, mode } => Action::MessageAssistant { message, mode: mode.unwrap_or_default() },
        ActionInput::SendToTask { task_id, message } => Action::SendToTask { task_id, message },
        ActionInput::CreateTask { title, description, task_type, labels, claude_config_id, model, effort, status, start } => {
            let has = |l: &DocumentLabel| task_type.as_deref() == Some(l.as_str()) || labels.iter().flatten().any(|x| x == l.as_str());
            let labels: Vec<_> = DocumentLabel::ALL.iter().copied().filter(has).collect();
            Action::CreateTask {
                title,
                description: description.unwrap_or_default(),
                task_type: task_type.filter(|k| k == "scratch"),
                labels: Some(labels).filter(|l| !l.is_empty()),
                claude_config_id,
                model,
                effort,
                status: status.as_deref().and_then(ActionStatus::read).unwrap_or_default(),
                start: start == Some(true),
            }
        }
    })
}
/// One whose trigger or action can't be read isn't there.
fn select(c: &Connection, rest: &str, params: impl rusqlite::Params) -> Res<Vec<Stored>> {
    let read = |r: Row| {
        Some(Stored {
            trigger: trigger(r.trigger)?,
            action: action(r.action)?,
            id: r.id,
            profile_id: r.profile_id,
            project_id: r.project_id,
            name: r.name,
            enabled: r.enabled,
            token: r.token,
            secret: r.secret,
            next_run_at: r.next_run_at,
            last_run_at: r.last_run_at,
            active_hours: r.active_hours,
            precheck: r.precheck,
            budget_usd: r.budget_usd,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
    };
    Ok(c.rows::<Row>(&format!("SELECT * FROM automations WHERE {rest}"), params)?.into_iter().filter_map(read).collect())
}

pub fn get(c: &Connection, id: &str) -> Res<Option<Stored>> {
    Ok(select(c, "id = ?", [id])?.pop())
}
pub fn need(c: &Connection, id: &str) -> Res<Stored> {
    get(c, id)?.ok_or_else(|| not_found("automation", id))
}
pub fn of_project(c: &Connection, project: &str) -> Res<Vec<Stored>> {
    select(c, "project_id = ? ORDER BY created_at, id", [project])
}
pub fn routines(c: &Connection, profile: &str) -> Res<Vec<Stored>> {
    select(c, "profile_id = ? AND project_id IS NULL ORDER BY created_at, id", [profile])
}
pub fn due(c: &Connection, now: &str) -> Res<Vec<Stored>> {
    select(c, "enabled = 1 AND next_run_at <= ? ORDER BY created_at, id", [now])
}

/// Writes one, whether it is new or not.
pub fn save(c: &Connection, a: &Stored) -> Res<()> {
    let text = |v: Result<Value, _>| v.map(|v| sorted_json(&v));
    let cols = Cols::new()
        .set("name", &a.name)
        .set("enabled", a.enabled)
        .set("trigger", text(serde_json::to_value(&a.trigger))?)
        .set("action", text(serde_json::to_value(&a.action))?)
        .set("token", &a.token)
        .set("secret", &a.secret)
        .set("next_run_at", &a.next_run_at)
        .json("active_hours", &a.active_hours)
        .set("precheck", &a.precheck)
        .set("budget_usd", a.budget_usd)
        .set("updated_at", &a.updated_at);
    if c.update("automations", &a.id, &cols)? > 0 {
        return Ok(());
    }
    let cols = cols.set("id", &a.id).set("profile_id", &a.profile_id).set("project_id", &a.project_id).set("created_at", &a.created_at);
    c.insert("automations", &cols)
}
pub fn delete(c: &Connection, id: &str) -> Res<()> {
    c.run("DELETE FROM automations WHERE id = ?", [id]).map(drop)
}
pub fn set_last_run(c: &Connection, id: &str, at: &str) -> Res<()> {
    c.run("UPDATE automations SET last_run_at = ? WHERE id = ?", [at, id]).map(drop)
}
/// Takes one's next run, unless somebody else has or it changed.
pub fn claim(c: &Connection, a: &Stored, next: Option<&str>) -> Res<bool> {
    let once = matches!(a.trigger, Trigger::At { .. });
    let sql = "UPDATE automations SET next_run_at = ?, enabled = enabled AND NOT ? WHERE id = ? AND next_run_at = ? AND enabled = 1";
    Ok(c.run(sql, params![next, once, a.id, a.next_run_at])? > 0)
}

/// A run, with what only the server knows of it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Ran {
    #[serde(flatten)]
    pub run: AutomationRun,
    pub agent_run_id: Option<String>,
    pub batch_key: Option<String>,
    pub payload: Option<String>,
}
impl std::ops::Deref for Ran {
    type Target = AutomationRun;

    fn deref(&self) -> &AutomationRun {
        &self.run
    }
}
impl std::ops::DerefMut for Ran {
    fn deref_mut(&mut self) -> &mut AutomationRun {
        &mut self.run
    }
}

const RAN: &str = "SELECT id, automation_id, source, status, detail, outcome, cost_usd, task_id, delivery_id, event, count, batch_id, due_at, created_at,
  finished_at, agent_run_id, batch_key, payload FROM automation_runs WHERE";

pub fn insert_run(c: &Connection, r: &Ran) -> Res<()> {
    let cols = Cols::new()
        .set("id", &r.id)
        .set("automation_id", &r.automation_id)
        .set("source", r.source)
        .set("status", r.status)
        .set("detail", &r.detail)
        .set("outcome", r.outcome)
        .set("cost_usd", r.cost_usd)
        .set("task_id", &r.task_id)
        .set("delivery_id", &r.delivery_id)
        .set("event", &r.event)
        .set("count", r.count)
        .set("batch_id", &r.batch_id)
        .set("due_at", &r.due_at)
        .set("created_at", &r.created_at)
        .set("finished_at", &r.finished_at)
        .set("agent_run_id", &r.agent_run_id)
        .set("batch_key", &r.batch_key)
        .set("payload", &r.payload);
    c.insert("automation_runs", &cols)
}
pub fn run(c: &Connection, id: &str) -> Res<Option<Ran>> {
    c.row(&format!("{RAN} id = ?"), [id])
}
/// The latest first.
pub fn runs(c: &Connection, automation: &str, limit: i64) -> Res<Vec<Ran>> {
    c.rows(&format!("{RAN} automation_id = ? ORDER BY created_at DESC, rowid DESC LIMIT ?"), params![automation, limit])
}
pub fn run_of_task(c: &Connection, task: &str) -> Res<Option<Ran>> {
    c.row(&format!("{RAN} task_id = ? ORDER BY created_at DESC, rowid DESC LIMIT 1"), [task])
}
pub fn finish_run(c: &Connection, id: &str, status: AutomationRunStatus, task: Option<&str>, detail: Option<&str>, at: &str) -> Res<()> {
    let sql = "UPDATE automation_runs SET status = ?, task_id = COALESCE(?, task_id), detail = ?, finished_at = ? WHERE id = ?";
    c.run(sql, params![status, task, detail, at, id]).map(drop)
}
pub fn set_run_task(c: &Connection, id: &str, task: Option<&str>) -> Res<()> {
    c.run("UPDATE automation_runs SET task_id = ? WHERE id = ?", params![task, id]).map(drop)
}
pub fn set_outcome(c: &Connection, id: &str, outcome: RunOutcome, cost: Option<f64>) -> Res<()> {
    c.run("UPDATE automation_runs SET outcome = ?, cost_usd = ? WHERE id = ?", params![outcome, cost, id]).map(drop)
}
pub fn mark_interrupted(c: &Connection, at: &str) -> Res<usize> {
    let sql = "UPDATE automation_runs SET status = 'failed', finished_at = ?,
      detail = 'Interrupted: the server stopped while this ran, so it may or may not have taken effect. It is not run again.' WHERE status = 'running'";
    c.run(sql, [at])
}

const KEEP_RUNS: i64 = 1000;
pub const KEEP_RECENT: i64 = 50;
const KEEP_PAYLOADS: i64 = 5;
/// How long a delivery is known, so that it isn't taken twice.
pub const KNOWN: i64 = 7 * DAY;

/// Forgets old runs, but for those a budget still counts.
pub fn prune(c: &Connection, now: i64) -> Res<()> {
    let (cutoff, costs) = (time::iso(now - KNOWN), time::iso(now - 2 * DAY));
    let newest = "id NOT IN (SELECT id FROM automation_runs WHERE automation_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2)";
    let over = "automation_id = ?1 AND status NOT IN ('pending', 'running')";
    let costs_nothing = "NOT (created_at >= ?3 AND (COALESCE(cost_usd, 0) > 0 OR (status = 'ok' AND task_id IS NOT NULL)))";
    for id in c.list::<String>("SELECT id FROM automations", [])? {
        c.run(&format!("DELETE FROM automation_runs WHERE {over} AND {newest} AND {costs_nothing}"), params![id, KEEP_RUNS, costs])?;
        let old = format!("DELETE FROM automation_runs WHERE {over} AND {newest} AND {costs_nothing} AND created_at < ?4");
        c.run(&old, params![id, KEEP_RECENT, costs, cutoff])?;
        let payloads = "SELECT id FROM automation_runs WHERE automation_id = ?1 AND payload IS NOT NULL ORDER BY created_at DESC, rowid DESC LIMIT ?2";
        let forget = format!("UPDATE automation_runs SET payload = NULL WHERE {over} AND payload IS NOT NULL AND id NOT IN ({payloads})");
        c.run(&forget, params![id, KEEP_PAYLOADS])?;
    }
    Ok(())
}

// Deliveries.

pub fn seen_delivery(c: &Connection, automation: &str, delivery: &str, since: &str) -> Res<Option<String>> {
    let sql = "SELECT id FROM automation_runs WHERE automation_id = ? AND delivery_id = ? AND created_at >= ?
      AND status IN ('pending', 'coalesced', 'running', 'ok') ORDER BY created_at LIMIT 1";
    c.one(sql, [automation, delivery, since])
}
pub fn pending_batch(c: &Connection, automation: &str, key: &str) -> Res<Option<String>> {
    c.one("SELECT id FROM automation_runs WHERE automation_id = ? AND status = 'pending' AND COALESCE(batch_key, '') = ? LIMIT 1", [automation, key])
}
pub fn join_batch(c: &Connection, batch: &str, r: &Ran) -> Res<()> {
    let sql = "UPDATE automation_runs SET count = count + 1, payload = ?, delivery_id = COALESCE(delivery_id, ?), event = ? WHERE id = ?";
    c.run(sql, params![r.payload, r.delivery_id, r.event, batch]).map(drop)
}
pub fn pending_count(c: &Connection, automation: &str) -> Res<i64> {
    c.count("SELECT COUNT(*) FROM automation_runs WHERE automation_id = ? AND status = 'pending'", [automation])
}
/// The runs waiting for more deliveries whose time is up: each and its automation.
pub fn pending_due(c: &Connection, at: &str) -> Res<Vec<Ran>> {
    c.rows(&format!("{RAN} status = 'pending' AND due_at <= ? ORDER BY due_at"), [at])
}
pub fn claim_pending(c: &Connection, id: &str, skipped: Option<&str>, at: &str) -> Res<Option<Ran>> {
    let status = if skipped.is_some() { AutomationRunStatus::Skipped } else { AutomationRunStatus::Running };
    let sql = "UPDATE automation_runs SET status = ?, detail = ?, finished_at = ? WHERE id = ? AND status = 'pending'";
    Ok(if c.run(sql, params![status, skipped, skipped.map(|_| at), id])? > 0 { run(c, id)? } else { None })
}
pub fn latest_payload(c: &Connection, automation: &str) -> Res<Option<String>> {
    let sql = "SELECT payload FROM automation_runs WHERE automation_id = ? AND payload IS NOT NULL ORDER BY created_at DESC, rowid DESC LIMIT 1";
    c.one(sql, [automation])
}

// What they cost, and their threads.

pub fn spent(c: &Connection, automation: &str, since: Option<&str>) -> Res<f64> {
    let sql = "SELECT CAST(COALESCE(SUM(COALESCE(r.cost_usd, t.cost_usd,
        x.cost_usd / (SELECT COUNT(*) FROM automation_runs y WHERE y.agent_run_id = r.agent_run_id), 0)), 0) AS REAL)
      FROM automation_runs r LEFT JOIN tasks t ON t.id = r.task_id AND t.task_type = 'routine' LEFT JOIN runs x ON x.id = r.agent_run_id
      WHERE r.automation_id = ? AND r.created_at >= ?";
    Ok(c.one(sql, [automation, since.unwrap_or_default()])?.unwrap_or(0.0))
}
/// What a run costs so far, of the agent's run that took it in with others.
pub fn share_so_far(c: &Connection, id: &str) -> Res<Option<f64>> {
    let sql = "SELECT CAST(x.cost_usd / (SELECT COUNT(*) FROM automation_runs y WHERE y.agent_run_id = x.id) AS REAL)
      FROM automation_runs r JOIN runs x ON x.id = r.agent_run_id WHERE r.id = ?";
    c.one(sql, [id])
}
/// The number of the thread of its that is still at work.
pub fn still_running(c: &Connection, automation: &str) -> Res<Option<i64>> {
    let sql = "SELECT t.number FROM automation_runs r JOIN tasks t ON t.id = r.task_id
      WHERE r.automation_id = ? AND t.task_type = 'routine' AND (t.running = 1 OR t.waiting = 1) ORDER BY r.created_at DESC LIMIT 1";
    c.one(sql, [automation])
}
/// Shares an agent's run's cost out among the runs it took in. The automations whose they are.
pub fn agent_run_ended(c: &Connection, agent_run: &str) -> Res<Vec<Stored>> {
    let sql = "UPDATE automation_runs SET cost_usd = (SELECT cost_usd FROM runs WHERE id = ?1)
      / (SELECT COUNT(*) FROM automation_runs WHERE agent_run_id = ?1) WHERE agent_run_id = ?1";
    c.run(sql, [agent_run])?;
    select(c, "id IN (SELECT automation_id FROM automation_runs WHERE agent_run_id = ?)", [agent_run])
}
pub fn old_threads(c: &Connection, cutoff: &str) -> Res<Vec<String>> {
    let sql = "SELECT id FROM tasks WHERE task_type = 'routine' AND running = 0 AND waiting = 0 AND last_activity_at < ? ORDER BY created_at";
    c.list(sql, [cutoff])
}

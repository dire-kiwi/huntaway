//! Telemetry: what tasks, runs and this server did, sent to the user's own ClickHouse. It is off until an address is
//! set, only of the profiles that allow it, and without titles unless they allow those too. Rows wait in the database
//! until they have been taken, so none is lost while ClickHouse is away.

pub mod backfill;
pub mod clickhouse;
pub mod lag;
pub mod otlp;

use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::app::{App, Inner};
use crate::contract::types::{
    TelemetryLogs as Logs, TelemetryPatch, TelemetryState as State_, TelemetryStatus, TelemetryStatusFrom as From, TelemetryTestResult,
};
use crate::error::{Res, invalid};
use crate::platform::config::Config;
use crate::platform::db::Tx;
use crate::platform::identity::Identity;
use crate::platform::json;
use crate::platform::lock::held;
use crate::platform::row::Rows;
use crate::platform::text::{clip, some};
use crate::platform::{log, time};
use crate::settings::store::{get, set, set_as_is};
use crate::{info, warn};
use clickhouse::{Failed, Query, TABLES, Target, between, query, split};

const FLUSH: Duration = Duration::from_secs(10);
const MOST_WAIT: Duration = Duration::from_secs(5 * 60);
const SETUP_WAIT: Duration = Duration::from_secs(30 * 60);
const SAMPLE: Duration = Duration::from_secs(60);
const BATCH: i64 = 1000;
const LOG_LINES: u32 = 100;
const MOST_ROWS: i64 = 200_000;
const MOST_BYTES: i64 = 100 << 20;

const URL: &str = "telemetry_url";
const DATABASE: &str = "telemetry_database";
const USER: &str = "telemetry_user";
const PASSWORD: &str = "telemetry_password";
const LOGS: &str = "telemetry_logs";
const AGENTS: &str = "telemetry_agents";
const INFLIGHT: &str = "telemetry_inflight";
const DROPPED: &str = "telemetry_dropped";
pub const SINCE: &str = "telemetry_since";

#[derive(Clone)]
struct Setup {
    target: Target,
    logs: Logs,
    agents: bool,
    from: From,
}

#[derive(Default)]
struct Exporter {
    state: State_,
    last_ok_at: Option<String>,
    last_error: Option<String>,
    last_error_at: Option<String>,
    next_attempt_at: Option<String>,
    sent: i64,
    failures: u32,
    due: Option<Instant>,
}

/// The lines of the log sent in this second, and how many weren't.
#[derive(Default)]
struct Second {
    at: i64,
    taken: u32,
    left: u32,
}

pub struct State {
    host_id: String,
    host_name: String,
    version: String,
    on: AtomicBool,
    setup: Mutex<Option<Setup>>,
    exporter: Mutex<Exporter>,
    second: Mutex<Second>,
    wake: Notify,
    sending: tokio::sync::Mutex<()>,
    /// The logins whose own telemetry has been told of.
    told: Mutex<HashSet<String>>,
    pub lag: lag::Lag,
}
impl State {
    pub fn new(config: &Config, identity: &Identity) -> Self {
        Self {
            host_id: identity.host_id.clone(),
            host_name: identity.host_name.clone(),
            version: config.version.clone(),
            on: AtomicBool::default(),
            setup: Mutex::default(),
            exporter: Mutex::default(),
            second: Mutex::default(),
            wake: Notify::new(),
            sending: tokio::sync::Mutex::default(),
            told: Mutex::default(),
            lag: lag::Lag::default(),
        }
    }
}

fn setup(c: &Connection, config: &Config) -> Res<Option<Setup>> {
    let logs = get(c, LOGS)?.and_then(|l| Logs::read(&l)).unwrap_or(Logs::Warn);
    let agents = get(c, AGENTS)?.as_deref() != Some("false");
    if let Some(url) = get(c, URL)?.filter(|u| !u.trim().is_empty()) {
        let database = get(c, DATABASE)?.filter(|d| !d.is_empty()).unwrap_or_else(|| "huntaway".into());
        let target = Target { url, database, user: get(c, USER)?.unwrap_or_default(), password: get(c, PASSWORD)?.unwrap_or_default() };
        return Ok(Some(Setup { target, logs, agents, from: From::Settings }));
    }
    let flag = config.telemetry_url.as_deref().and_then(some).and_then(|u| split(&u).ok());
    Ok(flag.map(|p| {
        let target = Target { url: p.url, database: p.database.unwrap_or_else(|| "huntaway".into()), user: p.user, password: p.password };
        Setup { target, logs, agents, from: From::Flag }
    }))
}

/// Takes up the settings as they are now.
pub fn reload(app: &Inner) -> Res<()> {
    let s = &app.telemetry;
    let now = app.tx(|t| {
        let now = setup(t, &app.config)?;
        if now.is_some() && get(t, SINCE)?.is_none() {
            set(t, SINCE, Some(&time::now()))?;
        }
        Ok(now)
    })?;
    s.on.store(now.is_some(), Ordering::Relaxed);
    log::take(now.as_ref().map_or(Logs::Off, |n| n.logs));
    {
        let mut e = held(&s.exporter);
        (e.failures, e.next_attempt_at) = (0, None);
        e.state = match e.state {
            _ if now.is_none() => State_::Off,
            State_::Off | State_::Error => State_::Ok,
            state => state,
        };
        e.due = now.is_some().then(|| Instant::now() + Duration::from_secs(1));
    }
    *held(&s.setup) = now;
    s.wake.notify_one();
    Ok(())
}

/// A row for a table, with what every row has.
fn add(t: &Tx<'_>, s: &State, table: &str, mut row: Value) -> Res<()> {
    let now = time::now();
    row["ts"] = json!(clickhouse::at(row["ts"].as_str().unwrap_or(&now)));
    (row["host_id"], row["host_name"], row["version"]) = (json!(s.host_id), json!(s.host_name), json!(s.version));
    for (key, most) in [("error", 1024), ("message", 8192)] {
        if let Some(text) = row.get(key).and_then(Value::as_str) {
            row[key] = json!(clip(text, most));
        }
    }
    if let Some(row) = row.as_object_mut() {
        row.retain(|_, v| !v.is_null());
    }
    for key in ["attrs", "labels"] {
        if let Some(map) = row.get(key) {
            row[key] = words(map);
        }
    }
    t.run("INSERT INTO telemetry_outbox (target, row, at) VALUES (?, ?, ?)", [table, &row.to_string(), &now])?;
    // A whole batch of them goes at once.
    if t.last_insert_rowid() % BATCH == 0 {
        let mut e = held(&s.exporter);
        if e.state == State_::Ok {
            e.due = Some(Instant::now());
            s.wake.notify_one();
        }
    }
    Ok(())
}
/// ClickHouse's `Map(String, String)`: everything as text, and what is empty left out.
pub fn words(map: &Value) -> Value {
    let text = |v: &Value| match v {
        Value::Array(_) | Value::Object(_) => v.to_string(),
        v => otlp::text(Some(v)),
    };
    map.as_object().into_iter().flatten().map(|(k, v)| (k.clone(), text(v))).filter(|(_, v)| !v.is_empty()).map(|(k, v)| (k, json!(v))).collect()
}

/// A row with more in it.
pub fn joined(mut about: Value, row: Value) -> Value {
    if let (Some(to), Value::Object(row)) = (about.as_object_mut(), row) {
        to.extend(row);
    }
    about
}
/// What each row about a task says of it: nothing when its profile doesn't have it sent.
fn about(c: &Connection, task: &str) -> Res<Option<Value>> {
    #[derive(Deserialize)]
    struct Row {
        id: String,
        project_id: Option<String>,
        number: i64,
        title: String,
        key: Option<String>,
        name: String,
        telemetry_titles: bool,
    }
    let row = c.row::<Row>(
        "SELECT t.id, t.project_id, t.number, t.title, p.key, f.name, f.telemetry_titles FROM tasks t JOIN profiles f ON f.id = t.profile_id
         LEFT JOIN projects p ON p.id = t.project_id WHERE t.id = ? AND f.telemetry = 1",
        [task],
    )?;
    Ok(row.map(|r| {
        let key = r.key.unwrap_or_default();
        json!({
            "profile": r.name, "project_id": r.project_id.unwrap_or_default(), "task_id": r.id,
            "task_key": if key.is_empty() { String::new() } else { format!("{key}-{}", r.number) },
            "project_key": key, "task_title": if r.telemetry_titles { r.title } else { String::new() },
        })
    }))
}

/// Nothing that is told of goes wrong because telling of it does.
fn quietly(t: &Tx<'_>, f: impl FnOnce(&State) -> Res<()>) {
    let Some(s) = t.telemetry().filter(|s| s.on.load(Ordering::Relaxed)) else { return };
    if let Err(e) = f(s) {
        warn!("telemetry", "keeping a row to send: {e}");
    }
}
/// An event of a task.
pub fn of_task(t: &Tx<'_>, task: &str, row: Value) {
    quietly(t, |s| about(t, task)?.map_or(Ok(()), |about| add(t, s, "events", joined(about, row))));
}
/// An event of a login, for the first profile that has it.
pub fn of_config(t: &Tx<'_>, config: &str, mut row: Value) {
    quietly(t, |s| {
        let sql = "SELECT p.name FROM profiles p WHERE p.telemetry = 1 AND EXISTS (SELECT 1 FROM json_each(p.claude_config_ids) WHERE value = ?)
             ORDER BY p.created_at, p.rowid LIMIT 1";
        let Some(profile) = t.one::<String>(sql, [config])? else { return Ok(()) };
        row["attrs"]["config_id"] = json!(config);
        add(t, s, "events", joined(json!({"profile": profile}), row))
    });
}
pub fn is_on(app: &Inner) -> bool {
    app.telemetry.on.load(Ordering::Relaxed)
}
/// Whether something from then is new to ClickHouse: what is older, `huntaway telemetry backfill` sends.
pub fn began_since(t: &Tx<'_>, at: &str) -> bool {
    get(t, SINCE).is_ok_and(|since| since.is_none_or(|since| at >= since.as_str()))
}
fn emit(app: &Inner, table: &str, row: Value) {
    let done = app.tx(|t| {
        quietly(t, |s| add(t, s, table, row));
        Ok(())
    });
    if let Err(e) = done {
        warn!("telemetry", "keeping a row to send: {e}");
    }
}

/// What an agent said it did, for its run.
pub fn agent_events(app: &Inner, run: &str, rows: Vec<Value>) -> Res<()> {
    if rows.is_empty() || !is_on(app) {
        return Ok(());
    }
    app.tx(|t| {
        let Some(task) = t.one::<String>("SELECT task_id FROM runs WHERE id = ?", [run])? else { return Ok(()) };
        quietly(t, |s| {
            let Some(about) = about(t, &task)? else { return Ok(()) };
            rows.into_iter().try_for_each(|row| add(t, s, "agent_events", joined(joined(about.clone(), json!({"run_id": run})), row)))
        });
        Ok(())
    })
}

/// Whether a run's agent is to send its events here: not when its login sends them somewhere already.
fn asks_agent(app: &Inner, t: &Tx<'_>, task: &str, is_codex: bool, dir: Option<&str>) -> Res<bool> {
    let asks = held(&app.telemetry.setup).as_ref().is_some_and(|s| s.agents);
    if !asks || about(t, task)?.is_none() {
        return Ok(false);
    }
    if !sends_own(&app.config, is_codex, dir) {
        return Ok(true);
    }
    let name = if is_codex { "Codex" } else { "Claude Code" };
    if held(&app.telemetry.told).insert(format!("{name}:{}", dir.unwrap_or_default())) {
        let of = dir.unwrap_or("its default folder");
        info!("telemetry", "{name}'s login in {of} sends its own telemetry, so its runs' events aren't sent here");
    }
    Ok(false)
}
fn sends_own(config: &Config, is_codex: bool, dir: Option<&str>) -> bool {
    if config.own_telemetry_env {
        return true;
    }
    let read = |path: String| std::fs::read_to_string(path).unwrap_or_default();
    let given = dir.and_then(some).map(|d| config.expand(&d));
    if is_codex {
        let dir = given.or_else(|| config.codex_home.clone()).unwrap_or_else(|| format!("{}/.codex", config.home));
        return otlp::codex_sends_own(&read(format!("{dir}/config.toml")));
    }
    let dir = given.or_else(|| config.claude_config_dir.clone()).unwrap_or_else(|| format!("{}/.claude", config.home));
    let all = ["/etc/claude-code/managed-settings.json".into(), "/Library/Application Support/ClaudeCode/managed-settings.json".into()];
    std::iter::once(format!("{dir}/settings.json")).chain(all).any(|path| otlp::claude_sends_own(&read(path)))
}
pub fn claude_env(app: &Inner, t: &Tx<'_>, task: &str, run: &str, dir: Option<&str>) -> Vec<(String, Option<String>)> {
    let asks = asks_agent(app, t, task, false, dir).unwrap_or(false);
    if asks { otlp::claude_env(app.port(), run, &app.identity.run_secret(run)) } else { vec![] }
}
pub fn codex_overrides(app: &Inner, t: &Tx<'_>, task: &str, run: &str, dir: Option<&str>) -> Vec<String> {
    let asks = asks_agent(app, t, task, true, dir).unwrap_or(false);
    if asks { otlp::codex_overrides(app.port(), run, &app.identity.run_secret(run)) } else { vec![] }
}

/// The rows that are being sent: the same ones are sent again under the same name when it isn't known whether they came.
#[derive(Clone, Serialize, Deserialize)]
struct Inflight {
    target: String,
    first: i64,
    last: i64,
    #[serde(default)]
    at: String,
}
fn inflight(c: &Connection) -> Res<Option<Inflight>> {
    Ok(get(c, INFLIGHT)?.and_then(|text| json::from_str(&text).ok()))
}
fn between_ids(c: &Connection, b: &Inflight) -> Res<Vec<String>> {
    c.list("SELECT row FROM telemetry_outbox WHERE target = ? AND id BETWEEN ? AND ? ORDER BY id", (&b.target, b.first, b.last))
}
fn next_batch(app: &Inner) -> Res<Option<(Inflight, Vec<String>)>> {
    #[derive(Deserialize)]
    struct Row {
        id: i64,
        at: String,
    }
    app.tx(|t| {
        if let Some(kept) = inflight(t)? {
            let rows = between_ids(t, &kept)?;
            if !rows.is_empty() {
                return Ok(Some((kept, rows)));
            }
            set(t, INFLIGHT, None)?;
        }
        while let Some(target) = t.one::<String>("SELECT target FROM telemetry_outbox ORDER BY id LIMIT 1", [])? {
            if !TABLES.contains(&target.as_str()) {
                t.run("DELETE FROM telemetry_outbox WHERE target = ?", [&target])?;
                continue;
            }
            let ids: Vec<Row> = t.rows("SELECT id, at FROM telemetry_outbox WHERE target = ? ORDER BY id LIMIT ?", (&target, BATCH))?;
            let (Some(first), Some(last)) = (ids.first(), ids.last()) else { return Ok(None) };
            let batch = Inflight { target, first: first.id, last: last.id, at: first.at.clone() };
            set(t, INFLIGHT, Some(&json!(batch).to_string()))?;
            let rows = between_ids(t, &batch)?;
            return Ok(Some((batch, rows)));
        }
        Ok(None)
    })
}
fn dropped(c: &Connection) -> Res<i64> {
    Ok(get(c, DROPPED)?.and_then(|n| n.parse().ok()).unwrap_or_default())
}
fn add_dropped(t: &Tx<'_>, n: i64) -> Res<()> {
    if n > 0 { set(t, DROPPED, Some(&(dropped(t)? + n).to_string())) } else { Ok(()) }
}
fn done(app: &Inner, b: &Inflight, lost: i64) -> Res<()> {
    app.tx(|t| {
        t.run("DELETE FROM telemetry_outbox WHERE target = ? AND id BETWEEN ? AND ?", (&b.target, b.first, b.last))?;
        add_dropped(t, lost)?;
        set(t, INFLIGHT, None)
    })
}

fn note_error(e: &mut Exporter, why: &str) {
    (e.last_error, e.last_error_at) = (Some(clip(why, 1024)), Some(time::now()));
}
fn failed(app: &Inner, why: &str, of_setup: bool) {
    let mut e = held(&app.telemetry.exporter);
    e.failures += 1;
    let wait = FLUSH.saturating_mul(1 << (e.failures - 1).min(10)).min(MOST_WAIT);
    let wait = if of_setup { SETUP_WAIT } else { wait.mul_f64(rand::random_range(0.5..1.0)) };
    let state = if of_setup { State_::Error } else { State_::Retrying };
    if e.state != state || e.last_error.as_deref() != Some(why) {
        let hint = if of_setup { " (check its address, login and grants, and that `huntaway telemetry init` has run)" } else { "" };
        warn!("telemetry", "sending to ClickHouse failed{hint}: {why}");
    }
    note_error(&mut e, why);
    e.state = state;
    e.next_attempt_at = Some(time::iso(time::now_ms() + i64::try_from(wait.as_millis()).unwrap_or_default()));
    e.due = Some(Instant::now() + wait);
}

/// Sends a batch: whether it is dealt with.
async fn send(app: &Inner, to: &Target, b: &Inflight, rows: Vec<String>) -> Res<bool> {
    let n = i64::try_from(rows.len()).unwrap_or(i64::MAX);
    let settings = [
        ("async_insert", "1".to_owned()),
        ("wait_for_async_insert", "1".into()),
        ("async_insert_deduplicate", "1".into()),
        ("input_format_skip_unknown_fields", "1".into()),
        ("date_time_input_format", "best_effort".into()),
        ("insert_deduplication_token", format!("{}:{}:{}-{}:{}", app.telemetry.host_id, b.target, b.first, b.last, b.at)),
    ];
    let q = Query { rows: Some(rows.join("\n")), settings: settings.to_vec(), ..Query::default() };
    match query(&app.http, to, &format!("INSERT INTO {} FORMAT JSONEachRow", b.target), q).await {
        Ok(_) => {
            done(app, b, 0)?;
            let mut e = held(&app.telemetry.exporter);
            if e.state != State_::Ok {
                info!("telemetry", "sending to ClickHouse at {} works again", to.url);
            }
            (e.sent, e.failures, e.state, e.last_ok_at) = (e.sent + n, 0, State_::Ok, Some(time::now()));
            Ok(true)
        }
        Err(e) if e.is_of_the_rows() => {
            done(app, b, n)?;
            note_error(&mut held(&app.telemetry.exporter), &format!("ClickHouse couldn't read {n} {} rows, which were dropped: {}", b.target, e.why));
            Ok(true)
        }
        Err(e) => {
            failed(app, &e.why, e.is_of_the_setup());
            Ok(false)
        }
    }
}

fn size(c: &Connection) -> Res<(i64, i64)> {
    #[derive(Deserialize)]
    struct Size {
        n: i64,
        bytes: i64,
    }
    let size = c.row::<Size>("SELECT COUNT(*) AS n, COALESCE(SUM(LENGTH(row)), 0) AS bytes FROM telemetry_outbox", [])?;
    Ok(size.map_or((0, 0), |s| (s.n, s.bytes)))
}
/// Lets the oldest rows go when too many wait.
fn cap(app: &Inner, most_rows: i64, most_bytes: i64) -> Res<()> {
    app.tx(|t| {
        let (n, bytes) = size(t)?;
        if n <= most_rows && bytes <= most_bytes {
            return Ok(());
        }
        let by_bytes = if bytes > most_bytes { n - n * (most_bytes / 10 * 9) / bytes } else { 0 };
        let over = (n - most_rows / 10 * 9).max(by_bytes).max(1);
        let Some(cut) = t.one::<i64>("SELECT id FROM telemetry_outbox ORDER BY id LIMIT 1 OFFSET ?", [over - 1])? else { return Ok(()) };
        let gone = i64::try_from(t.run("DELETE FROM telemetry_outbox WHERE id <= ?", [cut])?).unwrap_or_default();
        if inflight(t)?.is_some_and(|kept| kept.first <= cut) {
            set(t, INFLIGHT, None)?;
        }
        add_dropped(t, gone)?;
        warn!("telemetry", "the outbox was over its limit ({n} rows, {} MB), so its oldest {gone} rows were dropped", bytes / 1_000_000);
        Ok(())
    })
}

async fn send_all(app: &Inner) -> Res<()> {
    cap(app, MOST_ROWS, MOST_BYTES)?;
    for _ in 0..100 {
        let Some(to) = held(&app.telemetry.setup).as_ref().map(|s| s.target.clone()) else { return Ok(()) };
        let Some((batch, rows)) = next_batch(app)? else { break };
        if !send(app, &to, &batch, rows).await? {
            return Ok(());
        }
    }
    {
        let mut e = held(&app.telemetry.exporter);
        (e.state, e.failures, e.next_attempt_at, e.due) = (State_::Ok, 0, None, Some(Instant::now() + FLUSH));
    }
    app.tx(|t| {
        let n = dropped(t)?;
        if n > 0 {
            set(t, DROPPED, None)?;
            quietly(t, |s| add(t, s, "events", json!({"event": "telemetry_dropped", "attrs": {"rows": n}})));
        }
        Ok(())
    })
}
pub async fn flush(app: &Inner) {
    let _one = app.telemetry.sending.lock().await;
    if let Err(e) = send_all(app).await {
        failed(app, &e.text(), false);
    }
}

/// A line of the log, for the `logs` table: at most so many a second, and none about a task that isn't sent.
pub fn log_line(app: &Inner, line: &log::Line) {
    let wanted = match held(&app.telemetry.setup).as_ref().map(|s| s.logs) {
        Some(Logs::Info) => true,
        Some(Logs::Warn) => line.level != "info",
        _ => false,
    };
    if !wanted || line.module == "telemetry" {
        return;
    }
    let left = {
        let (mut s, now) = (held(&app.telemetry.second), time::now_ms() / 1000);
        let left = if s.at == now { 0 } else { std::mem::replace(&mut *s, Second { at: now, ..Second::default() }).left };
        if s.taken >= LOG_LINES {
            s.left += 1;
            return;
        }
        s.taken += 1;
        left
    };
    if left > 0 {
        let message = format!("{left} log lines weren't sent: more than {LOG_LINES} a second");
        emit(app, "logs", json!({"level": "warn", "module": "telemetry", "message": message}));
    }
    let id = |of: &str| {
        let after = line.text.split(of).skip(1).filter_map(|rest| rest.strip_prefix(['=', ' '])?.get(..36));
        after
            .into_iter()
            .find(|id| id.len() == 36 && id.bytes().enumerate().all(|(i, b)| if [8, 13, 18, 23].contains(&i) { b == b'-' } else { b.is_ascii_hexdigit() }))
    };
    let (task, run) = (id("task").unwrap_or_default(), id("run").unwrap_or_default());
    if !task.is_empty() && !app.read(|t| about(t, task)).is_ok_and(|a| a.is_some()) {
        return;
    }
    emit(app, "logs", json!({"ts": line.at, "level": line.level, "module": line.module, "message": line.text, "task_id": task, "run_id": run}));
}

#[expect(clippy::cast_precision_loss, reason = "counts and sizes, for a chart")]
fn sample(app: &Inner) -> Res<()> {
    let late = app.telemetry.lag.minute();
    if !is_on(app) {
        return Ok(());
    }
    app.tx(|t| {
        let mut rows: Vec<(&str, f64)> = vec![];
        if let Some([p50, p99, max]) = late {
            rows.extend([("event_loop_delay_p50_ms", p50), ("event_loop_delay_p99_ms", p99), ("event_loop_delay_max_ms", max)]);
        }
        rows.extend(memory().map(|bytes| ("rss_bytes", bytes as f64)));
        rows.push(("runs_running", t.count("SELECT COUNT(*) FROM runs WHERE status != 'exited'", [])? as f64));
        rows.push(("tasks_needing_attention", t.count("SELECT COUNT(*) FROM tasks WHERE status = 'needs_attention'", [])? as f64));
        rows.push(("telemetry_outbox_rows", size(t)?.0 as f64));
        for (name, value) in rows {
            quietly(t, |s| add(t, s, "metrics", json!({"name": name, "value": (value * 1000.0).round() / 1000.0, "labels": {}})));
        }
        Ok(())
    })
}
/// How much memory this server has, where the system says it in a file.
fn memory() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
    line.trim().trim_end_matches("kB").trim().parse::<u64>().ok().map(|kb| kb * 1024)
}

/// Sends what waits, for as long as this server runs.
pub async fn exporting(app: App) -> Res<()> {
    let mut lines = log::follow();
    reload(&app)?;
    let started = json!({"boot_id": app.events.boot, "build_id": app.config.commit, "platform": app.config.platform});
    emit(&app, "events", json!({"event": "server_start", "attrs": started}));
    let mut minute = tokio::time::interval_at(Instant::now() + SAMPLE, SAMPLE);
    loop {
        let due = held(&app.telemetry.exporter).due;
        let sleep = async {
            match due {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = sleep => flush(&app).await,
            () = app.telemetry.wake.notified() => {}
            Some(line) = lines.recv() => log_line(&app, &line),
            _ = minute.tick() => sample(&app)?,
        }
    }
}

pub fn status(app: &Inner) -> Res<TelemetryStatus> {
    #[derive(Deserialize)]
    struct Queued {
        target: String,
        n: i64,
    }
    let now = held(&app.telemetry.setup).clone();
    app.read(|c| {
        let mut queued: BTreeMap<String, i64> = TABLES.iter().map(|t| ((*t).to_owned(), 0)).collect();
        for q in c.rows::<Queued>("SELECT target, COUNT(*) AS n FROM telemetry_outbox GROUP BY target", [])? {
            queued.insert(q.target, q.n);
        }
        let flag = |url: &String| split(url).ok().map(|p| [Some(p.url), p.database].into_iter().flatten().collect::<Vec<_>>().join("/"));
        let e = held(&app.telemetry.exporter);
        Ok(TelemetryStatus {
            url: get(c, URL)?,
            database: get(c, DATABASE)?.unwrap_or_else(|| "huntaway".into()),
            user: get(c, USER)?,
            has_password: get(c, PASSWORD)?.is_some(),
            logs: get(c, LOGS)?.and_then(|l| Logs::read(&l)).unwrap_or(Logs::Warn),
            agents: get(c, AGENTS)?.as_deref() != Some("false"),
            flag_url: app.config.telemetry_url.as_ref().and_then(flag),
            from: now.as_ref().map(|n| n.from),
            state: if now.is_none() { State_::Off } else { e.state },
            queued,
            sent: e.sent,
            dropped: dropped(c)?,
            last_ok_at: e.last_ok_at.clone(),
            last_error: e.last_error.clone(),
            last_error_at: e.last_error_at.clone(),
            next_attempt_at: e.next_attempt_at.clone(),
        })
    })
}

pub fn is_name(database: &str) -> bool {
    !database.is_empty() && !database.starts_with(|c: char| c.is_ascii_digit()) && database.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}
fn given(text: Option<&str>) -> Option<String> {
    text.and_then(some)
}

pub fn update(app: &Inner, patch: &TelemetryPatch) -> Res<TelemetryStatus> {
    let mut sets: Vec<(&str, Option<String>)> = vec![];
    if let Some(url) = &patch.url {
        let url = given(url.as_deref()).map(|url| split(&url).map_err(|why| invalid("url", why))).transpose()?;
        if let Some(parts) = &url {
            if !parts.user.is_empty() || !parts.password.is_empty() {
                return Err(invalid("url", "give the user and password in their own fields, not in the URL"));
            }
            if parts.database.is_some() {
                return Err(invalid("url", "give the database in its own field, not in the URL's path"));
            }
        }
        sets.push((URL, url.map(|p| p.url)));
    }
    if let Some(database) = &patch.database {
        let database = given(database.as_deref());
        if database.as_deref().is_some_and(|d| !is_name(d)) {
            return Err(invalid("database", "database must be a ClickHouse database name (letters, digits and _)"));
        }
        sets.push((DATABASE, database));
    }
    if let Some(user) = &patch.user {
        sets.push((USER, given(user.as_deref())));
    }
    if let Some(password) = &patch.password {
        sets.push((PASSWORD, password.clone().filter(|p| !p.is_empty())));
    }
    if let Some(logs) = patch.logs {
        sets.push((LOGS, (logs != Logs::Warn).then(|| logs.to_string())));
    }
    if let Some(agents) = patch.agents {
        sets.push((AGENTS, (!agents).then(|| "false".into())));
    }
    app.tx(|t| {
        let was_on = setup(t, &app.config)?.is_some();
        for (key, value) in &sets {
            set_as_is(t, key, value.as_deref())?;
        }
        if was_on && setup(t, &app.config)?.is_none() {
            t.run("DELETE FROM telemetry_outbox", [])?;
            set(t, INFLIGHT, None)?;
            set(t, DROPPED, None)?;
        }
        Ok(())
    })?;
    reload(app)?;
    status(app)
}

/// What to do about a table or a database that isn't there.
pub fn hint(e: &Failed) -> &'static str {
    match e.code {
        Some(60) => " (the tables aren't there: run `huntaway telemetry init` with an admin login)",
        Some(81) => " (the database isn't there: run `huntaway telemetry init` with an admin login)",
        _ => "",
    }
}

/// Whether rows would be taken, with settings that may not be saved yet.
pub async fn test(app: &Inner, patch: &TelemetryPatch) -> Res<TelemetryTestResult> {
    let (saved, password) = app.read(|c| Ok((setup(c, &app.config)?, get(c, PASSWORD)?)))?;
    let field = |f: &Option<Option<String>>| f.clone().flatten();
    let target = match given(field(&patch.url).as_deref()) {
        None => saved.map(|s| s.target),
        Some(url) => {
            let parts = split(&url).map_err(|why| invalid("url", why))?;
            Some(Target {
                url: parts.url,
                database: given(field(&patch.database).as_deref()).or(parts.database).unwrap_or_else(|| "huntaway".into()),
                user: field(&patch.user).map_or(parts.user, |u| u.trim().to_owned()),
                password: field(&patch.password).or(password).unwrap_or(parts.password),
            })
        }
    };
    let Some(target) = target else { return Ok(TelemetryTestResult { ok: false, error: Some("no ClickHouse address is set".into()) }) };
    let q = Query { rows: Some(String::new()), limit: Some(Duration::from_secs(10)), ..Query::default() };
    let error = query(&app.http, &target, "INSERT INTO events FORMAT JSONEachRow", q).await.err();
    Ok(TelemetryTestResult { ok: error.is_none(), error: error.map(|e| format!("{}{}", e.why, hint(&e))) })
}

/// How long something took, for its row.
pub fn since(from: &str, to: &str) -> i64 {
    between(from, to)
}

#[cfg(test)]
mod tests;

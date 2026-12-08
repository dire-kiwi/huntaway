//! Telemetry to ClickHouse (apps/server/src/platform/Telemetry.ts; docs/plan/06-server.md, As built in 6.9). Off unless
//! the host is given a ClickHouse (its settings, or `--telemetry-url`), and then only for the profiles that opt in
//! (`profiles.telemetry`).
//!
//! The rest of the server calls [`Telemetry::emit`] (or `task_event`, `run_event`, `profile_event`), which adds a row
//! for one of the tables in [`schema`] to the outbox in the database, `telemetry_outbox`. Every [`FLUSH`] (or once
//! [`BATCH_ROWS`] are waiting) the oldest rows of a table are sent as one `INSERT … FORMAT JSONEachRow` over
//! ClickHouse's HTTP interface. A restart loses nothing.
//!
//! Retries don't count rows twice: the batch being sent (its table and first and last outbox ids) is kept in the
//! `telemetry_inflight` setting before it's sent, and sent again exactly as it was, with the same
//! `insert_deduplication_token`, until ClickHouse takes it. Failures back off from FLUSH to [`MAX_BACKOFF`]; one
//! that's how ClickHouse or its login is set up waits [`SETUP_RETRY`]. Rows ClickHouse can't read are dropped, as are
//! the oldest past the outbox's limits, counted in a `telemetry_dropped` event once sending works again. Nothing here
//! fails its caller.
//!
//! The logs tee: the server's log lines at or above the host's `telemetry_logs` level go to `logs`, at most
//! [`LOG_LINES_PER_SECOND`]; the exporter's own (module `telemetry`) never do. A line that names a task goes only if
//! the task's profile sends. **Call nothing here inside a `Db::tx`**: rows are written in transactions of their own.

pub mod backfill;
pub mod clickhouse;
pub mod otlp;
pub mod schema;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::telemetry::{
    TelemetryLogs, TelemetryPatch, TelemetryState, TelemetryStatus, TelemetryStatusFrom,
    TelemetryTestResult,
};
use huntaway_store::rows::telemetry::{self as repo, keys};
use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::Notify;

use crate::config::ServerConfig;
use crate::db::Db;
use crate::identity::Identity;
use crate::lag::Lag;
use crate::secrets::Redacted;
use clickhouse::{
    ClickHouseError, QueryOptions, Target, bad_rows, ch_time, setup_error, split_url,
};

pub const FLUSH: Duration = Duration::from_secs(10);
pub const BATCH_ROWS: i64 = 1000;
pub const MAX_BACKOFF: Duration = Duration::from_secs(5 * 60);
pub const SETUP_RETRY: Duration = Duration::from_secs(30 * 60);
pub const SAMPLE: Duration = Duration::from_secs(60);
pub const LOG_LINES_PER_SECOND: u32 = 100;

/// The outbox's limits: past either, the oldest rows go, down to 90%.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub rows: i64,
    pub bytes: i64,
}

pub const LIMITS: Limits = Limits {
    rows: 200_000,
    bytes: 100 * 1024 * 1024,
};
const ERROR_CHARS: usize = 1024;
const LOG_CHARS: usize = 8192;

/// A row, as the TypeScript's `Record<string, unknown>`: written in its keys' order.
pub type Row = Map<String, Value>;

/// A row from a `json!` object (anything else is an empty row).
pub fn row(v: Value) -> Row {
    match v {
        Value::Object(o) => o,
        _ => Row::new(),
    }
}

/// A number as JSON.stringify writes it: an integer without a fraction.
pub fn js_num(n: f64) -> Value {
    if n.is_finite() && n.fract() == 0.0 && n.abs() < 9.0e15 {
        json!(n as i64)
    } else if n.is_finite() {
        json!(n)
    } else {
        Value::Null
    }
}

/// A number as a JavaScript template writes it.
pub fn js_string(n: f64) -> String {
    match js_num(n) {
        Value::Null => {
            if n.is_nan() {
                "NaN".into()
            } else if n > 0.0 {
                "Infinity".into()
            } else {
                "-Infinity".into()
            }
        }
        v => v.to_string(),
    }
}

/// A Map column's value: its values as strings, without empty ones (`stringMap`).
pub fn string_map(v: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(o) = v.as_object() else { return out };
    for (k, x) in o {
        let text = match x {
            Value::Null => continue,
            Value::String(s) if s.is_empty() => continue,
            Value::String(s) => s.clone(),
            Value::Object(_) | Value::Array(_) => x.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => match n.as_f64() {
                Some(f) if !n.is_i64() && !n.is_u64() => js_string(f),
                _ => n.to_string(),
            },
        };
        out.insert(k.clone(), Value::String(text));
    }
    out
}

/// The milliseconds from one ISO time to another; 0 when either can't be read or the second isn't later.
pub fn elapsed_ms(from: &str, to: &str) -> i64 {
    match (clickhouse::parse_iso(from), clickhouse::parse_iso(to)) {
        (Some(a), Some(b)) => (b - a).num_milliseconds().max(0),
        _ => 0,
    }
}

fn iso(t: DateTime<Utc>) -> String {
    huntaway_store::columns::timestamp(t)
}

static TASK_IN_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\btask[= ]([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\b")
        .unwrap()
});
static RUN_IN_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\brun[= ]([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\b")
        .unwrap()
});

/// Where telemetry goes and what goes.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub target: Target,
    pub logs: TelemetryLogs,
    pub agents: bool,
    pub from: TelemetryStatusFrom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Inflight {
    target: String,
    first: i64,
    last: i64,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    at: Option<String>,
}

fn log_level_of(v: Option<&str>) -> TelemetryLogs {
    v.and_then(TelemetryLogs::parse)
        .unwrap_or(TelemetryLogs::Warn)
}

/// `--telemetry-url`'s ClickHouse without its login.
fn safe_flag_url(u: &str) -> Option<String> {
    let x = split_url(u).ok()?;
    Some(match x.database {
        None => x.url,
        Some(d) => format!("{}/{d}", x.url),
    })
}

#[derive(Debug, Clone)]
struct Exporter {
    state: TelemetryState,
    last_ok_at: Option<String>,
    last_error: Option<String>,
    last_error_at: Option<String>,
    next_attempt_at: Option<String>,
    sent: i64,
    failures: u32,
    added: i64,
    /// What the loop waits before it sends next: None while there's nowhere to send.
    delay: Option<Duration>,
    log_second: i64,
    log_taken: u32,
    log_left: u32,
}

/// A log line's level, as the tee takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    fn as_str(self) -> &'static str {
        match self {
            LogLevel::Info => "info",
            LogLevel::Warn => "warn",
            LogLevel::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Wake {
    Now,
    Again,
}

/// What the host is (`Identity`, `ServerConfig`) as telemetry needs it.
#[derive(Clone)]
pub struct Host {
    pub identity: Identity,
    pub version: String,
    pub commit: Option<String>,
    pub telemetry_url: Option<String>,
    pub own_telemetry_env: bool,
    pub home: PathBuf,
    pub claude_config_dir: Option<PathBuf>,
    pub codex_home: Option<PathBuf>,
    pub platform: String,
}

impl Host {
    pub fn of(config: &ServerConfig, identity: &Identity) -> Host {
        Host {
            identity: identity.clone(),
            version: config.version.clone(),
            commit: config.commit.clone(),
            telemetry_url: config.telemetry_url.clone(),
            own_telemetry_env: config.own_telemetry_env,
            home: config.home.clone(),
            claude_config_dir: config.claude_config_dir.clone(),
            codex_home: config.codex_home.clone(),
            platform: config.platform.clone(),
        }
    }
}

type Now = Box<dyn Fn() -> DateTime<Utc> + Send + Sync>;

pub struct Telemetry {
    db: Arc<Db>,
    host: Host,
    limits: Limits,
    lag: Option<Arc<Lag>>,
    http: reqwest::Client,
    /// The port runs reach the receiver on (the internal URL's), once the server listens.
    port: AtomicU16,
    cfg: Mutex<Option<Config>>,
    ex: Mutex<Exporter>,
    wake: Mutex<Option<Wake>>,
    woken: Notify,
    log_queue: Mutex<Vec<(LogLevel, String, String)>>,
    sending: tokio::sync::Mutex<()>,
    told: Mutex<HashSet<String>>,
    now: Now,
}

fn quietly<A>(r: Result<A, huntaway_store::Error>) -> Option<A> {
    r.ok()
}

impl Telemetry {
    pub fn new(db: Arc<Db>, host: Host, lag: Option<Arc<Lag>>) -> Arc<Telemetry> {
        Telemetry::with(db, host, lag, LIMITS, Box::new(Utc::now))
    }

    /// With other limits and clock (tests).
    pub fn with(
        db: Arc<Db>,
        host: Host,
        lag: Option<Arc<Lag>>,
        limits: Limits,
        now: Now,
    ) -> Arc<Telemetry> {
        let t = Arc::new(Telemetry {
            db,
            host,
            limits,
            lag,
            http: reqwest::Client::new(),
            port: AtomicU16::new(0),
            cfg: Mutex::new(None),
            ex: Mutex::new(Exporter {
                state: TelemetryState::Off,
                last_ok_at: None,
                last_error: None,
                last_error_at: None,
                next_attempt_at: None,
                sent: 0,
                failures: 0,
                added: 0,
                delay: None,
                log_second: 0,
                log_taken: 0,
                log_left: 0,
            }),
            wake: Mutex::new(None),
            woken: Notify::new(),
            log_queue: Mutex::new(vec![]),
            sending: tokio::sync::Mutex::new(()),
            told: Mutex::new(HashSet::new()),
            now,
        });
        t.reload();
        t
    }

    pub fn set_port(&self, port: u16) {
        self.port.store(port, Ordering::Relaxed);
    }

    fn now_iso(&self) -> String {
        iso((self.now)())
    }

    fn ex(&self) -> std::sync::MutexGuard<'_, Exporter> {
        self.ex.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn cfg(&self) -> Option<Config> {
        self.cfg.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn offer(&self, w: Wake) {
        *self.wake.lock().unwrap_or_else(|e| e.into_inner()) = Some(w);
        self.woken.notify_one();
    }

    async fn take_wake(&self) -> Wake {
        loop {
            let notified = self.woken.notified();
            if let Some(w) = self.wake.lock().unwrap_or_else(|e| e.into_inner()).take() {
                return w;
            }
            notified.await;
        }
    }

    fn setting(&self, key: &str) -> Option<String> {
        self.db.read(|c| repo::setting(c, key)).ok().flatten()
    }

    fn set_setting(&self, key: &str, value: Option<&str>) {
        let _ = self
            .db
            .tx::<_, huntaway_store::Error>(|tx| repo::set_setting(tx, key, value));
    }

    // ---- the config ----

    fn read_config(&self) -> Option<Config> {
        let logs = log_level_of(self.setting(keys::LOGS).as_deref());
        let agents = self.setting(keys::AGENTS).as_deref() != Some("false");
        if let Some(url) = self.setting(keys::URL).filter(|u| !u.trim().is_empty()) {
            let database = self
                .setting(keys::DATABASE)
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| "huntaway".into());
            return Some(Config {
                target: Target {
                    url,
                    database,
                    user: self.setting(keys::USER).unwrap_or_default(),
                    password: Redacted::new(
                        "telemetry password",
                        self.setting(keys::PASSWORD).unwrap_or_default(),
                    ),
                },
                logs,
                agents,
                from: TelemetryStatusFrom::Settings,
            });
        }
        let flag = self
            .host
            .telemetry_url
            .as_deref()
            .unwrap_or_default()
            .trim();
        if flag.is_empty() {
            return None;
        }
        let u = split_url(flag).ok()?;
        Some(Config {
            target: Target {
                url: u.url,
                database: u.database.unwrap_or_else(|| "huntaway".into()),
                user: u.user,
                password: Redacted::new("telemetry password", u.password),
            },
            logs,
            agents,
            from: TelemetryStatusFrom::Flag,
        })
    }

    /// Reads the config again (it was changed), and starts or stops sending.
    fn reload(&self) {
        let cfg = self.read_config();
        let on = cfg.is_some();
        *self.cfg.lock().unwrap_or_else(|e| e.into_inner()) = cfg;
        {
            let mut e = self.ex();
            e.failures = 0;
            e.next_attempt_at = None;
            e.state = if !on {
                TelemetryState::Off
            } else if matches!(e.state, TelemetryState::Off | TelemetryState::Error) {
                TelemetryState::Ok
            } else {
                e.state
            };
            e.delay = on.then_some(Duration::from_secs(1));
        }
        if on && self.setting(keys::SINCE).is_none() {
            let now = self.now_iso();
            self.set_setting(keys::SINCE, Some(&now));
        }
        self.offer(Wake::Again);
    }

    // ---- rows ----

    fn full(&self, mut full: Row) -> (Row, String) {
        let at = self.now_iso();
        let ts = full
            .get("ts")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| at.clone());
        full.insert("ts".into(), json!(ch_time(&ts)));
        full.insert("host_id".into(), json!(self.host.identity.host_id));
        full.insert("host_name".into(), json!(self.host.identity.host_name));
        full.insert("version".into(), json!(self.host.version));
        for (k, max) in [("error", ERROR_CHARS), ("message", LOG_CHARS)] {
            if let Some(Value::String(v)) = full.get(k)
                && v.encode_utf16().count() > max
            {
                let cut = utf16_prefix(v, max);
                full.insert(k.into(), json!(cut));
            }
        }
        for k in ["attrs", "labels"] {
            if let Some(v) = full.get(k) {
                let m = string_map(v);
                full.insert(k.into(), Value::Object(m));
            }
        }
        (full, at)
    }

    fn added(&self, n: i64) {
        let now = {
            let mut e = self.ex();
            e.added += n;
            if e.added >= BATCH_ROWS && e.state == TelemetryState::Ok {
                e.added = 0;
                true
            } else {
                false
            }
        };
        if now {
            self.offer(Wake::Now);
        }
    }

    fn add(&self, table: &str, r: Row) {
        let (full, at) = self.full(r);
        let text = Value::Object(full).to_string();
        if quietly(self.db.tx(|tx| repo::add(tx, table, &text, &at))).is_some() {
            self.added(1);
        }
    }

    /// Whether a row may be written from here: telemetry is on, and this isn't inside a transaction (whose writer it
    /// would wait for: a caller in one uses `tx.after_commit`).
    fn writable(&self) -> bool {
        if crate::db::in_tx() {
            tracing::warn!(
                module = "telemetry",
                "a row was sent inside a transaction, and dropped"
            );
            return false;
        }
        self.on()
    }

    /// Whether rows go anywhere: callers can skip working out a row when they don't.
    pub fn on(&self) -> bool {
        self.cfg.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    /// A host's row for `table` (nothing when telemetry is off). A row about a task goes through `task_event`.
    pub fn emit(&self, table: &str, r: Row) {
        if self.writable() {
            self.add(table, r);
        }
    }

    fn task_row(&self, task: &str, r: Row) -> Option<Row> {
        let ctx = self.db.read(|c| repo::task_context(c, task)).ok()??;
        let mut out = row(json!({
            "profile": ctx.profile, "project_id": ctx.project_id, "project_key": ctx.project_key,
            "task_id": ctx.task_id, "task_key": ctx.task_key, "task_title": ctx.task_title,
        }));
        for (k, v) in r {
            out.insert(k, v);
        }
        Some(out)
    }

    /// A task's row (the `events` table's), with its task's columns, if its profile sends.
    pub fn task_event(&self, task: &str, r: Row) {
        self.task_event_in(task, r, "events");
    }

    pub fn task_event_in(&self, task: &str, r: Row, table: &str) {
        if !self.writable() {
            return;
        }
        if let Some(full) = self.task_row(task, r) {
            self.add(table, full);
        }
    }

    /// A run's row: its task's, with `run_id`.
    pub fn run_event(&self, run: &str, r: Row) {
        if !self.writable() {
            return;
        }
        let Some(task) = self.db.read(|c| repo::run_task(c, run)).ok().flatten() else {
            return;
        };
        let mut full = row(json!({ "run_id": run }));
        for (k, v) in r {
            full.insert(k, v);
        }
        self.task_event(&task, full);
    }

    /// A row about a profile that isn't a task's (an automation's run), if the profile sends.
    pub fn profile_event(&self, profile: &str, r: Row) {
        if !self.writable() {
            return;
        }
        let Some((name, _, _)) = self.db.read(|c| repo::profile(c, profile)).ok().flatten() else {
            return;
        };
        let mut full = row(json!({ "profile": name }));
        for (k, v) in r {
            full.insert(k, v);
        }
        self.add("events", full);
    }

    /// A config's row (a window restart): with the first profile that sends and has it.
    pub fn config_event(&self, config: &str, r: Row) {
        if !self.writable() {
            return;
        }
        let Some(profile) = self
            .db
            .read(|c| repo::profile_with_config(c, config))
            .ok()
            .flatten()
        else {
            return;
        };
        let Some((name, _, _)) = self.db.read(|c| repo::profile(c, &profile)).ok().flatten() else {
            return;
        };
        let mut attrs = string_map(r.get("attrs").unwrap_or(&Value::Null));
        attrs.insert("config_id".into(), json!(config));
        let mut full = row(json!({ "profile": name }));
        for (k, v) in r {
            full.insert(k, v);
        }
        full.insert("attrs".into(), Value::Object(attrs));
        self.add("events", full);
    }

    /// Whether something that began at `at`, and is sent when it ends, is the server's to send: it began once the host
    /// had started sending. One that began before is backfill's, so neither sends it twice.
    pub fn began_since(&self, at: &str) -> bool {
        if !self.on() {
            return false;
        }
        match self.setting(keys::SINCE) {
            None => true,
            Some(since) => at >= since.as_str(),
        }
    }

    // ---- the agents' own events ----

    /// Whether the login a run uses already exports telemetry of its own: then the run gets none of ours.
    fn own_telemetry(&self, codex: bool, config_dir: Option<&str>) -> bool {
        if self.host.own_telemetry_env {
            return true;
        }
        let home = &self.host.home;
        let expand = |p: &str| -> PathBuf {
            if p == "~" {
                home.clone()
            } else if let Some(rest) = p.strip_prefix("~/") {
                home.join(rest)
            } else {
                PathBuf::from(p)
            }
        };
        let given = config_dir
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(expand);
        let read = |p: &Path| crate::files::read_text(p).ok();
        if codex {
            let dir = given
                .or_else(|| self.host.codex_home.clone())
                .unwrap_or_else(|| home.join(".codex"));
            return read(&dir.join("config.toml")).is_some_and(|t| otlp::codex_toml_sends_own(&t));
        }
        let dir = given
            .or_else(|| self.host.claude_config_dir.clone())
            .unwrap_or_else(|| home.join(".claude"));
        [
            dir.join("settings.json"),
            PathBuf::from("/etc/claude-code/managed-settings.json"),
            PathBuf::from("/Library/Application Support/ClaudeCode/managed-settings.json"),
        ]
        .iter()
        .any(|f| read(f).is_some_and(|t| otlp::claude_settings_send_own(&t)))
    }

    /// Whether a run of `task` sends its agent's events here: its profile sends, and its login doesn't send elsewhere.
    fn sends(&self, task: &str, codex: bool, config_dir: Option<&str>) -> bool {
        match self.cfg() {
            Some(c) if c.agents => {}
            _ => return false,
        }
        if self
            .db
            .read(|c| repo::task_context(c, task))
            .ok()
            .flatten()
            .is_none()
        {
            return false;
        }
        if !self.own_telemetry(codex, config_dir) {
            return true;
        }
        let key = format!(
            "{}:{}",
            if codex { "codex" } else { "claude" },
            config_dir.unwrap_or_default()
        );
        if self
            .told
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key)
        {
            tracing::info!(
                module = "telemetry",
                "{}'s login in {} sends its own telemetry, so its runs' events aren't sent here",
                if codex { "Codex" } else { "Claude Code" },
                config_dir.unwrap_or("its default folder")
            );
        }
        false
    }

    fn run_url(&self, run: &str) -> String {
        otlp::logs_url(
            &format!("http://127.0.0.1:{}", self.port.load(Ordering::Relaxed)),
            run,
        )
    }

    /// The variables a Claude run gets to send its agent's own events here (none when it doesn't).
    pub fn claude_env(
        &self,
        task: &str,
        run: &str,
        config_dir: Option<&str>,
    ) -> Vec<(String, String)> {
        if !self.sends(task, false, config_dir) {
            return vec![];
        }
        otlp::claude_env(&self.run_url(run), &self.host.identity.run_secret(run))
    }

    /// The `-c` overrides a Codex run's app-server gets (none when it doesn't).
    pub fn codex_overrides(&self, task: &str, run: &str, config_dir: Option<&str>) -> Vec<String> {
        if !self.sends(task, true, config_dir) {
            return vec![];
        }
        otlp::codex_overrides(&self.run_url(run), &self.host.identity.run_secret(run))
    }

    /// The rows of a run's agent's OTLP request (the receiver's), in one transaction.
    pub fn agent_events(&self, run: &str, rows: Vec<Row>) {
        if rows.is_empty() || !self.writable() {
            return;
        }
        let Some(task) = self.db.read(|c| repo::run_task(c, run)).ok().flatten() else {
            return;
        };
        let mut texts = vec![];
        for r in rows {
            let mut with_run = row(json!({ "run_id": run }));
            for (k, v) in r {
                with_run.insert(k, v);
            }
            if let Some(full) = self.task_row(&task, with_run) {
                let (full, at) = self.full(full);
                texts.push((Value::Object(full).to_string(), at));
            }
        }
        let n = texts.len() as i64;
        let done = self.db.tx::<_, huntaway_store::Error>(|tx| {
            for (text, at) in &texts {
                repo::add(tx, "agent_events", text, at)?;
            }
            Ok(())
        });
        if done.is_ok() {
            self.added(n);
        }
    }

    // ---- sending ----

    fn inflight(&self) -> Option<Inflight> {
        self.setting(keys::INFLIGHT)
            .and_then(|v| serde_json::from_str(&v).ok())
    }

    fn note_error(&self, message: &str) {
        let at = self.now_iso();
        let mut e = self.ex();
        e.last_error = Some(utf16_prefix(message, ERROR_CHARS));
        e.last_error_at = Some(at);
    }

    fn add_dropped(&self, n: i64) {
        if n <= 0 {
            return;
        }
        let was: i64 = self
            .setting(keys::DROPPED)
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        self.set_setting(keys::DROPPED, Some(&(was + n).to_string()));
    }

    /// A send (or reading the outbox) failed: back off, or wait long for a setup error.
    fn failed(&self, error: Result<&ClickHouseError, &str>) {
        let setup = matches!(error, Ok(e) if setup_error(e));
        let message = match error {
            Ok(e) => e.reason.clone(),
            Err(s) => s.to_string(),
        };
        let (before_state, before_error, failures) = {
            let e = self.ex();
            (e.state, e.last_error.clone(), e.failures + 1)
        };
        let backoff = (MAX_BACKOFF.as_millis() as f64)
            .min(FLUSH.as_millis() as f64 * 2f64.powi(failures as i32 - 1));
        let delay = if setup {
            SETUP_RETRY
        } else {
            Duration::from_millis((backoff * (0.5 + jitter() / 2.0)).round() as u64)
        };
        let state = if setup {
            TelemetryState::Error
        } else {
            TelemetryState::Retrying
        };
        if before_state != state || Some(&message) != before_error.as_ref() {
            tracing::warn!(
                module = "telemetry",
                "sending to ClickHouse failed{}: {message}",
                if setup {
                    " (check its address, login and grants, and that `huntaway telemetry init` has run)"
                } else {
                    ""
                }
            );
        }
        self.note_error(&message);
        let next = iso((self.now)() + chrono::Duration::from_std(delay).unwrap_or_default());
        let mut e = self.ex();
        e.failures = failures;
        e.state = state;
        e.next_attempt_at = Some(next);
        e.delay = Some(delay);
    }

    /// Batch `b` is done with: its rows go, and it's no longer in flight.
    fn done(&self, b: &Inflight) {
        let _ = self.db.tx::<_, huntaway_store::Error>(|tx| {
            repo::delete_between(tx, &b.target, b.first, b.last)?;
            repo::set_setting(tx, keys::INFLIGHT, None)
        });
    }

    /// The batch to send: the one in flight, else the oldest rows of the table whose row is oldest.
    fn next_batch(
        &self,
    ) -> Result<Option<(Inflight, Vec<repo::OutboxRow>)>, huntaway_store::Error> {
        if let Some(kept) = self.inflight() {
            let rows = self
                .db
                .read(|c| repo::rows_between(c, &kept.target, kept.first, kept.last))?;
            if !rows.is_empty() {
                return Ok(Some((kept, rows)));
            }
            self.set_setting(keys::INFLIGHT, None);
        }
        loop {
            let Some(oldest) = self.db.read(repo::oldest_target)? else {
                return Ok(None);
            };
            // From a newer build that has a table this one doesn't know: it can't be sent from here.
            if !schema::is_table(&oldest) {
                self.db.tx(|tx| repo::delete_target(tx, &oldest))?;
                continue;
            }
            let rows = self.db.read(|c| repo::rows_of(c, &oldest, BATCH_ROWS))?;
            let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
                return Ok(None);
            };
            let batch = Inflight {
                target: oldest.clone(),
                first: first.id,
                last: last.id,
                at: Some(first.at.clone()),
            };
            self.set_setting(
                keys::INFLIGHT,
                Some(&serde_json::to_string(&batch).unwrap_or_default()),
            );
            return Ok(Some((batch, rows)));
        }
    }

    /// Sends a batch: true if it's done with (sent, or dropped as rows ClickHouse can't read).
    async fn send(&self, cfg: &Config, b: &Inflight, rows: &[repo::OutboxRow]) -> bool {
        let token = format!(
            "{}:{}:{}-{}:{}",
            self.host.identity.host_id,
            b.target,
            b.first,
            b.last,
            b.at.as_deref().unwrap_or_default()
        );
        let body = rows
            .iter()
            .map(|r| r.row.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let settings = [
            ("async_insert", "1"),
            ("wait_for_async_insert", "1"),
            ("async_insert_deduplicate", "1"),
            ("input_format_skip_unknown_fields", "1"),
            ("date_time_input_format", "best_effort"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .chain([("insert_deduplication_token".to_string(), token)])
        .collect();
        let result = clickhouse::query(
            &self.http,
            &cfg.target,
            &format!("INSERT INTO {} FORMAT JSONEachRow", b.target),
            QueryOptions {
                body: Some(body),
                settings,
                ..Default::default()
            },
        )
        .await;
        match result {
            Err(e) if bad_rows(&e) => {
                self.done(b);
                self.add_dropped(rows.len() as i64);
                self.note_error(&format!(
                    "ClickHouse couldn't read {} {} rows, which were dropped: {}",
                    rows.len(),
                    b.target,
                    e.reason
                ));
                true
            }
            Err(e) => {
                self.failed(Ok(&e));
                false
            }
            Ok(_) => {
                self.done(b);
                let at = self.now_iso();
                let was = {
                    let mut e = self.ex();
                    let was = e.state;
                    e.sent += rows.len() as i64;
                    e.last_ok_at = Some(at);
                    e.failures = 0;
                    e.state = TelemetryState::Ok;
                    was
                };
                if was != TelemetryState::Ok {
                    tracing::info!(
                        module = "telemetry",
                        "sending to ClickHouse at {} works again",
                        cfg.target.url
                    );
                }
                true
            }
        }
    }

    /// Drops the oldest rows past the limits (to 90% of them), counted.
    fn cap(&self) -> Result<(), huntaway_store::Error> {
        let (n, bytes) = self.db.read(repo::size)?;
        if n <= self.limits.rows && bytes <= self.limits.bytes {
            return Ok(());
        }
        let by_rows = n - (self.limits.rows as f64 * 0.9).floor() as i64;
        let by_bytes = if bytes > self.limits.bytes {
            (n as f64 * (1.0 - (self.limits.bytes as f64 * 0.9) / bytes as f64)).ceil() as i64
        } else {
            0
        };
        let k = by_rows.max(by_bytes).max(1);
        let Some(cut) = self.db.read(|c| repo::nth_id(c, k))? else {
            return Ok(());
        };
        let gone = self.db.tx(|tx| repo::delete_up_to(tx, cut))?;
        if self.inflight().is_some_and(|kept| kept.first <= cut) {
            self.set_setting(keys::INFLIGHT, None);
        }
        self.add_dropped(gone);
        tracing::warn!(
            module = "telemetry",
            "the outbox was over its limit ({n} rows, {} MB), so its oldest {gone} rows were dropped",
            (bytes as f64 / 1e6).round() as i64
        );
        Ok(())
    }

    /// Once sending works: an event that says how many rows were dropped since the last one.
    fn report_dropped(&self) {
        let n: i64 = self
            .setting(keys::DROPPED)
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if n <= 0 {
            return;
        }
        self.set_setting(keys::DROPPED, None);
        self.add(
            "events",
            row(json!({"event": "telemetry_dropped", "attrs": {"rows": n}})),
        );
    }

    /// Sends what's waiting, a batch at a time, until it's all sent or a send fails. One at a time.
    pub async fn flush(&self) {
        let _one = self.sending.lock().await;
        let Some(cfg) = self.cfg() else { return };
        self.ex().added = 0;
        let _ = self.cap();
        for _ in 0..100 {
            if self.cfg().is_none() {
                return;
            }
            let batch = match self.next_batch() {
                Ok(b) => b,
                Err(e) => {
                    self.failed(Err(&format!("reading the outbox: {e}")));
                    return;
                }
            };
            let Some((b, rows)) = batch else { break };
            if !self.send(&cfg, &b, &rows).await {
                return;
            }
        }
        {
            let mut e = self.ex();
            e.state = TelemetryState::Ok;
            e.failures = 0;
            e.next_attempt_at = None;
            e.delay = Some(FLUSH);
        }
        self.report_dropped();
    }

    /// The exporter's loop, until the task is aborted.
    pub async fn run(&self) {
        loop {
            let delay = self.ex().delay;
            let woken = match delay {
                None => self.take_wake().await,
                Some(d) => tokio::time::timeout(d, self.take_wake())
                    .await
                    .unwrap_or(Wake::Now),
            };
            self.drain_logs();
            if woken == Wake::Now {
                self.flush().await;
            }
        }
    }

    // ---- metrics ----

    /// The minute's metrics.
    pub fn sample(&self) {
        if !self.on() {
            return;
        }
        let mut rows: Vec<(&str, f64)> = vec![];
        if let Some(m) = self.lag.as_ref().and_then(|l| l.take_minute()) {
            rows.push(("event_loop_delay_p50_ms", m.p50));
            rows.push(("event_loop_delay_p99_ms", m.p99));
            rows.push(("event_loop_delay_max_ms", m.max));
        }
        let (rss, heap) = memory();
        rows.push(("rss_bytes", rss));
        rows.push(("heap_used_bytes", heap));
        let (attention, running) = self.db.read(repo::counts).unwrap_or((0, 0));
        rows.push(("runs_running", running as f64));
        rows.push(("tasks_needing_attention", attention as f64));
        let (n, _) = self.db.read(repo::size).unwrap_or((0, 0));
        rows.push(("telemetry_outbox_rows", n as f64));
        for (name, value) in rows {
            self.add(
                "metrics",
                row(json!({"name": name, "value": js_num((value * 1000.0).round() / 1000.0), "labels": {}})),
            );
        }
    }

    // ---- the logs tee ----

    /// A log line for the tee (the logger's, through its queue; tests call it).
    pub fn log(&self, level: LogLevel, module: &str, text: &str) {
        let Some(cfg) = self.cfg() else { return };
        if cfg.logs == TelemetryLogs::Off || module == "telemetry" {
            return;
        }
        if level == LogLevel::Info && cfg.logs != TelemetryLogs::Info {
            return;
        }
        let second = (self.now)().timestamp_millis().div_euclid(1000);
        let left = {
            let mut e = self.ex();
            if e.log_second != second {
                let left = e.log_left;
                e.log_second = second;
                e.log_taken = 0;
                e.log_left = 0;
                left
            } else {
                0
            }
        };
        if left > 0 {
            self.add(
                "logs",
                row(json!({
                    "level": "warn", "module": "telemetry",
                    "message": format!("{left} log lines weren't sent: more than {LOG_LINES_PER_SECOND} a second"),
                })),
            );
        }
        {
            let mut e = self.ex();
            if e.log_taken >= LOG_LINES_PER_SECOND {
                e.log_left += 1;
                return;
            }
        }
        let task = TASK_IN_LINE
            .captures(text)
            .map(|c| c[1].to_string())
            .unwrap_or_default();
        let run = RUN_IN_LINE
            .captures(text)
            .map(|c| c[1].to_string())
            .unwrap_or_default();
        // A line about a task goes only if the task's profile sends (it may name its folder, its branch).
        if !task.is_empty()
            && self
                .db
                .read(|c| repo::task_context(c, &task))
                .ok()
                .flatten()
                .is_none()
        {
            return;
        }
        self.ex().log_taken += 1;
        self.add(
            "logs",
            row(json!({"level": level.as_str(), "module": module, "message": text, "task_id": task, "run_id": run})),
        );
    }

    /// The logger's side: queues a line at the host's level (it can't write the database where it is called).
    pub fn queue_log(&self, level: LogLevel, module: &str, text: &str) {
        let Some(cfg) = self.cfg() else { return };
        if cfg.logs == TelemetryLogs::Off || module == "telemetry" {
            return;
        }
        if level == LogLevel::Info && cfg.logs != TelemetryLogs::Info {
            return;
        }
        self.log_queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((level, module.into(), text.into()));
        if level != LogLevel::Info {
            self.offer(Wake::Again);
        }
    }

    /// Puts the lines the logger queued into the outbox.
    pub fn drain_logs(&self) {
        let lines = std::mem::take(&mut *self.log_queue.lock().unwrap_or_else(|e| e.into_inner()));
        for (level, module, text) in lines {
            self.log(level, &module, &text);
        }
    }

    /// Hands the server's log lines to this telemetry's tee (`Telemetry.logs`).
    pub fn install_tee(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        crate::logging::set_tee(Box::new(move |level, module, text| {
            if let Some(t) = weak.upgrade() {
                t.queue_log(level, module, text);
            }
        }));
    }

    // ---- settings and status ----

    pub fn status(&self) -> TelemetryStatus {
        let cfg = self.cfg();
        let e = self.ex().clone();
        let mut queued: IndexMap<String, i64> =
            schema::TABLES.iter().map(|t| (t.to_string(), 0)).collect();
        for (t, n) in self.db.read(repo::queued).unwrap_or_default() {
            queued.insert(t, n);
        }
        TelemetryStatus {
            url: self.setting(keys::URL),
            database: self
                .setting(keys::DATABASE)
                .unwrap_or_else(|| "huntaway".into()),
            user: self.setting(keys::USER),
            has_password: self.setting(keys::PASSWORD).is_some(),
            logs: log_level_of(self.setting(keys::LOGS).as_deref()),
            agents: self.setting(keys::AGENTS).as_deref() != Some("false"),
            flag_url: self.host.telemetry_url.as_deref().and_then(safe_flag_url),
            from: cfg.as_ref().map(|c| c.from),
            state: if cfg.is_none() {
                TelemetryState::Off
            } else {
                e.state
            },
            queued,
            sent: e.sent,
            dropped: self
                .setting(keys::DROPPED)
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
            last_ok_at: e.last_ok_at,
            last_error: e.last_error,
            last_error_at: e.last_error_at,
            next_attempt_at: e.next_attempt_at,
        }
    }

    pub fn update(&self, patch: &TelemetryPatch) -> Result<TelemetryStatus, RpcError> {
        let mut sets: Vec<(&str, Option<String>)> = vec![];
        if let Some(url) = &patch.url {
            let mut url = url.as_deref().unwrap_or_default().trim().to_string();
            if !url.is_empty() {
                let u = split_url(&url).map_err(|r| RpcError::invalid("url", r))?;
                if !u.user.is_empty() || !u.password.is_empty() {
                    return Err(RpcError::invalid(
                        "url",
                        "give the user and password in their own fields, not in the URL",
                    ));
                }
                if u.database.is_some() {
                    return Err(RpcError::invalid(
                        "url",
                        "give the database in its own field, not in the URL's path",
                    ));
                }
                url = u.url;
            }
            sets.push((keys::URL, (!url.is_empty()).then_some(url)));
        }
        if let Some(d) = &patch.database {
            let d = d.as_deref().unwrap_or_default().trim().to_string();
            static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_]\w*$").unwrap());
            if !d.is_empty() && !NAME.is_match(&d) {
                return Err(RpcError::invalid(
                    "database",
                    "database must be a ClickHouse database name (letters, digits and _)",
                ));
            }
            sets.push((keys::DATABASE, (!d.is_empty()).then_some(d)));
        }
        if let Some(user) = &patch.user {
            let u = user.as_deref().unwrap_or_default().trim().to_string();
            sets.push((keys::USER, (!u.is_empty()).then_some(u)));
        }
        // Not trimmed: a password is as typed.
        if let Some(p) = &patch.password {
            sets.push((keys::PASSWORD, p.clone().filter(|p| !p.is_empty())));
        }
        if let Some(l) = patch.logs {
            sets.push((
                keys::LOGS,
                (l != TelemetryLogs::Warn).then(|| l.as_str().to_string()),
            ));
        }
        if let Some(a) = patch.agents {
            sets.push((keys::AGENTS, (!a).then(|| "false".to_string())));
        }
        let was = self.read_config();
        let flag_on = self
            .host
            .telemetry_url
            .as_deref()
            .is_some_and(|f| !f.trim().is_empty() && split_url(f.trim()).is_ok());
        let _ = self.db.tx::<_, huntaway_store::Error>(|tx| {
            for (k, v) in &sets {
                repo::set_setting(tx, k, v.as_deref())?;
            }
            // Turned off: what was waiting isn't wanted.
            let url_now = huntaway_store::rows::settings::get(tx, keys::URL)?
                .filter(|u| !u.trim().is_empty());
            if was.is_some() && url_now.is_none() && !flag_on {
                repo::delete_all(tx)?;
                repo::set_setting(tx, keys::INFLIGHT, None)?;
                repo::set_setting(tx, keys::DROPPED, None)?;
            }
            Ok(())
        });
        self.reload();
        Ok(self.status())
    }

    /// An empty insert into `events`, with the values given over the saved ones.
    pub async fn test(&self, patch: &TelemetryPatch) -> Result<TelemetryTestResult, RpcError> {
        let saved = self.read_config();
        let mut target = saved.map(|c| c.target);
        let url = patch
            .url
            .as_ref()
            .and_then(|u| u.as_deref())
            .unwrap_or_default()
            .trim()
            .to_string();
        if !url.is_empty() {
            let u = split_url(&url).map_err(|r| RpcError::invalid("url", r))?;
            let database = patch
                .database
                .as_ref()
                .and_then(|d| d.as_deref())
                .unwrap_or_default()
                .trim()
                .to_string();
            let saved_password = self.setting(keys::PASSWORD);
            target = Some(Target {
                url: u.url,
                database: if !database.is_empty() {
                    database
                } else {
                    u.database.unwrap_or_else(|| "huntaway".into())
                },
                user: match &patch.user {
                    Some(Some(user)) => user.trim().to_string(),
                    _ => u.user,
                },
                password: Redacted::new(
                    "telemetry password",
                    match &patch.password {
                        Some(Some(p)) => p.clone(),
                        _ => saved_password.unwrap_or(u.password),
                    },
                ),
            });
        }
        let Some(target) = target else {
            return Ok(TelemetryTestResult {
                ok: false,
                error: Some("no ClickHouse address is set".into()),
            });
        };
        let result = clickhouse::query(
            &self.http,
            &target,
            "INSERT INTO events FORMAT JSONEachRow",
            QueryOptions {
                body: Some(String::new()),
                timeout: Some(Duration::from_secs(10)),
                ..Default::default()
            },
        )
        .await;
        Ok(match result {
            Ok(_) => TelemetryTestResult {
                ok: true,
                error: None,
            },
            Err(e) => {
                let hint = match e.code {
                    Some(60) => {
                        " (the tables aren't there: run `huntaway telemetry init` with an admin login)"
                    }
                    Some(81) => {
                        " (the database isn't there: run `huntaway telemetry init` with an admin login)"
                    }
                    _ => "",
                };
                TelemetryTestResult {
                    ok: false,
                    error: Some(format!("{}{hint}", e.reason)),
                }
            }
        })
    }

    /// The exporter's loop and the minute's metrics, and `server_start` (`Telemetry.exporter`). Not in tests.
    pub fn spawn_exporter(self: &Arc<Self>, boot: &str) -> Vec<tokio::task::JoinHandle<()>> {
        let looping = {
            let t = self.clone();
            tokio::spawn(async move { t.run().await })
        };
        let sampling = {
            let t = self.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(SAMPLE).await;
                    t.sample();
                }
            })
        };
        self.emit(
            "events",
            row(json!({
                "event": "server_start",
                "attrs": {
                    "boot_id": boot,
                    "build_id": self.host.commit.clone().unwrap_or_default(),
                    "platform": self.host.platform,
                },
            })),
        );
        vec![looping, sampling]
    }
}

/// `text`'s first `max` UTF-16 units, as JavaScript's `slice` cuts it (a pair cut in two keeps neither half).
fn utf16_prefix(text: &str, max: usize) -> String {
    let mut n = 0;
    let mut out = String::new();
    for c in text.chars() {
        n += c.len_utf16();
        if n > max {
            break;
        }
        out.push(c);
    }
    out
}

/// A number in [0, 1) for a backoff's jitter.
fn jitter() -> f64 {
    let n = uuid::Uuid::new_v4().as_u128() as u64;
    (n >> 11) as f64 / (1u64 << 53) as f64
}

/// The process's resident memory and its anonymous part (Node's `rss` and `heapUsed`; this process has no heap of a
/// VM, so the anonymous resident memory stands in), in bytes: from /proc, else (macOS) from `ps`, which doesn't tell the
/// anonymous part, so all of it stands in.
fn memory() -> (f64, f64) {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        return memory_of_status(&status);
    }
    let rss = ps_rss();
    (rss, rss)
}

/// What `ps` says this process's resident memory is, in bytes; 0 if it doesn't.
fn ps_rss() -> f64 {
    std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<f64>()
                .ok()
        })
        .unwrap_or(0.0)
        * 1024.0
}

fn memory_of_status(status: &str) -> (f64, f64) {
    let kb = |name: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .and_then(|r| r.trim().trim_end_matches("kB").trim().parse::<f64>().ok())
            .unwrap_or(0.0)
            * 1024.0
    };
    (kb("VmRSS:"), kb("RssAnon:"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processs_memory_is_read_from_proc_or_ps() {
        let status =
            "Name:\thuntaway\nVmRSS:\t  204800 kB\nRssAnon:\t  102400 kB\nRssFile:\t 1 kB\n";
        assert_eq!(memory_of_status(status), (209_715_200.0, 104_857_600.0));
        // Where there's no `ps` (a slim container) there's nothing to compare.
        if std::process::Command::new("ps").arg("-p1").output().is_ok() {
            let (rss, _) = memory();
            let ps = ps_rss();
            assert!(ps > rss / 2.0 && ps < rss * 2.0, "{ps} and {rss}");
        }
    }
}

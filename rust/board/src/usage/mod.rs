//! Subscription usage (session and weekly limits) of each agent config (apps/server/src/profiles/Usage.ts).
//!
//! Two sources feed it: Anthropic's OAuth usage endpoint (what `/usage` in Claude Code shows), called with the config's
//! own login, and the `rate_limit_event`s agents print as they run. The login is only read, never refreshed. What
//! either changes is emitted as a `usage` event, which is how the board gets it; a fetch that only gives what's kept
//! already emits nothing. Only configs with `show_usage` on (and not an ACP agent's other than Antigravity) are fetched
//! and listed.
//!
//! A config with a proxy (CLIProxyAPI: its own `api_url`, or one its settings.json sets) pools several logins: its
//! usage is each of the proxy's Claude accounts' (through the proxy's management API, each with its own token) and its
//! limits are the pool's ([`limits::pool_limits`]). A config is *out* when a run on it was refused for its usage limit,
//! until that limit resets. Kept in memory and lost on a restart, as the TypeScript's is.
//!
//! The network is [`http::Http`] (tests answer it), the clock a function. A Codex config's limits are read from `codex
//! app-server`, and an Antigravity one's from `agy usage --json` (HE-150), by the agents area (until it registers its
//! readers, [`Usages::provide_limits`], such a config's fetch fails as the TypeScript's does before then). A login is read where Claude Code keeps it
//! ([`crate::claude_login`], a Mac's keychain, R7.14) once the server gives [`Usages::set_logins`], else from the
//! config folder's `.credentials.json`.

pub mod http;
pub mod limits;

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use huntaway_platform::db::Db;
use huntaway_protocol::contracts::usage::{Usage, UsageAccount, UsageLimit};
use huntaway_shared::acp::is_antigravity;
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::json::Agent;
use serde_json::{Value, json};

use self::http::{Http, Request};
use self::limits::{OutNews, field};

pub const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const BETA: &str = "oauth-2025-04-20";
/// How long a fetched snapshot is good for before a plain `list` fetches again (a little under the UI's 5-minute poll).
pub const MAX_AGE_MS: i64 = 4 * 60_000;
/// Minimum gap between fetches for one config, even when a refresh is asked for.
pub const MIN_GAP_MS: i64 = 30_000;

/// What is known of a config's session (5-hour) limit: its usage has none, it has one whose reset isn't known, or it
/// resets at a time (ms since the epoch).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SessionReset {
    None,
    Unknown,
    At(i64),
}

#[derive(Debug, Clone)]
struct Entry {
    usage: Usage,
    /// When it was last fetched (the clock's ms), or None if it never was.
    fetched: Option<i64>,
}

/// What a fetch read: the plan, its limits, and a proxy's accounts.
struct Fetched {
    plan: Option<String>,
    limits: Vec<UsageLimit>,
    accounts: Option<Vec<UsageAccount>>,
}

/// Reads a config's plan and limits by asking its agent, or why it can't.
pub type LimitsReader = Arc<
    dyn Fn(
            AgentConfigRow,
        ) -> Pin<
            Box<dyn Future<Output = Result<(Option<String>, Vec<UsageLimit>), String>> + Send>,
        > + Send
        + Sync,
>;

/// Its usage is fetched and listed: `show_usage` on, and not an ACP agent's other than Antigravity (whose limits aren't
/// known: HE-69).
fn usage_shown(row: &AgentConfigRow) -> bool {
    row.show_usage && limits_known(row)
}

fn limits_known(row: &AgentConfigRow) -> bool {
    row.agent != Agent::Acp || is_antigravity("acp", row.command.as_deref())
}

/// `expandTilde`.
fn expand_tilde(p: &str, home: &str) -> String {
    let p = p.trim();
    if p == "~" {
        return home.to_owned();
    }
    match p.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", home.trim_end_matches('/')),
        None => p.to_owned(),
    }
}

/// A settings.json's `env.ANTHROPIC_BASE_URL`, when it's an http(s) URL (`settingsBaseUrl`).
pub fn settings_base_url(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text).ok()?;
    let url = match field(field(Some(&v), "env"), "ANTHROPIC_BASE_URL") {
        None | Some(Value::Null) => "",
        Some(Value::String(s)) => s.trim(),
        Some(_) => return None,
    };
    let lower = url.to_ascii_lowercase();
    let after = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    if after.is_empty() || after.starts_with('/') {
        return None;
    }
    Some(url.trim_end_matches('/').to_owned())
}

/// A JSON body's `error.message`, if it has one.
fn error_message(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text).ok()?;
    field(field(Some(&v), "error"), "message")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// `String(v)` of a JSON number or boolean, as an account's `auth_index` is sent.
fn js_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(match n.as_i64() {
            Some(i) => i.to_string(),
            None => huntaway_protocol::json::js_number::text(n.as_f64().unwrap_or(f64::NAN)),
        }),
        _ => None,
    }
}

/// Subscription usage of a host's agent configs.
pub struct Usages {
    db: Arc<Db>,
    home: String,
    http: Arc<dyn Http>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    state: Mutex<HashMap<String, Entry>>,
    /// How a Codex config's limits are read, and an Antigravity one's, once the agents area says.
    readers: Mutex<Vec<(Agent, LimitsReader)>>,
    /// R7.14: where Claude Code keeps a config's login (a Mac's keychain), once given; else its `.credentials.json`.
    logins: std::sync::OnceLock<crate::claude_login::ClaudeLogins>,
}

impl Usages {
    /// Over the real network and clock.
    pub fn new(db: Arc<Db>, home: PathBuf) -> Usages {
        Usages::with(
            db,
            home,
            Arc::new(http::Network::default()),
            Arc::new(|| chrono::Utc::now().timestamp_millis()),
        )
    }

    /// Over `http` and `clock` (ms since the epoch), for tests.
    pub fn with(
        db: Arc<Db>,
        home: PathBuf,
        http: Arc<dyn Http>,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Usages {
        Usages {
            db,
            home: home.to_string_lossy().into_owned(),
            http,
            clock,
            state: Mutex::new(HashMap::new()),
            readers: Mutex::default(),
            logins: std::sync::OnceLock::new(),
        }
    }

    /// R7.14 (HE-87): reads Claude logins where Claude Code keeps them (on a Mac, the keychain). Once.
    pub fn set_logins(&self, logins: crate::claude_login::ClaudeLogins) {
        let _ = self.logins.set(logins);
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn configs(&self) -> Vec<AgentConfigRow> {
        self.db.read(agent_config::list).unwrap_or_else(|e| {
            tracing::error!(module = "usage", "reading the agent configs: {e}");
            Vec::new()
        })
    }

    fn config(&self, id: &str) -> Option<AgentConfigRow> {
        self.db.read(|c| agent_config::get(c, id)).ok().flatten()
    }

    fn emit(&self, usage: &Usage) {
        match serde_json::to_value(usage) {
            Ok(v) => self.db.events().emit("usage", [("usage".to_owned(), v)]),
            Err(e) => tracing::error!(module = "usage", "encoding a usage event: {e}"),
        }
    }

    /// Changes `config`'s entry (made if there's none); its usage, if `f` changed it.
    fn change(&self, config: &str, f: impl FnOnce(&Entry) -> Option<Entry>) -> Option<Usage> {
        let mut state = self.state();
        let have = state.get(config).cloned().unwrap_or_else(|| Entry {
            usage: Usage::empty(config),
            fetched: None,
        });
        let next = f(&have)?;
        let usage = next.usage.clone();
        state.insert(config.to_owned(), next);
        Some(usage)
    }

    fn folder(&self, row: &AgentConfigRow) -> String {
        let dir = if row.config_dir.trim().is_empty() {
            "~/.claude"
        } else {
            &row.config_dir
        };
        expand_tilde(dir, &self.home)
    }

    /// The proxy its agents go through, if it has one: its own (`api_url`), else the one its settings.json sets.
    fn proxy_of(&self, row: &AgentConfigRow) -> Option<String> {
        if row.agent != Agent::Claude {
            return None;
        }
        if let Some(url) = row.api_url.as_ref().filter(|u| !u.trim().is_empty()) {
            return Some(url.clone());
        }
        let text = std::fs::read_to_string(format!("{}/settings.json", self.folder(row))).ok()?;
        settings_base_url(&text)
    }

    /// A Claude login's usage, from Anthropic's endpoint: its plan and limits.
    async fn fetch_claude(&self, row: &AgentConfigRow) -> Result<Fetched, String> {
        let dir = self.folder(row);
        let file = path_join(&dir, ".credentials.json");
        // HE-87: on a Mac, from the keychain, where Claude Code keeps it.
        let raw = match self.logins.get() {
            Some(l) => l.of(&row.config_dir).read().await,
            None => std::fs::read_to_string(&file).ok(),
        };
        let Some(raw) = raw else {
            return Err(if std::path::Path::new(&file).exists() {
                format!("Can't read {file}")
            } else {
                format!("No Claude login in {dir}")
            });
        };
        let creds: Value =
            serde_json::from_str(&raw).map_err(|e| format!("Can't parse {file}: {e}"))?;
        let oauth = match field(Some(&creds), "claudeAiOauth") {
            None | Some(Value::Null) => {
                return Err("Not signed in with a Claude subscription".into());
            }
            Some(o) => o,
        };
        let Some(token) = field(Some(oauth), "accessToken").and_then(Value::as_str) else {
            return Err(format!("Can't parse {file}: missing field `accessToken`"));
        };
        let expires = field(Some(oauth), "expiresAt").and_then(Value::as_f64);
        if expires.is_some_and(|e| e.fract() == 0. && e <= self.now() as f64) {
            return Err("Login expired; it refreshes on this config's next agent run".into());
        }
        let res = self
            .http
            .send(Request {
                url: USAGE_URL.into(),
                headers: vec![
                    ("authorization".into(), format!("Bearer {token}")),
                    ("anthropic-beta".into(), BETA.into()),
                ],
                json: None,
            })
            .await
            .map_err(|why| format!("Usage request failed: {why}"))?;
        if !(200..300).contains(&res.status) {
            let msg = error_message(&res.body).map_or(String::new(), |m| format!(": {m}"));
            return Err(format!("Usage request failed ({}){msg}", res.status));
        }
        let v: Value =
            serde_json::from_str(&res.body).map_err(|e| format!("Bad usage response: {e}"))?;
        let plan = field(Some(oauth), "subscriptionType")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(Fetched {
            plan,
            limits: limits::parse_limits(&v),
            accounts: None,
        })
    }

    /// A management API request's JSON (a GET, or a POST of `json`), or why there's none.
    async fn proxy_json(
        &self,
        url: String,
        key: &str,
        json: Option<Value>,
    ) -> Result<Value, String> {
        let res = self
            .http
            .send(Request {
                url,
                headers: vec![("authorization".into(), format!("Bearer {key}"))],
                json,
            })
            .await
            .map_err(|why| format!("Proxy request failed: {why}"))?;
        let v: Option<Value> = serde_json::from_str(&res.body).ok();
        if !(200..300).contains(&res.status) {
            let msg = match field(v.as_ref(), "error") {
                Some(Value::String(s)) => s.clone(),
                _ => res.body.chars().take(200).collect(),
            };
            let hint = if msg.contains("remote management disabled") {
                " (set management.allow-remote: true in its config.yaml)"
            } else {
                ""
            };
            return Err(format!(
                "Proxy request failed ({}): {msg}{hint}",
                res.status
            ));
        }
        match v {
            None | Some(Value::Null) => Err("Bad response from the proxy".into()),
            Some(v) => Ok(v),
        }
    }

    /// One of a proxy's Claude accounts: its usage, asked for with its own token (`$TOKEN$`, which the proxy puts in).
    async fn account_usage(&self, base: &str, key: &str, cred: &Value) -> UsageAccount {
        let text = |k: &str| {
            field(Some(cred), k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
        };
        let name = text("email")
            .or_else(|| text("label"))
            .or_else(|| text("name"))
            .unwrap_or_else(|| "Claude account".into());
        // A number in some versions.
        let index = field(Some(cred), "auth_index")
            .and_then(js_string)
            .unwrap_or_else(|| "null".into());
        let body = json!({
            "auth_index": index,
            "method": "GET",
            "url": USAGE_URL,
            "header": { "Authorization": "Bearer $TOKEN$", "anthropic-beta": BETA },
        });
        let answer = match self
            .proxy_json(format!("{base}/requests/api-call"), key, Some(body))
            .await
        {
            Err(e) => Err(e),
            Ok(r) => {
                let status = field(Some(&r), "status_code");
                let t = field(Some(&r), "body")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if status.and_then(Value::as_f64) == Some(200.) {
                    serde_json::from_str::<Value>(t)
                        .map(|v| limits::parse_limits(&v))
                        .map_err(|e| format!("Bad usage response: {e}"))
                } else {
                    let msg = error_message(t).map_or(String::new(), |m| format!(": {m}"));
                    let shown = match status {
                        Some(Value::Number(n)) => {
                            js_string(&Value::Number(n.clone())).unwrap_or_default()
                        }
                        _ => "null".into(),
                    };
                    Err(format!("Usage request failed ({shown}){msg}"))
                }
            }
        };
        let mut error = answer.as_ref().err().cloned();
        // What the proxy says about it, when it isn't using it (a cooldown, a login that needs renewing).
        if field(Some(cred), "unavailable") == Some(&Value::Bool(true)) && error.is_none() {
            error = Some(match text("status_message") {
                Some(m) => format!("Unavailable: {m}"),
                None => "Unavailable".into(),
            });
        }
        UsageAccount {
            name,
            limits: answer.unwrap_or_default(),
            error,
        }
    }

    /// The usage of each Claude account of the proxy at `url`, read through its management API, all at once.
    async fn fetch_proxy(&self, row: &AgentConfigRow, url: &str) -> Result<Fetched, String> {
        let key = row.management_key.clone().unwrap_or_default();
        if key.trim().is_empty() {
            return Err(
                "Add the proxy's management key to this config to see its accounts' usage".into(),
            );
        }
        let base = format!("{}/v8/management", url.trim_end_matches('/'));
        let v = self
            .proxy_json(format!("{base}/credentials"), &key, None)
            .await?;
        let claude: Vec<&Value> = match field(Some(&v), "files") {
            Some(Value::Array(files)) => files
                .iter()
                .filter(|c| {
                    field(Some(c), "provider").and_then(Value::as_str) == Some("claude")
                        && field(Some(c), "disabled") != Some(&Value::Bool(true))
                })
                .collect(),
            _ => Vec::new(),
        };
        let accounts: Vec<UsageAccount> = futures_util::future::join_all(
            claude.iter().map(|c| self.account_usage(&base, &key, c)),
        )
        .await;
        let n = accounts.len();
        Ok(Fetched {
            plan: Some(format!("{n} account{}", if n == 1 { "" } else { "s" })),
            limits: limits::pool_limits(&accounts),
            accounts: Some(accounts),
        })
    }

    /// A Codex or Antigravity config's plan and limits, asked of its CLI (the agents area's readers).
    async fn fetch_asked(&self, row: &AgentConfigRow) -> Result<Fetched, String> {
        let read = self
            .readers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(agent, _)| *agent == row.agent)
            .map(|(_, read)| read.clone());
        let Some(read) = read else {
            let name = if row.agent == Agent::Codex {
                "Codex"
            } else {
                "Antigravity"
            };
            return Err(format!("{name}'s usage can't be read here"));
        };
        let (plan, limits) = read(row.clone()).await?;
        Ok(Fetched {
            plan,
            limits,
            accounts: None,
        })
    }

    /// How a Codex config's plan and limits are read (`account/rateLimits/read`), or an Antigravity one's (HE-150): the
    /// agents area registers them.
    pub fn provide_limits(&self, agent: Agent, read: LimitsReader) {
        let mut readers = self.readers.lock().unwrap_or_else(|e| e.into_inner());
        readers.retain(|(a, _)| *a != agent);
        readers.push((agent, read));
    }

    async fn refresh_row(&self, row: &AgentConfigRow) -> bool {
        // HE-69: an ACP agent's limits aren't known to the board, but for Antigravity's.
        if !limits_known(row) {
            return false;
        }
        let result = match self.proxy_of(row) {
            Some(url) => self.fetch_proxy(row, &url).await,
            None if row.agent == Agent::Claude => self.fetch_claude(row).await,
            None => self.fetch_asked(row).await,
        };
        let now = self.now();
        let at = limits::iso(now);
        let before = self.state().get(&row.id).map(|e| e.usage.clone());
        let ok = result.is_ok();
        let after = self.change(&row.id, |e| {
            Some(match &result {
                // A fresh fetch is the whole picture: limits it no longer reports go.
                Ok(f) => Entry {
                    usage: Usage {
                        // Antigravity's are in order, by their groups.
                        limits: if row.agent == Agent::Acp {
                            f.limits.clone()
                        } else {
                            limits::merge_limits(&[], &f.limits)
                        },
                        plan: f.plan.clone(),
                        accounts: f.accounts.clone(),
                        updated_at: Some(at.clone()),
                        error: None,
                        ..e.usage.clone()
                    },
                    fetched: Some(now),
                },
                Err(why) => Entry {
                    usage: Usage {
                        error: Some(why.clone()),
                        ..e.usage.clone()
                    },
                    fetched: Some(now),
                },
            })
        });
        // The board shows what was fetched (the sidebar's poll of `host.usage` doesn't read the answer).
        if let Some(after) = after
            && Some(&after) != before.as_ref()
        {
            self.emit(&after);
        }
        if let Err(why) = &result {
            tracing::debug!(module = "usage", "config={} fetch failed: {why}", row.id);
        }
        ok
    }

    /// Fetches a config's usage now: whether that worked (the last numbers stay, with the error, if it didn't).
    pub async fn refresh(&self, config: &str) -> bool {
        match self.config(config) {
            Some(row) => self.refresh_row(&row).await,
            None => false,
        }
    }

    /// Every config on this host that shows its usage, fetching the ones last fetched [`MAX_AGE_MS`] ago
    /// ([`MIN_GAP_MS`] when `refresh` is asked for), all at once. `host.usage` is this.
    pub async fn list(&self, refresh: bool) -> Vec<Usage> {
        let configs: Vec<AgentConfigRow> = self.configs().into_iter().filter(usage_shown).collect();
        let now = self.now();
        let gap = if refresh { MIN_GAP_MS } else { MAX_AGE_MS };
        let due: Vec<&AgentConfigRow> = {
            let known = self.state();
            configs
                .iter()
                .filter(|c| {
                    known
                        .get(&c.id)
                        .and_then(|e| e.fetched)
                        .is_none_or(|f| now - f >= gap)
                })
                .collect()
        };
        futures_util::future::join_all(due.into_iter().map(|c| self.refresh_row(c))).await;
        let after = self.state();
        configs
            .iter()
            .map(|c| {
                after
                    .get(&c.id)
                    .map_or_else(|| Usage::empty(&c.id), |e| e.usage.clone())
            })
            .collect()
    }

    /// What is known now, without fetching: the configs that show their usage, and any other a run said is out. For
    /// the board's snapshot, of `configs` (the snapshot's own read of them).
    pub fn snapshot(&self, configs: &[AgentConfigRow]) -> Vec<Usage> {
        let known = self.state();
        configs
            .iter()
            .filter_map(|c| match known.get(&c.id) {
                Some(e) => Some(e.usage.clone()),
                None => usage_shown(c).then(|| Usage::empty(&c.id)),
            })
            .collect()
    }

    /// Marks `config` out of usage until `until` (None: not out), telling the board if that changes.
    fn set_out(&self, config: &str, until: Option<String>) {
        if until.is_none()
            && self
                .state()
                .get(config)
                .is_none_or(|e| e.usage.out_until.is_none())
        {
            return;
        }
        let changed = self.change(config, |e| {
            (e.usage.out_until != until).then(|| Entry {
                usage: Usage {
                    out_until: until.clone(),
                    ..e.usage.clone()
                },
                fetched: e.fetched,
            })
        });
        if let Some(u) = changed {
            self.emit(&u);
        }
    }

    /// Limits a run reported for `config` (and its plan, if it said): merged in, `usage` emitted if they changed.
    pub fn set_limits(&self, config: &str, fresh: &[UsageLimit], plan: Option<String>) {
        if fresh.is_empty() {
            return;
        }
        let at = limits::iso(self.now());
        let changed = self.change(config, |e| {
            let merged = limits::merge_limits(&e.usage.limits, fresh);
            let next_plan = plan.clone().or_else(|| e.usage.plan.clone());
            let same = next_plan == e.usage.plan && merged == e.usage.limits;
            (!same).then(|| Entry {
                usage: Usage {
                    limits: merged,
                    plan: next_plan,
                    updated_at: Some(at.clone()),
                    ..e.usage.clone()
                },
                fetched: e.fetched,
            })
        });
        if let Some(u) = changed {
            self.emit(&u);
        }
    }

    /// A `rate_limit_event` line from a run on `config`: its session and weekly limits merged in, and whether it is out
    /// of usage. A config with a proxy only takes the out-ness, as its limits are the pool's.
    pub fn on_rate_limit(&self, config: &str, line: &Value) {
        let (out, fresh) = limits::read_rate_limit(line);
        match out {
            OutNews::Out(until) => self.set_out(config, until),
            OutNews::Allowed => self.set_out(config, None),
            OutNews::Unsaid => {}
        }
        // One account's numbers aren't the pool's.
        let proxied = self
            .config(config)
            .is_some_and(|row| self.proxy_of(&row).is_some());
        if !proxied {
            self.set_limits(config, &fresh, None);
        }
    }

    /// A Codex turn on `config` failed with `usageLimitExceeded`: out until the latest reset of the limits it last
    /// reported used up.
    pub fn codex_refused(&self, config: &str) {
        let limits = self
            .state()
            .get(config)
            .map(|e| e.usage.limits.clone())
            .unwrap_or_default();
        if let Some(until) = limits::codex_out_until(&limits) {
            self.set_out(config, Some(until));
        }
    }

    /// Until when `config` is out of usage, if it is now (a reset in the future, by the clock). The gate before a run.
    pub fn out_until(&self, config: &str) -> Option<String> {
        let until = self.state().get(config)?.usage.out_until.clone()?;
        let t = limits::parse_time(&until)?;
        (t > self.now()).then_some(until)
    }

    /// The config's session limit as last seen (`UsageWindow`'s view of its 5-hour window).
    pub fn session_reset(&self, config: &str) -> SessionReset {
        let state = self.state();
        let Some(l) = state
            .get(config)
            .and_then(|e| e.usage.limits.iter().find(|l| l.id == "session"))
        else {
            return SessionReset::None;
        };
        match l.resets_at.as_deref().and_then(limits::parse_time) {
            Some(at) => SessionReset::At(at),
            None => SessionReset::Unknown,
        }
    }

    /// The proxy `config`'s agents go through, or None: whose limits are a pool's.
    pub fn proxy(&self, config: &str) -> Option<String> {
        self.proxy_of(&self.config(config)?)
    }

    /// The usage kept for `config`, if any.
    pub fn get(&self, config: &str) -> Option<Usage> {
        self.state().get(config).map(|e| e.usage.clone())
    }
}

/// Node's `path.join(dir, name)` for a name without slashes: `dir`'s doubled and trailing slashes don't count.
fn path_join(dir: &str, name: &str) -> String {
    let mut out = String::new();
    let mut last_slash = false;
    for c in dir.chars() {
        if c == '/' {
            if !last_slash {
                out.push('/');
            }
            last_slash = true;
        } else {
            out.push(c);
            last_slash = false;
        }
    }
    if !out.ends_with('/') {
        out.push('/');
    }
    out.push_str(name);
    out
}

#[cfg(test)]
mod tests;

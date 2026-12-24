//! How much of its plan each login has used: asked of Anthropic, of a proxy with several accounts, or of the agent, and
//! told by Claude Code while it works.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use reqwest::RequestBuilder;
use serde_json::{Value, json};

use super::configs::{self, claude_dir, settings_base_url};
use super::limits::{self, News};
use super::login;
use crate::app::{App, Inner};
use crate::contract::types::{Agent, AgentConfig, Usage, UsageAccount, UsageLimit};
use crate::error::Res;
use crate::platform::json;
use crate::platform::text::{head, plural, some};
use crate::platform::time;

const URL: &str = "https://api.anthropic.com/api/oauth/usage";
const BETA: &str = "oauth-2025-04-20";
const MAX_AGE_MS: i64 = 4 * 60_000;
const MIN_GAP_MS: i64 = 30_000;

#[derive(Clone, Debug, Default)]
struct Entry {
    usage: Usage,
    fetched: Option<i64>,
}
#[derive(Default)]
pub struct Known(Mutex<HashMap<String, Entry>>);

struct Fetched {
    plan: Option<String>,
    limits: Vec<UsageLimit>,
    accounts: Option<Vec<UsageAccount>>,
}

/// When a login's five hours end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reset {
    None,
    Unknown,
    At(i64),
}

fn limits_known(config: &AgentConfig) -> bool {
    config.agent != Agent::Acp || crate::agents::is_antigravity(config)
}
fn shown(config: &AgentConfig) -> bool {
    config.show_usage && limits_known(config)
}
fn empty(config: &str) -> Usage {
    Usage { config_id: config.to_owned(), ..Usage::default() }
}

fn entry(app: &Inner, config: &str) -> Option<Entry> {
    app.usage.0.lock().unwrap_or_else(PoisonError::into_inner).get(config).cloned()
}
pub fn get(app: &Inner, config: &str) -> Option<Usage> {
    entry(app, config).map(|e| e.usage)
}
/// Changes what is known of a login's usage, and tells the clients when it is another.
fn change(app: &Inner, config: &str, f: impl FnOnce(&mut Entry)) {
    let after = {
        let mut all = app.usage.0.lock().unwrap_or_else(PoisonError::into_inner);
        let e = all.entry(config.to_owned()).or_insert_with(|| Entry { usage: empty(config), fetched: None });
        let before = e.usage.clone();
        f(e);
        (e.usage != before).then(|| e.usage.clone())
    };
    if let Some(usage) = after {
        app.events.publish(json!({"type": "usage", "usage": usage}));
    }
}

/// The proxy a config's Claude Code goes through, by the config or by the settings in its folder.
pub fn proxy(app: &Inner, config: &AgentConfig) -> Option<String> {
    if config.agent != Agent::Claude {
        return None;
    }
    let file = || std::fs::read_to_string(format!("{}/settings.json", claude_dir(&config.config_dir, &app.config.home))).ok();
    config.api_url.as_deref().and_then(some).or_else(|| settings_base_url(&file()?))
}

async fn answer(request: RequestBuilder, what: &str) -> Result<(u16, String), String> {
    let asked = async {
        let response = request.send().await?;
        let status = response.status().as_u16();
        Ok::<_, reqwest::Error>((status, response.text().await.unwrap_or_default()))
    };
    match tokio::time::timeout(Duration::from_secs(10), asked).await {
        Err(_) => Err(format!("{what} request failed: timed out")),
        Ok(Err(e)) => Err(format!("{what} request failed: {}", crate::error::request(&e))),
        Ok(Ok(got)) => Ok(got),
    }
}
fn told(text: &str) -> String {
    let error: Value = json::from_str(text).unwrap_or_default();
    error["error"]["message"].as_str().map(|m| format!(": {m}")).unwrap_or_default()
}
fn json_of(text: &str) -> Result<Value, String> {
    json::from_str(text).map_err(|e| format!("Bad usage response: {e}"))
}

async fn of_claude(app: &Inner, config: &AgentConfig) -> Result<Fetched, String> {
    let file = login::file(app, &config.config_dir);
    let Some(text) = login::read(app, &config.config_dir).await else {
        let there = std::path::Path::new(&file).exists();
        return Err(if there { format!("Can't read {file}") } else { format!("No Claude login in {}", claude_dir(&config.config_dir, &app.config.home)) });
    };
    let login: Value = json::from_str(&text).map_err(|e| format!("Can't parse {file}: {e}"))?;
    let oauth = &login["claudeAiOauth"];
    if oauth.is_null() {
        return Err("Not signed in with a Claude subscription".into());
    }
    let token = oauth["accessToken"].as_str().ok_or_else(|| format!("Can't parse {file}: missing field `accessToken`"))?;
    if oauth["expiresAt"].as_i64().is_some_and(|at| at <= time::now_ms()) {
        return Err("Login expired; it refreshes on this config's next agent run".into());
    }
    let (status, body) = answer(app.http.get(URL).bearer_auth(token).header("anthropic-beta", BETA), "Usage").await?;
    if !(200..300).contains(&status) {
        return Err(format!("Usage request failed ({status}){}", told(&body)));
    }
    Ok(Fetched { plan: oauth["subscriptionType"].as_str().map(str::to_owned), limits: limits::parse(&json_of(&body)?), accounts: None })
}

async fn of_proxy(request: RequestBuilder, key: &str) -> Result<Value, String> {
    let (status, body) = answer(request.bearer_auth(key), "Proxy").await?;
    let value: Option<Value> = json::from_str(&body).ok();
    if !(200..300).contains(&status) {
        let error = value.as_ref().and_then(|v| v["error"].as_str()).unwrap_or_else(|| head(&body, 200));
        let hint = if error.contains("remote management disabled") { " (set management.allow-remote: true in its config.yaml)" } else { "" };
        return Err(format!("Proxy request failed ({status}): {error}{hint}"));
    }
    value.filter(|v| !v.is_null()).ok_or_else(|| "Bad response from the proxy".to_owned())
}
async fn of_account(app: &Inner, base: &str, key: &str, account: &Value) -> UsageAccount {
    let text = |name: &str| account[name].as_str().and_then(some);
    let index = match &account["auth_index"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let ask = json!({"auth_index": index, "method": "GET", "url": URL, "header": {"Authorization": "Bearer $TOKEN$", "anthropic-beta": BETA}});
    let got = of_proxy(app.http.post(format!("{base}/requests/api-call")).json(&ask), key).await.and_then(|r| {
        let body = r["body"].as_str().unwrap_or_default();
        match r["status_code"].as_f64() {
            Some(200.0) => Ok(limits::parse(&json_of(body)?)),
            status => Err(format!("Usage request failed ({}){}", status.map_or_else(|| "null".to_owned(), |s| s.to_string()), told(body))),
        }
    });
    let (limits, error) = got.map_or_else(|why| (vec![], Some(why)), |limits| (limits, None));
    let away = || text("status_message").map_or_else(|| "Unavailable".to_owned(), |m| format!("Unavailable: {m}"));
    let error = error.or_else(|| (account["unavailable"] == true).then(away));
    UsageAccount { name: ["email", "label", "name"].iter().find_map(|k| text(k)).unwrap_or_else(|| "Claude account".to_owned()), limits, error }
}
async fn of_accounts(app: &Inner, config: &AgentConfig, url: &str) -> Result<Fetched, String> {
    let keys = app.read(|t| configs::keys(t, &config.id)).map_err(|e| e.text())?;
    let key = keys.management_key.as_deref().and_then(some).ok_or("Add the proxy's management key to this config to see its accounts' usage")?;
    let base = format!("{}/v8/management", url.trim_end_matches('/'));
    let all = of_proxy(app.http.get(format!("{base}/credentials")), &key).await?;
    let ours = all["files"].as_array().into_iter().flatten().filter(|c| c["provider"] == "claude" && c["disabled"] != true);
    let accounts = futures_util::future::join_all(ours.map(|c| of_account(app, &base, &key, c))).await;
    Ok(Fetched { plan: Some(plural(accounts.len(), "account")), limits: limits::pool(&accounts), accounts: Some(accounts) })
}

/// Asks again how much a login has used. Whether that is known now.
pub async fn refresh(app: &Inner, config: &str) -> Res<bool> {
    let Some(config) = app.read(|t| configs::get(t, config))?.filter(limits_known) else { return Ok(false) };
    let got = match (proxy(app, &config), config.agent) {
        (Some(url), _) => of_accounts(app, &config, &url).await,
        (None, Agent::Claude) => of_claude(app, &config).await,
        (None, _) => crate::agents::limits(app, &config).await.map(|(plan, limits)| Fetched { plan, limits, accounts: None }),
    };
    let ok = got.is_ok();
    change(app, &config.id, |e| {
        e.fetched = Some(time::now_ms());
        match got {
            Ok(got) => {
                let limits = if config.agent == Agent::Acp { got.limits } else { limits::merge(&[], &got.limits) };
                e.usage = Usage { limits, plan: got.plan, accounts: got.accounts, updated_at: Some(time::now()), error: None, ..e.usage.clone() };
            }
            Err(why) => e.usage.error = Some(why),
        }
    });
    Ok(ok)
}

/// Every shown login's usage, asked again where it is old: older than a moment when the user asked for it.
pub async fn list(app: &Inner, asked: bool) -> Res<Vec<Usage>> {
    let configs: Vec<AgentConfig> = app.read(|t| configs::rows(t))?.into_iter().filter(shown).collect();
    let oldest = time::now_ms() - if asked { MIN_GAP_MS } else { MAX_AGE_MS };
    let due = configs.iter().filter(|c| entry(app, &c.id).and_then(|e| e.fetched).is_none_or(|at| at <= oldest));
    for done in futures_util::future::join_all(due.map(|c| refresh(app, &c.id))).await {
        done?;
    }
    Ok(configs.iter().map(|c| get(app, &c.id).unwrap_or_else(|| empty(&c.id))).collect())
}
/// What is known now, without asking.
pub fn snapshot(app: &Inner, configs: &[AgentConfig]) -> Vec<Usage> {
    configs.iter().filter_map(|c| get(app, &c.id).or_else(|| shown(c).then(|| empty(&c.id)))).collect()
}

fn set_out(app: &Inner, config: &str, until: Option<String>) {
    change(app, config, |e| e.usage.out_until = until);
}
pub fn set_limits(app: &Inner, config: &str, fresh: &[UsageLimit], plan: Option<String>) {
    if fresh.is_empty() {
        return;
    }
    change(app, config, |e| {
        let (limits, plan) = (limits::merge(&e.usage.limits, fresh), plan.or_else(|| e.usage.plan.clone()));
        if limits != e.usage.limits || plan != e.usage.plan {
            e.usage = Usage { limits, plan, updated_at: Some(time::now()), ..e.usage.clone() };
        }
    });
}
/// Takes in what Claude Code says of its limits.
pub fn on_rate_limit(app: &Inner, config: &str, info: &Value) -> Res<()> {
    let (news, limits) = limits::rate_limit(info);
    match news {
        News::Out(until) => set_out(app, config, until),
        News::Allowed => set_out(app, config, None),
        News::Unsaid => {}
    }
    // A proxy's answers are of whichever account it used.
    if !app.read(|t| configs::get(t, config))?.is_some_and(|c| proxy(app, &c).is_some()) {
        set_limits(app, config, &limits, None);
    }
    Ok(())
}
pub fn codex_refused(app: &Inner, config: &str) {
    if let Some(until) = get(app, config).and_then(|u| limits::out_until(&u.limits)) {
        set_out(app, config, Some(until));
    }
}
/// Until when a login is out of usage, if it is.
pub fn out_until(app: &Inner, config: &str) -> Option<String> {
    get(app, config)?.out_until.filter(|until| time::parse(until).is_some_and(|t| t > time::now_ms()))
}
pub fn session_reset(app: &Inner, config: &str) -> Reset {
    let limits = get(app, config).map(|u| u.limits).unwrap_or_default();
    match limits.iter().find(|l| l.id == "session") {
        None => Reset::None,
        Some(l) => l.resets_at.as_deref().and_then(time::parse).map_or(Reset::Unknown, Reset::At),
    }
}

/// Reads the limits every login has at the start, so that what waits for them knows.
pub fn start(app: &App) {
    let app = app.clone();
    crate::app::spawn("usage", async move { list(&app, false).await.map(drop) });
}

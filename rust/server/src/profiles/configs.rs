//! Agent configs: the logins and settings folders of Claude Code, Codex and ACP agents that the profiles use.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::json;

use super::checks::{blank, blanked, refuse_while_running};
use super::{Moves, moves};
use crate::app::App;
use crate::contract::types::{Agent, AgentConfig, AgentConfigPatch, ConflictReason, NewAgentConfig};
use crate::error::{Res, conflict, invalid, not_found};
use crate::platform::config::expand;
use crate::platform::db::Tx;
use crate::platform::json;
use crate::platform::row::{Cols, Rows, json as to_json};
use crate::platform::text::{some, uuid};
use crate::platform::time;

/// The API address each config's own settings give, by its folder: read before a change, for what the clients are told.
#[derive(Default)]
pub struct Urls(Mutex<HashMap<String, Option<String>>>);

const SELECT: &str = "SELECT id, name, config_dir, agent, command, show_usage, restart_window, api_url, api_key IS NOT NULL AS has_api_key,
  management_key IS NOT NULL AS has_management_key, created_at FROM agent_configs";

/// As they are kept, without what their settings files say.
pub fn rows(c: &Connection) -> Res<Vec<AgentConfig>> {
    c.rows(&format!("{SELECT} ORDER BY name COLLATE NOCASE, created_at"), [])
}

pub fn get(c: &Connection, id: &str) -> Res<Option<AgentConfig>> {
    c.row(&format!("{SELECT} WHERE id = ?"), [id])
}

fn need(c: &Connection, id: &str) -> Res<AgentConfig> {
    get(c, id)?.ok_or_else(|| not_found("agent config", id))
}

pub fn ids(c: &Connection) -> Res<HashSet<String>> {
    Ok(c.list("SELECT id FROM agent_configs", [])?.into_iter().collect())
}

pub struct Keys {
    pub api_key: Option<String>,
    pub management_key: Option<String>,
}
pub fn keys(c: &Connection, id: &str) -> Res<Keys> {
    let key = |name: &str| c.one(&format!("SELECT {name} FROM agent_configs WHERE id = ?"), [id]);
    Ok(Keys { api_key: key("api_key")?, management_key: key("management_key")? })
}

pub fn settings_base_url(text: &str) -> Option<String> {
    let settings: serde_json::Value = json::from_str(text).ok()?;
    let url = settings["env"]["ANTHROPIC_BASE_URL"].as_str()?.trim();
    let rest = url.split_once("://").filter(|(s, _)| s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https"))?.1;
    (!rest.is_empty() && !rest.starts_with('/')).then(|| url.trim_end_matches('/').to_owned())
}

/// The folder a config's CLI keeps its settings and login in.
pub fn claude_dir(config_dir: &str, home: &str) -> String {
    expand(&some(config_dir).unwrap_or_else(|| "~/.claude".into()), home)
}

/// Reads the settings of every config's folder again, and of `more`. Outside the database, as it reads files.
pub fn refresh(app: &App, more: &[&str]) -> Res<()> {
    let mut dirs: Vec<String> = app.read(|t| t.list("SELECT DISTINCT config_dir FROM agent_configs", []))?;
    dirs.extend(more.iter().map(|d| (*d).to_owned()));
    let read = |dir: &String| {
        let file = Path::new(&claude_dir(dir, &app.config.home)).join("settings.json");
        std::fs::read_to_string(file).ok().and_then(|text| settings_base_url(&text))
    };
    let all = dirs.into_iter().map(|dir| (dir.clone(), read(&dir))).collect();
    *app.config_urls.0.lock().unwrap_or_else(PoisonError::into_inner) = all;
    Ok(())
}

fn wire(app: &App, mut row: AgentConfig) -> AgentConfig {
    let claude = row.agent == Agent::Claude;
    row.settings_api_url = if claude { app.config_urls.0.lock().unwrap_or_else(PoisonError::into_inner).get(&row.config_dir).cloned().flatten() } else { None };
    row.api_url = row.api_url.filter(|_| claude);
    row.command = row.command.filter(|_| row.agent == Agent::Acp);
    row
}

/// As the clients are told of them.
pub fn wired(app: &App, c: &Connection) -> Res<Vec<AgentConfig>> {
    Ok(rows(c)?.into_iter().map(|row| wire(app, row)).collect())
}

pub fn list(app: &App) -> Res<Vec<AgentConfig>> {
    refresh(app, &[])?;
    app.read(|t| wired(app, t))
}

/// Tells the clients of the profiles and configs as they are now.
pub fn emit_changed(app: &App, t: &Tx<'_>) -> Res<()> {
    t.emit(json!({"type": "profiles_changed", "profiles": super::all(t)?, "configs": wired(app, t)?}));
    Ok(())
}

fn api_url(given: &str) -> Res<Option<String>> {
    let Some(text) = some(given) else { return Ok(None) };
    let url = reqwest::Url::parse(&text).map_err(|_| invalid("api_url", "api_url isn't a URL"))?;
    if !["http", "https"].contains(&url.scheme()) || url.host_str().is_none_or(str::is_empty) {
        return Err(invalid("api_url", "api_url must be an http:// or https:// URL"));
    }
    Ok(Some(text.trim_end_matches('/').to_owned()))
}

/// The columns of a config's proxy, of those that were given.
fn proxy(url: &Option<Option<String>>, key: &Option<Option<String>>, management: &Option<Option<String>>) -> Res<Cols> {
    let mut cols = Cols::new();
    if let Some(url) = url {
        cols.put("api_url", api_url(url.as_deref().unwrap_or_default())?);
    }
    cols.put_given("api_key", &blanked(key));
    cols.put_given("management_key", &blanked(management));
    Ok(cols)
}
fn some_of(cols: &Cols) -> bool {
    cols.0.iter().any(|(_, v)| *v != rusqlite::types::Value::Null)
}

fn insert(t: &Tx<'_>, cols: Cols) -> Res<String> {
    let id = uuid();
    t.insert("agent_configs", &cols.set("id", &id).set("created_at", time::now()))?;
    Ok(id)
}

/// The Claude config of a folder, made when there is none.
pub fn for_dir(t: &Tx<'_>, name: &str, dir: &str) -> Res<String> {
    let dir = dir.trim();
    match t.one("SELECT id FROM agent_configs WHERE config_dir = ? AND agent = 'claude' ORDER BY created_at LIMIT 1", [dir])? {
        Some(id) => Ok(id),
        None => insert(t, Cols::new().set("name", name).set("config_dir", dir).set("agent", Agent::Claude)),
    }
}

pub fn create(app: &App, input: &NewAgentConfig) -> Res<AgentConfig> {
    let name = some(&input.name).ok_or_else(|| invalid("name", "name is required"))?;
    let agent = input.agent.unwrap_or(Agent::Claude);
    let proxy = proxy(&input.api_url, &input.api_key, &input.management_key)?;
    if agent != Agent::Claude && some_of(&proxy) {
        return Err(invalid("api_url", "a proxy is for Claude Code configs"));
    }
    let command = blanked(&input.command).flatten();
    if agent != Agent::Acp && command.is_some() {
        return Err(invalid("command", "a command line is for ACP agent configs"));
    }
    let dir = blank(input.config_dir.as_ref()).unwrap_or_default();
    refresh(app, &[&dir])?;
    app.tx(|t| {
        let mut cols = Cols::new().set("name", &name).set("config_dir", &dir).set("agent", agent).set("command", &command);
        cols.merge(proxy);
        let id = insert(t, cols)?;
        emit_changed(app, t)?;
        Ok(wire(app, need(t, &id)?))
    })
}

pub fn update(app: &App, id: &str, patch: &AgentConfigPatch) -> Res<AgentConfig> {
    let mut cols = proxy(&patch.api_url, &patch.api_key, &patch.management_key)?;
    if let Some(name) = &patch.name {
        cols.put("name", some(name).ok_or_else(|| invalid("name", "name is required"))?);
    }
    let dir = patch.config_dir.as_ref().map(|d| d.trim().to_owned());
    let command = blanked(&patch.command);
    cols.put_given("config_dir", &dir);
    cols.put_given("agent", &patch.agent);
    cols.put_given("command", &command);
    cols.put_given("show_usage", &patch.show_usage);
    cols.put_given("restart_window", &patch.restart_window);
    refresh(app, dir.as_deref().as_slice())?;
    app.tx(|t| {
        let current = need(t, id)?;
        let agent = patch.agent.unwrap_or(current.agent);
        let has_url = cols.get("api_url").map_or(current.api_url.is_some(), |v| *v != rusqlite::types::Value::Null);
        if agent != Agent::Claude && has_url {
            return Err(invalid("agent", "a proxy is for Claude Code configs; clear api_url first"));
        }
        if agent != Agent::Acp && command.as_ref().is_some_and(Option::is_some) {
            return Err(invalid("command", "a command line is for ACP agent configs"));
        }
        if agent != current.agent && t.count("SELECT COUNT(*) FROM tasks WHERE claude_config_id = ? AND session_id IS NOT NULL", [id])? > 0 {
            return Err(conflict(ConflictReason::HasSession, "threads have conversations in this config; add another config for the other agent"));
        }
        if agent != Agent::Acp && current.command.is_some() {
            cols.put("command", None::<String>);
        }
        t.update("agent_configs", id, &cols)?;
        emit_changed(app, t)?;
        Ok(wire(app, need(t, id)?))
    })
}

pub async fn delete(app: &App, id: &str) -> Res<()> {
    refresh(app, &[])?;
    let moved = app.tx(|t| {
        need(t, id)?;
        let running = t.count("SELECT COUNT(*) FROM tasks WHERE claude_config_id = ? AND running = 1", [id])?;
        refuse_while_running(running, |_| "agents are running with this config; stop them first".into())?;
        let before = super::all(t)?;
        forget(t, id)?;
        emit_changed(app, t)?;
        let after = super::all(t)?;
        Ok(after.iter().filter_map(|p| Some((p.id.clone(), moves(before.iter().find(|b| b.id == p.id)?, p)))).collect::<Vec<(String, Moves)>>())
    })?;
    for (profile, which) in moved {
        super::repick(app, &profile, which).await;
    }
    Ok(())
}

/// Deletes it, and takes it off every profile and project that has it.
fn forget(t: &Tx<'_>, id: &str) -> Res<()> {
    #[derive(Deserialize)]
    struct Has {
        id: String,
        ids: Vec<String>,
        assistant: Option<String>,
    }
    let agents: HashMap<String, Agent> = rows(t)?.into_iter().map(|c| (c.id, c.agent)).collect();
    t.run("DELETE FROM agent_configs WHERE id = ?", [id])?;
    for p in t.rows::<Has>("SELECT id, claude_config_ids AS ids, assistant_config_id AS assistant FROM profiles", [])? {
        if !p.ids.iter().any(|x| x == id) && p.assistant.as_deref() != Some(id) {
            continue;
        }
        let left: Vec<String> = p.ids.iter().filter(|x| *x != id).cloned().collect();
        t.run("UPDATE profiles SET claude_config_ids = ? WHERE id = ?", params![to_json(&left), p.id])?;
        let after = p.assistant.as_deref().filter(|a| *a != id);
        if super::assistant_agent_moved((&p.ids, p.assistant.as_deref()), (&left, after), &agents) {
            t.run("UPDATE profiles SET assistant_model = NULL, assistant_effort = NULL WHERE id = ?", [&p.id])?;
        }
    }
    t.run("UPDATE profiles SET assistant_config_id = NULL WHERE assistant_config_id = ?", [id])?;
    t.run("UPDATE profiles SET threads_config_id = NULL WHERE threads_config_id = ?", [id])?;
    for p in t.rows::<Has>("SELECT id, claude_config_ids AS ids, NULL AS assistant FROM projects WHERE claude_config_ids IS NOT NULL", [])? {
        if p.ids.iter().any(|x| x == id) {
            let left: Vec<&String> = p.ids.iter().filter(|x| *x != id).collect();
            let value = if left.is_empty() { None } else { to_json(&left) };
            t.run("UPDATE projects SET claude_config_ids = ? WHERE id = ?", params![value, p.id])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_settings_file_may_name_an_api() {
        let read = |url: &str| settings_base_url(&json!({"env": {"ANTHROPIC_BASE_URL": url}}).to_string());
        assert_eq!(read(" https://proxy.example/ ").as_deref(), Some("https://proxy.example"));
        assert_eq!(read("ftp://proxy.example"), None);
        assert_eq!(settings_base_url("{}"), None);
        assert_eq!(settings_base_url("not json"), None);
    }
}

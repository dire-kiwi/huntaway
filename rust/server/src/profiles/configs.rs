//! Agent configs (apps/server/src/profiles/AgentConfigs.ts): an agent's config folder on this host, Claude Code's,
//! Codex's or an ACP agent's (with its command line), and its proxy. The keys are write-only: the wire has only
//! whether they are set. Every write emits `profiles_changed`.

use huntaway_protocol::domain::{
    Agent, AgentConfig, AgentConfigPatch, ConflictReason, NewAgentConfig,
};
use huntaway_protocol::errors::RpcError;
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::json::Agent as StoredAgent;

use super::Profiles;
use super::checks::{conflict, invalid, refuse_while_running};
use crate::board::{self, Fail};

/// The proxy fields of a create or update, checked: a field left out is None (left as it is), one given is its value
/// (None to clear it).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Proxy {
    pub api_url: Option<Option<String>>,
    pub api_key: Option<Option<String>>,
    pub management_key: Option<Option<String>>,
}

impl Proxy {
    fn any_set(&self) -> bool {
        [&self.api_url, &self.api_key, &self.management_key]
            .iter()
            .any(|v| matches!(v, Some(Some(_))))
    }
}

/// Whether `text` starts with a URL scheme and a colon, as `/^[A-Za-z][A-Za-z0-9+.-]*:/`.
fn has_scheme(text: &str) -> bool {
    let mut bytes = text.bytes();
    if !bytes.next().is_some_and(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    for b in bytes {
        if b == b':' {
            return true;
        }
        if !(b.is_ascii_alphanumeric() || b == b'+' || b == b'.' || b == b'-') {
            return false;
        }
    }
    false
}

/// The proxy fields given, checked (`checkProxyFields`, the old `proxy_fields`): trimmed, blank cleared, the URL
/// http(s) without trailing slashes.
pub fn check_proxy_fields(
    api_url: &Option<Option<String>>,
    api_key: &Option<Option<String>>,
    management_key: &Option<Option<String>>,
) -> Result<Proxy, Fail> {
    let tidy = |v: &Option<Option<String>>| {
        v.as_ref()
            .map(|v| v.as_deref().map(str::trim).unwrap_or("").to_owned())
    };
    let cleared = |t: String| (!t.is_empty()).then_some(t);
    let url = match tidy(api_url) {
        Some(text) if !text.is_empty() => {
            let parsed = url::Url::parse(&text)
                .ok()
                .filter(|_| has_scheme(&text))
                .ok_or_else(|| invalid("api_url", "api_url isn't a URL"))?;
            if !["http", "https"].contains(&parsed.scheme())
                || parsed.host_str().unwrap_or("").is_empty()
            {
                return Err(invalid(
                    "api_url",
                    "api_url must be an http:// or https:// URL",
                ));
            }
            Some(Some(text.trim_end_matches('/').to_owned()))
        }
        other => other.map(cleared),
    };
    Ok(Proxy {
        api_url: url,
        api_key: tidy(api_key).map(cleared),
        management_key: tidy(management_key).map(cleared),
    })
}

/// A command line given (an ACP config's), trimmed, blank cleared; left out (None) is left as it is.
fn command_column(command: &Option<Option<String>>) -> Option<Option<String>> {
    command.as_ref().map(|c| {
        let t = c.as_deref().map(str::trim).unwrap_or("");
        (!t.is_empty()).then(|| t.to_owned())
    })
}

fn stored(agent: Agent) -> StoredAgent {
    StoredAgent::parse(agent.as_str()).unwrap_or(StoredAgent::Claude)
}

/// `NotFound("agent config", id)` (the RPC's for `AgentConfigNotFound`).
pub fn not_found(id: &str) -> Fail {
    Fail::Error(RpcError::not_found("agent config", id))
}

impl Profiles<'_> {
    /// The config as the wire has it.
    fn wire_config(&self, c: &rusqlite::Connection, id: &str) -> Result<AgentConfig, Fail> {
        let row = agent_config::get(c, id)?.ok_or_else(|| not_found(id))?;
        Ok(board::wire_configs(&[row], Some(self.home))?.remove(0))
    }

    /// `configs.create` (`AgentConfigs.create`).
    pub fn create_config(&self, input: &NewAgentConfig) -> Result<AgentConfig, Fail> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err(invalid("name", "name is required"));
        }
        let agent = input.agent.unwrap_or(Agent::Claude);
        let proxy = check_proxy_fields(&input.api_url, &input.api_key, &input.management_key)?;
        if agent != Agent::Claude && proxy.any_set() {
            return Err(invalid("api_url", "a proxy is for Claude Code configs"));
        }
        let command = command_column(&input.command).flatten();
        if agent != Agent::Acp && command.is_some() {
            return Err(invalid(
                "command",
                "a command line is for ACP agent configs",
            ));
        }
        let config_dir = input.config_dir.as_deref().map(str::trim).unwrap_or("");
        let id = uuid::Uuid::new_v4().to_string();
        self.db.tx(|tx| {
            let mut row = AgentConfigRow::new(&id, name, config_dir, now_timestamp());
            row.agent = stored(agent);
            row.command = command.clone();
            row.api_url = proxy.api_url.clone().flatten();
            row.api_key = proxy.api_key.clone().flatten();
            row.management_key = proxy.management_key.clone().flatten();
            agent_config::insert(tx, &row)?;
            self.emit_changed(tx)?;
            self.wire_config(tx, &id)
        })
    }

    /// `configs.update` (`AgentConfigs.update`): each field given is set.
    pub fn update_config(&self, id: &str, patch: &AgentConfigPatch) -> Result<AgentConfig, Fail> {
        let name = patch.name.as_deref().map(str::trim);
        let config_dir = patch.config_dir.as_deref().map(str::trim);
        let command = command_column(&patch.command);
        let proxy = check_proxy_fields(&patch.api_url, &patch.api_key, &patch.management_key)?;
        if name == Some("") {
            return Err(invalid("name", "name is required"));
        }
        self.db.tx(|tx| {
            let mut row = agent_config::get(tx, id)?.ok_or_else(|| not_found(id))?;
            let current_agent = Agent::parse(row.agent.as_str()).unwrap_or(Agent::Claude);
            // Only a Claude Code config has a proxy, nor can one that has a proxy become another agent's. Only an ACP
            // config has a command line; one that stops being an ACP config loses it.
            let agent = patch.agent.unwrap_or(current_agent);
            let url = proxy.api_url.clone().unwrap_or_else(|| row.api_url.clone());
            if agent != Agent::Claude && url.is_some() {
                return Err(invalid(
                    "agent",
                    "a proxy is for Claude Code configs; clear api_url first",
                ));
            }
            if agent != Agent::Acp && matches!(command, Some(Some(_))) {
                return Err(invalid("command", "a command line is for ACP agent configs"));
            }
            if agent != current_agent && agent_config::sessions(tx, id)? > 0 {
                return Err(conflict(
                    ConflictReason::HasSession,
                    "threads have conversations in this config; add another config for the other agent",
                ));
            }
            let had_command = row.command.is_some();
            if let Some(n) = name {
                row.name = n.to_owned();
            }
            if let Some(d) = config_dir {
                row.config_dir = d.to_owned();
            }
            row.agent = stored(agent);
            if let Some(c) = command.clone() {
                row.command = c;
            }
            if agent != Agent::Acp && had_command {
                row.command = None;
            }
            if let Some(v) = patch.show_usage {
                row.show_usage = v;
            }
            if let Some(v) = patch.restart_window {
                row.restart_window = v;
            }
            if let Some(v) = proxy.api_url.clone() {
                row.api_url = v;
            }
            if let Some(v) = proxy.api_key.clone() {
                row.api_key = v;
            }
            if let Some(v) = proxy.management_key.clone() {
                row.management_key = v;
            }
            agent_config::update(tx, &row)?;
            self.emit_changed(tx)?;
            self.wire_config(tx, id)
        })
    }

    /// `configs.delete` (`AgentConfigs.delete`): refused while agents run with it; takes it off every profile and
    /// project.
    pub fn delete_config(&self, id: &str) -> Result<(), Fail> {
        self.db.tx(|tx| {
            if agent_config::get(tx, id)?.is_none() {
                return Err(not_found(id));
            }
            refuse_while_running(agent_config::running(tx, id)?, |_| {
                "agents are running with this config; stop them first".into()
            })?;
            agent_config::delete(tx, id)?;
            self.emit_changed(tx)
        })
    }
}

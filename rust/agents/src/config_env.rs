//! What a `claude` the board starts with an agent config gets (agents/configEnv.ts; huntaway's db/profiles.ts `dir`
//! and `api_env`): its config folder, and its proxy. The board's own model calls ([`crate::titles`]) use them.

use std::path::Path;

use huntaway_store::rows::agent_config::AgentConfigRow;
use huntaway_store::rows::json::Agent;

use crate::json::js_trim;

/// The config folder, with the agent's default for an empty one, `~` expanded against `home`.
pub fn config_dir(config: &AgentConfigRow, home: &Path) -> String {
    let d = js_trim(&config.config_dir);
    let dir = if d.is_empty() {
        match config.agent {
            Agent::Codex => "~/.codex",
            Agent::Acp => "~/.gemini",
            _ => "~/.claude",
        }
    } else {
        d
    };
    let home = home.display().to_string();
    if dir == "~" {
        home
    } else if let Some(rest) = dir.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else {
        dir.to_owned()
    }
}

/// An ACP agent's home (HE-69): its config folder, when set, as `GEMINI_HOME`; blank is the agent's own, and no
/// variable.
pub fn acp_home_env(config: &AgentConfigRow, home: &Path) -> Vec<(String, String)> {
    if config.agent != Agent::Acp || js_trim(&config.config_dir).is_empty() {
        return vec![];
    }
    vec![("GEMINI_HOME".into(), config_dir(config, home))]
}

/// What a `claude` started with this config gets in its environment to go through its proxy (`api_url`): nothing
/// without one. ANTHROPIC_API_KEY is emptied, as Claude Code would send it to the proxy instead of the proxy's key.
/// `api_key` is the config's key.
pub fn api_env(config: &AgentConfigRow, api_key: Option<&str>) -> Vec<(String, String)> {
    let Some(url) = config
        .api_url
        .as_deref()
        .filter(|u| config.agent == Agent::Claude && !js_trim(u).is_empty())
    else {
        return vec![];
    };
    vec![
        (
            "ANTHROPIC_BASE_URL".into(),
            js_trim(url).trim_end_matches('/').to_owned(),
        ),
        (
            "ANTHROPIC_AUTH_TOKEN".into(),
            api_key.unwrap_or("").to_owned(),
        ),
        ("ANTHROPIC_API_KEY".into(), String::new()),
    ]
}

/// The environment of a one-off `claude -p` with this config: its folder and its proxy.
pub fn claude_call_env(config: &AgentConfigRow, home: &Path) -> Vec<(String, String)> {
    let mut env = vec![("CLAUDE_CONFIG_DIR".to_owned(), config_dir(config, home))];
    env.extend(api_env(config, config.api_key.as_deref()));
    env
}

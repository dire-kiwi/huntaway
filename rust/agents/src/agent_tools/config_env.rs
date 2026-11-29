//! What a `claude` the board starts with an agent config gets (`configEnv.ts`): its config folder, and its proxy.

use huntaway_store::rows::agent_config::AgentConfigRow;
use huntaway_store::rows::json::Agent;

use crate::json::js_trim;

/// The config folder, with the agent's default for an empty one, `~` expanded against `home`.
pub fn config_dir(config: &AgentConfigRow, home: &str) -> String {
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
    if dir == "~" {
        home.to_owned()
    } else if let Some(rest) = dir.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else {
        dir.to_owned()
    }
}

/// An ACP agent's home (HE-69): its config folder, when set, as `GEMINI_HOME`.
pub fn acp_home_env(config: &AgentConfigRow, home: &str) -> Vec<(String, String)> {
    if config.agent != Agent::Acp || js_trim(&config.config_dir).is_empty() {
        return vec![];
    }
    vec![("GEMINI_HOME".into(), config_dir(config, home))]
}

/// What a `claude` started with this config gets to go through its proxy: nothing without one. `api_key` is the
/// config's key, revealed.
pub fn api_env(config: &AgentConfigRow, api_key: Option<&str>) -> Vec<(String, String)> {
    let url = match &config.api_url {
        Some(u) if config.agent == Agent::Claude && !js_trim(u).is_empty() => u,
        _ => return vec![],
    };
    vec![
        (
            "ANTHROPIC_BASE_URL".into(),
            js_trim(url).trim_end_matches('/').to_owned(),
        ),
        (
            "ANTHROPIC_AUTH_TOKEN".into(),
            api_key.unwrap_or_default().to_owned(),
        ),
        ("ANTHROPIC_API_KEY".into(), String::new()),
    ]
}

/// The environment of a one-off `claude -p` with this config: its folder and its proxy.
pub fn claude_call_env(
    config: &AgentConfigRow,
    api_key: Option<&str>,
    home: &str,
) -> Vec<(String, String)> {
    let mut env = vec![("CLAUDE_CONFIG_DIR".into(), config_dir(config, home))];
    env.extend(api_env(config, api_key));
    env
}

//! The logins agents run with (`ClaudeConfigs` in apps/web/src/components/settings and `agentInfo` in
//! packages/client/src/logic.ts).

use crate::model::Config;

/// What an agent is called, and where it keeps its login unless a config says otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Agent {
    pub id: &'static str,
    pub label: &'static str,
    pub short: &'static str,
    pub dir: &'static str,
    /// What a config's directory is passed as.
    pub env: &'static str,
}

pub const AGENTS: [Agent; 3] = [
    Agent { id: "claude", label: "Claude Code", short: "Claude", dir: "~/.claude", env: "CLAUDE_CONFIG_DIR" },
    Agent { id: "codex", label: "Codex", short: "Codex", dir: "~/.codex", env: "CODEX_HOME" },
    Agent { id: "acp", label: "ACP agent (Antigravity)", short: "ACP", dir: "~/.gemini", env: "GEMINI_HOME" },
];

/// What an ACP agent is when its config names none: Google's Antigravity CLI.
pub const ACP: &str = "agy acp";

pub fn agent(id: &str) -> Agent {
    AGENTS.into_iter().find(|a| a.id == id).unwrap_or(AGENTS[0])
}

pub fn agent_of(c: &Config) -> Agent {
    agent(&c.agent)
}

/// A config by its name, and its agent's when that isn't Claude.
pub fn named(c: &Config) -> String {
    let a = agent_of(c);
    if a.id == "claude" { c.name.clone() } else { format!("{} ({})", c.name, a.short) }
}

pub fn dir(c: &Config) -> &str {
    c.config_dir.as_deref().filter(|d| !d.is_empty()).unwrap_or(agent_of(c).dir)
}

pub fn command(c: &Config) -> &str {
    c.command.as_deref().map(str::trim).filter(|c| !c.is_empty()).unwrap_or(ACP)
}

/// The proxy its agents' requests go to.
pub fn proxy(c: &Config) -> Option<&str> {
    let urls = [&c.api_url, &c.settings_api_url].into_iter().flatten();
    urls.map(String::as_str).find(|u| agent_of(c).id == "claude" && !u.is_empty())
}

/// Google's agent: the one of those that speak ACP that says what is left of its plan.
pub fn is_antigravity(c: &Config) -> bool {
    let words = command(c).trim_start();
    // A program can be in quotes, with spaces in its path.
    let program = match words.chars().next() {
        Some(q @ ('"' | '\'')) => words[1..].split(q).next(),
        _ => words.split_whitespace().next(),
    };
    c.agent == "acp" && program.and_then(|p| p.rsplit('/').next()).is_some_and(|p| matches!(p, "agy" | "antigravity"))
}

/// Where a new config of `agent` goes, for the profile called `name`.
pub fn default_dir(agent: &str, name: Option<&str>) -> String {
    let base = self::agent(agent).dir;
    match name {
        _ if agent == "acp" => String::new(),
        None => base.to_owned(),
        Some(name) => {
            let mut slug = String::new();
            for c in name.to_lowercase().chars() {
                if c.is_ascii_alphanumeric() {
                    slug.push(c);
                } else if !slug.ends_with('-') {
                    slug.push('-');
                }
            }
            format!("{base}-{slug}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acp(command: &str) -> Config {
        Config { agent: "acp".into(), command: Some(command.into()), ..Config::default() }
    }

    #[test]
    fn a_config_is_where_its_agent_is_unless_it_says_so() {
        let codex = Config { agent: "codex".into(), name: "Work".into(), ..Config::default() };
        assert_eq!((dir(&codex), named(&codex).as_str()), ("~/.codex", "Work (Codex)"));
        let own = Config { config_dir: Some("~/x".into()), agent: "claude".into(), name: "Home".into(), ..Config::default() };
        assert_eq!((dir(&own), named(&own).as_str()), ("~/x", "Home"));
        assert_eq!(default_dir("claude", Some("My  Work!")), "~/.claude-my-work-");
        assert_eq!((default_dir("codex", None), default_dir("acp", Some("a"))), ("~/.codex".into(), String::new()));
    }

    #[test]
    fn a_proxy_is_its_own_or_its_settings() {
        let mut c = Config { agent: "claude".into(), settings_api_url: Some("http://b".into()), ..Config::default() };
        assert_eq!(proxy(&c), Some("http://b"));
        c.api_url = Some("http://a".into());
        assert_eq!(proxy(&c), Some("http://a"));
        c.agent = "codex".into();
        assert_eq!(proxy(&c), None);
    }

    #[test]
    fn googles_agent_is_told_by_its_program() {
        assert!(is_antigravity(&acp("")) && is_antigravity(&acp("/opt/bin/agy acp")) && is_antigravity(&acp("\"/my apps/antigravity\" acp")));
        assert!(!is_antigravity(&acp("gemini --acp")) && !is_antigravity(&Config::default()));
    }
}

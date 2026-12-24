//! The agents' CLIs.

pub mod access;
pub mod approvals;
pub mod claude;
pub mod context;
pub mod models;
pub mod prompt;
pub mod rules;
pub mod stack_titles;
pub mod titles;
pub mod tokens;
pub mod tools;

use crate::app::Inner;
use crate::contract::types::{Agent, AgentConfig, TaskSkill, UsageLimit};
use crate::platform::text::words;

pub use access::BOARD_SERVERS;

/// Whether an ACP config's agent is Antigravity, which has settings and limits of its own.
pub fn is_antigravity(config: &AgentConfig) -> bool {
    let words = words(config.command.as_deref().unwrap_or_default());
    let program = words.first().map_or("agy", String::as_str);
    config.agent == Agent::Acp && matches!(program.rsplit('/').next(), Some("agy" | "antigravity"))
}

/// A config's plan and how much of its limits is used, from its CLI.
#[allow(clippy::unused_async, reason = "Codex and Antigravity are asked, once they are ported")]
pub async fn limits(_app: &Inner, config: &AgentConfig) -> Result<(Option<String>, Vec<UsageLimit>), String> {
    let name = if config.agent == Agent::Codex { "Codex" } else { "Antigravity" };
    Err(format!("{name}'s usage can't be read here yet"))
}

/// The ids of the models a config offers, of an agent that is asked for them.
#[allow(clippy::unused_async, reason = "Codex and the ACP agents are asked, once they are ported")]
pub async fn offered(_app: &Inner, config: &AgentConfig) -> Result<Vec<String>, String> {
    Err(format!("{}'s models can't be read here yet", config.name))
}

/// The skills Codex finds for a folder.
#[allow(clippy::unused_async, reason = "Codex is asked, once it is ported")]
pub async fn codex_skills(_app: &Inner, _config: &AgentConfig, _cwd: &str) -> Result<Vec<TaskSkill>, String> {
    Err("Codex's skills can't be read here yet".into())
}

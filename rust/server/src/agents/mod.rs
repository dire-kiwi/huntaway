//! The agents' CLIs.

pub mod access;
pub mod acp;
pub mod adapter;
pub mod approvals;
pub mod claude;
pub mod codex;
pub mod context;
pub mod models;
pub mod prompt;
pub mod rules;
pub mod stack_titles;
pub mod titles;
pub mod tokens;
pub mod tools;
pub mod usage_window;

use crate::app::Inner;
use crate::contract::types::{Agent, AgentConfig, AgentModel, UsageLimit};

pub use access::BOARD_SERVERS;

/// Whether an ACP config's agent is Antigravity, which has settings and limits of its own.
pub fn is_antigravity(config: &AgentConfig) -> bool {
    let (program, _) = acp::command_line(config.command.as_deref());
    config.agent == Agent::Acp && matches!(program.rsplit('/').next(), Some("agy" | "antigravity"))
}

/// A config's plan and how much of its limits is used, from its CLI.
pub async fn limits(app: &Inner, config: &AgentConfig) -> Result<(Option<String>, Vec<UsageLimit>), String> {
    match config.agent {
        Agent::Codex => codex::queries::used(app, config).await,
        _ => acp::queries::used(app, config).await,
    }
}

/// The models a config offers, of an agent that is asked for them.
pub async fn offered(app: &Inner, config: &AgentConfig) -> Result<Vec<AgentModel>, String> {
    match config.agent {
        Agent::Claude => Ok(vec![]),
        Agent::Codex => codex::queries::models(app, config).await,
        Agent::Acp => acp::queries::models(app, config).await,
    }
}

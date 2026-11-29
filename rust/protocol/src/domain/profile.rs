//! A profile (packages/contracts/src/profile.ts) and an agent config (agentConfig.ts).

use serde::{Deserialize, Serialize};

use super::nullable;
use super::project::Reviewer;

/// One person's board on a host, with its own agent logins. Its Asana token is never sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub claude_config_ids: Vec<String>,
    pub default_model: Option<String>,
    #[serde(
        default,
        deserialize_with = "nullable::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_output_style: Option<Option<String>>,
    pub agent_access: Vec<String>,
    pub github_account: Option<String>,
    pub clone_dir: Option<String>,
    pub asana_user: Option<String>,
    pub asana_enabled: bool,
    pub limit_wait: bool,
    pub limit_switch: bool,
    pub reviewers: Vec<Reviewer>,
    pub summarizers: Vec<Reviewer>,
    pub merge_approval: bool,
    pub require_pr_approval: bool,
    pub assistant_host: Option<String>,
    pub assistant_config_id: Option<String>,
    pub threads_config_id: Option<String>,
    pub telemetry: bool,
    pub telemetry_titles: bool,
    pub tint: Option<String>,
    pub created_at: String,
}

/// The agent CLI that runs a config's threads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Agent {
    Claude,
    Codex,
    Acp,
}

/// An agent's config folder (its login, settings and history) on a host. Its proxy keys are never sent: only whether
/// it has them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentConfig {
    pub id: String,
    pub name: String,
    pub config_dir: String,
    pub agent: Agent,
    #[serde(
        default,
        deserialize_with = "nullable::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub command: Option<Option<String>>,
    pub show_usage: bool,
    pub restart_window: bool,
    pub api_url: Option<String>,
    pub settings_api_url: Option<String>,
    pub has_api_key: bool,
    pub has_management_key: bool,
    pub created_at: String,
}

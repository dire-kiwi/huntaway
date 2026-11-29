//! A host's agent defaults and settings (packages/contracts/src/host.ts, `HostSettings`).

use serde::{Deserialize, Serialize};

use super::nullable;
use super::task::PermissionMode;

/// The efforts a host, profile or reviewer default may be (`HostEffort`).
pub const HOST_EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The experiments this build knows (contracts' experiments.ts), in its order; each is on when the setting
/// `experiment_<id>` is `true`.
pub const EXPERIMENTS: [&str; 6] = [
    "fold_turns",
    "draft_cards",
    "check_ins",
    "a2ui",
    "code_mode",
    "learning",
];

/// A TUI program offered as a shortcut in task terminals.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerminalTool {
    pub id: String,
    pub name: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostSettings {
    pub default_model: Option<String>,
    /// One of [`HOST_EFFORTS`].
    pub default_effort: Option<String>,
    pub default_permission_mode: Option<PermissionMode>,
    pub scratch_host: Option<String>,
    pub terminal_tools: Vec<TerminalTool>,
    pub public_url: Option<String>,
    pub release_prereleases: bool,
    #[serde(
        default,
        deserialize_with = "nullable::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub socks_proxy: Option<Option<String>>,
    pub settings_sync: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experiments: Option<Vec<String>>,
    /// `projects` or `access`; absent from hosts before HE-46.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

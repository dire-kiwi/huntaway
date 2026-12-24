//! What a Codex run is started with (`codex.json`), and what that makes of a thread's settings.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::agents::rules::Rules;
use crate::contract::types::PermissionMode;

/// The permission profile of a reviewer that may write to some folders only.
pub const REVIEW_PROFILE: &str = "huntaway-review";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spec {
    pub cwd: String,
    pub thread_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub approval_policy: String,
    pub approvals_reviewer: String,
    pub sandbox: String,
    pub plan: bool,
    pub compact: bool,
    pub developer_instructions: String,
    pub input: bool,
    pub writable_roots: Vec<String>,
    /// What a reviewer may read and write, by path.
    pub filesystem: BTreeMap<String, String>,
    pub skills_dir: Option<String>,
    pub approved_mcp_servers: Vec<String>,
    pub disabled_mcp_tools: BTreeMap<String, Vec<String>>,
    /// Whether the board asks about a run's waits itself.
    pub review_waits: bool,
    pub requests_on_output: bool,
    /// The board's tools as the thread's own.
    pub board_tools: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revert_before_turn: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_rules: Option<Rules>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub config_overrides: Vec<String>,
}

/// What Codex asks about, who answers it, and what it may write to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub approval: &'static str,
    pub reviewer: &'static str,
    pub sandbox: &'static str,
}
const fn policy(approval: &'static str, reviewer: &'static str, sandbox: &'static str) -> Policy {
    Policy { approval, reviewer, sandbox }
}
impl Policy {
    pub const fn of(mode: PermissionMode, review: bool) -> Self {
        match mode {
            PermissionMode::BypassPermissions => policy("never", "user", "danger-full-access"),
            _ if review => policy("never", "user", "read-only"),
            PermissionMode::DontAsk => policy("never", "user", "workspace-write"),
            PermissionMode::AcceptEdits => policy("on-request", "user", "workspace-write"),
            PermissionMode::Auto => policy("on-request", "auto_review", "workspace-write"),
            PermissionMode::Plan => policy("untrusted", "user", "read-only"),
            PermissionMode::Default => policy("untrusted", "user", "workspace-write"),
        }
    }
}

impl Spec {
    pub fn uses_profile(&self) -> bool {
        self.sandbox == "read-only" && !self.filesystem.is_empty()
    }
    /// What a thread is started or gone on with.
    pub fn thread_params(&self, cwd: &str, servers: &Map<String, Value>) -> Value {
        let mut config = json!({"mcp_servers": servers, "tools.update_plan.enabled": true});
        let mut out = json!({
            "cwd": cwd,
            "approvalPolicy": self.approval_policy,
            "approvalsReviewer": self.approvals_reviewer,
            "developerInstructions": self.developer_instructions,
        });
        if self.uses_profile() {
            let mut files = json!({":tmpdir": "write", ":slash_tmp": "write"});
            for (path, access) in &self.filesystem {
                files[path] = json!(access);
            }
            config["default_permissions"] = json!(REVIEW_PROFILE);
            config["permissions"] = json!({REVIEW_PROFILE: {"extends": ":read-only", "filesystem": files, "network": {"enabled": true}}});
        } else {
            config["sandbox_workspace_write"] = json!({"network_access": true});
            if !self.writable_roots.is_empty() {
                config["sandbox_workspace_write"]["writable_roots"] = json!(self.writable_roots);
            }
            out["sandbox"] = json!(self.sandbox);
        }
        out["config"] = config;
        if let Some(model) = &self.model {
            out["model"] = json!(model);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reviewers_files_are_a_profile() {
        let files = BTreeMap::from([("/repo".to_owned(), "read".to_owned()), ("/cache".to_owned(), "write".to_owned())]);
        let spec = Spec { sandbox: "read-only".into(), filesystem: files, ..Spec::default() };
        let made = spec.thread_params("/repo", &Map::new());
        assert_eq!((made.get("sandbox"), &made["config"]["default_permissions"]), (None, &json!(REVIEW_PROFILE)));
        let files = &made["config"]["permissions"][REVIEW_PROFILE]["filesystem"];
        assert_eq!(*files, json!({":tmpdir": "write", ":slash_tmp": "write", "/repo": "read", "/cache": "write"}));
        let plain = Spec { sandbox: "workspace-write".into(), writable_roots: vec!["/x".into()], model: Some("m".into()), ..Spec::default() };
        let made = plain.thread_params("/repo", &Map::new());
        assert_eq!((&made["sandbox"], &made["model"]), (&json!("workspace-write"), &json!("m")));
        assert_eq!(made["config"]["sandbox_workspace_write"], json!({"network_access": true, "writable_roots": ["/x"]}));
    }
}

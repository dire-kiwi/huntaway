//! A project (packages/contracts/src/project.ts) and what `projects.list` and `projects.get` take.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::nullable;
use super::task::PermissionMode;

/// A reviewer or a summarizer: which config, model and effort, and optionally its name, skills and prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reviewer {
    pub claude_config_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

/// A project: a folder on this host and the settings its tasks inherit. Fields in the contract's order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub key: String,
    pub former_keys: Vec<String>,
    pub repo_path: String,
    pub scratch_path: String,
    pub worktrees_root: String,
    pub base_branch: Option<String>,
    pub setup_script: String,
    pub teardown_script: String,
    pub copy_files: String,
    pub link_folders: String,
    pub status_script: String,
    /// A script per status (`Schema.Record(Status, Schema.optional(Schema.String))`), in the order stored.
    pub status_scripts: Map<String, Value>,
    pub use_worktrees: bool,
    pub is_git: bool,
    pub has_commits: bool,
    pub setup_task_id: Option<String>,
    pub permission_mode: Option<PermissionMode>,
    pub model: Option<String>,
    #[serde(
        default,
        deserialize_with = "nullable::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub output_style: Option<Option<String>>,
    pub claude_config_ids: Option<Vec<String>>,
    pub auto_review: bool,
    pub done_when_merged: bool,
    pub use_workflows: bool,
    pub pull_requests: bool,
    pub review_rounds: i64,
    pub reviewers: Vec<Reviewer>,
    pub auto_summary: bool,
    pub summarizers: Vec<Reviewer>,
    pub merge_approval: Option<bool>,
    pub require_pr_approval: Option<bool>,
    pub start_prompt: Option<String>,
    pub review_prompt: Option<String>,
    pub merge_prompt: Option<String>,
    pub group_name: Option<String>,
    pub archived_at: Option<String>,
    pub github_account: Option<String>,
    /// `off`, `failures` or `all`.
    pub watch_pull_requests: String,
    pub pr_preview_url: Option<String>,
    pub created_at: String,
}

/// `projects.list`'s payload: a profile's projects; `archived: true` lists its archived ones instead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectsList {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
}

/// `projects.get`'s payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectsGet {
    pub id: String,
}

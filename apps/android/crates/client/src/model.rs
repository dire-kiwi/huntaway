//! The board's wire shapes, as much of them as the apps show (packages/contracts/src). Everything is lenient: a field a
//! newer host adds is ignored and one an older host leaves out has a default, so one odd task never blanks the board.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type Str = std::sync::Arc<str>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Backlog,
    Todo,
    InProgress,
    NeedsAttention,
    InReview,
    ReadyForMerge,
    Done,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrChecks {
    pub outcome: String,
    pub more_failed: u32,
    pub pending: u32,
    pub passed: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Todo {
    pub text: String,
    /// `pending`, `in_progress` or `completed`.
    pub status: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentWait {
    pub reason: Option<String>,
    pub since: String,
    pub until: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackgroundWork {
    pub idle: bool,
}

/// A message for a running agent that it hasn't read yet (`Steer`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Steer {
    pub id: String,
    pub text: String,
    pub from_agent: bool,
    pub written: bool,
}

/// A task, as `Task` in packages/contracts/src/task.ts. `host_id` is added by the client.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Task {
    pub host_id: String,
    pub id: String,
    pub profile_id: String,
    pub project_id: Option<String>,
    /// `task` or `review`.
    pub kind: String,
    /// The task a review or a subtask belongs to.
    pub parent_id: Option<String>,
    pub task_type: Option<String>,
    pub key: String,
    pub position: f64,
    pub title: String,
    pub description: String,
    pub status: Status,
    /// How a done task ended: `done`, `not_done` or `wont_fix`.
    pub resolution: Option<String>,
    pub done_at: Option<String>,
    pub attention_reason: Option<String>,
    pub pr_url: Option<String>,
    pub pr_checks: Option<PrChecks>,
    pub todos: Vec<Todo>,
    pub starred: bool,
    pub cost_usd: f64,
    pub waiting: bool,
    /// The agent's session, once it has one.
    pub session_id: Option<String>,
    pub running: bool,
    pub run_started_at: Option<String>,
    pub steerable: bool,
    pub agent_wait: Option<AgentWait>,
    pub background_work: Option<BackgroundWork>,
    pub queued_message: Option<String>,
    pub steering: Vec<Steer>,
    pub model: Option<String>,
    /// `default`, `acceptEdits`, `plan`, `auto` or `bypassPermissions`; the project's own when there is none.
    pub permission_mode: Option<String>,
    pub claude_config_id: Option<String>,
    pub branch: Option<String>,
    /// What its branch goes into, when it isn't the project's own.
    pub base_branch: Option<String>,
    pub worktree_path: Option<String>,
    pub merging: bool,
    pub review_unread: bool,
    pub detail_omitted: bool,
    pub created_at: String,
    pub updated_at: String,
    pub last_activity_at: String,
    /// The project whose assistant this thread is.
    pub assistant_project_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub host_id: String,
    pub id: String,
    pub name: String,
    /// The host its assistant was put on, when it isn't the profile's own.
    pub assistant_host: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Project {
    pub host_id: String,
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub key: String,
    pub repo_path: String,
    pub base_branch: Option<String>,
    /// The group it is listed under.
    pub group_name: Option<String>,
    pub permission_mode: Option<String>,
}

/// A login an agent runs with (`AgentConfig` in packages/contracts/src/agentConfig.ts).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Config {
    pub host_id: String,
    pub id: String,
    pub name: String,
    /// `claude`, `codex` or `acp`.
    pub agent: String,
}

/// A computer the hub knows (`Host` in packages/contracts/src/host.ts).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Host {
    pub id: String,
    pub name: String,
    pub local: bool,
    pub connected: bool,
    pub status: String,
    pub status_reason: Option<String>,
    pub protocol: Option<i64>,
    pub version: Option<String>,
    /// What its tasks' agents ask before doing, unless their project or they say otherwise. From the host's own settings.
    pub default_permission_mode: Option<String>,
    /// False on a host that runs no agents.
    pub agents: Option<bool>,
}

/// How this app's session with one host is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Session {
    #[default]
    Connecting,
    Live,
    Offline(String),
    Unauthorized,
    NeedsUpdate,
}

/// `PendingPermission`: a prompt an agent waits on (`permissions.pending`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Prompt {
    pub host_id: String,
    pub id: String,
    pub task_id: String,
    pub tool_name: String,
    pub input: Value,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolResult {
    pub content: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileChange {
    pub path: String,
    /// `add`, `update` or `delete`.
    pub kind: String,
    pub diff: Option<String>,
}

/// One item of a thread (packages/contracts/src/thread/Item.ts), flat: `kind_of` says which it is and the fields of the
/// others are empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub id: String,
    /// `user_message`, `assistant_message`, `reasoning`, `tool_call`, `compaction`, `notice` or `turn_result`.
    #[serde(rename = "type")]
    pub kind_of: String,
    pub parent_id: Option<String>,
    pub created_at: Option<String>,
    pub metadata: Value,
    pub text: String,
    pub name: String,
    pub kind: String,
    pub input: Value,
    pub status: String,
    pub result: Option<ToolResult>,
    pub title: Option<String>,
    pub command: Option<String>,
    pub path: Option<String>,
    pub changes: Vec<FileChange>,
    pub query: Option<String>,
    pub url: Option<String>,
    pub server: Option<String>,
    pub level: String,
    pub code: Option<String>,
    /// More of a notice, for who asks.
    pub detail: Option<String>,
    /// A user's message the agent read in the middle of its turn.
    pub steered: bool,
    /// What a compaction kept, why it was, and how long the conversation had been.
    pub summary: Option<String>,
    pub trigger: Option<String>,
    pub tokens_before: Option<f64>,
    pub duration_ms: Option<f64>,
    pub ok: bool,
    pub interrupted: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Resolution {
    /// `allow`, `deny`, `answer` or `cancel`.
    pub outcome: String,
    pub message: Option<String>,
    /// By question.
    pub answers: HashMap<String, Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct QuestionOption {
    pub label: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Question {
    pub id: String,
    pub question: String,
    pub header: Option<String>,
    pub options: Vec<QuestionOption>,
    pub multi_select: bool,
    pub allow_other: bool,
    pub secret: bool,
}

/// What an agent asks in its thread (packages/contracts/src/thread/Request.ts), flat like [`Item`].
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Request {
    pub id: String,
    /// `permission`, `question` or `plan`.
    #[serde(rename = "type")]
    pub kind_of: String,
    pub tool_call_id: Option<String>,
    pub parent_id: Option<String>,
    pub resolution: Option<Resolution>,
    pub created_at: Option<String>,
    pub metadata: Value,
    pub name: String,
    pub kind: String,
    pub server: Option<String>,
    pub input: Value,
    pub title: Option<String>,
    pub plan: String,
    pub questions: Vec<Question>,
}

/// A plugin and where it shows itself (`PluginInfo` in packages/contracts/src/plugin.ts).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub nav: Option<PluginNav>,
    /// It has a page for a task.
    pub task: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PluginNav {
    pub title: String,
}

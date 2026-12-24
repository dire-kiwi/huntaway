//! The board's wire shapes, as much of them as the apps show (packages/contracts/src). Everything is lenient: a field a
//! newer host adds is ignored and one an older host leaves out has a default, so one odd task never blanks the board.

use std::collections::{BTreeMap, HashMap};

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
pub struct FailedCheck {
    pub name: String,
    pub conclusion: String,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrChecks {
    /// The pull request they are of: the task's may have become another since.
    pub url: String,
    /// The commit they ran on, and when they were read as they are first.
    pub head: String,
    pub since: String,
    pub outcome: String,
    pub failed: Vec<FailedCheck>,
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
    pub tasks: Vec<WaitTask>,
    pub command: Option<String>,
    pub pull_request: Option<WaitPr>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaitTask {
    pub id: String,
    pub key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaitPr {
    pub url: String,
    pub repo: String,
    pub number: u64,
    /// `checks_failed`, `checks_passed`, `comments` or `conflicts`.
    pub events: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackgroundWork {
    pub idle: bool,
    pub tasks: Vec<BackgroundItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackgroundItem {
    pub id: Option<String>,
    /// `shell`, `subagent` or `other`.
    pub kind: String,
    pub description: Option<String>,
    pub command: Option<String>,
    pub since: Option<String>,
    /// The agent waits for it.
    pub waited: bool,
}

/// `StartFrom`, flat: `kind_of` says which of the others it has.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StartFrom {
    /// `branch`, `task`, `pull_request` or `commit`.
    #[serde(rename = "type")]
    pub kind_of: String,
    pub branch: Option<String>,
    pub task_id: Option<String>,
    pub number: Option<u64>,
    pub repo: Option<String>,
    pub commit: Option<String>,
}

/// A page of another service that is about the task (`ExternalLink`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExternalLink {
    pub provider: String,
    pub id: String,
    pub url: String,
    pub title: String,
}

/// Work the agent keeps an eye on (`TrackedItem`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackedItem {
    pub id: String,
    pub title: String,
    pub note: Option<String>,
    /// `working`, `waiting_user`, `waiting_task`, `done` or `failed`.
    pub status: String,
    pub task_id: Option<String>,
    pub task_key: Option<String>,
    pub url: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// How full the agent's context is (`Context`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Context {
    pub tokens: u64,
    pub max_tokens: Option<u64>,
    pub compact_at: Option<u64>,
    pub model: Option<String>,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rewind {
    pub turn: i64,
    pub message_id: i64,
}

/// The model a run went on with when its own wouldn't (`ModelFallback`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelFallback {
    pub from: String,
    pub to: String,
    /// `refusal` or `error`.
    pub reason: String,
    pub at: String,
}

/// A server its agent left listening (`TaskServer`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskServer {
    pub port: u16,
    pub address: String,
    pub pid: i64,
    pub pgid: i64,
    pub command: String,
    pub since: String,
    pub detached: bool,
    pub forwarded: Option<String>,
}

/// An automatic review and what each of its reviewers found (`Review`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Review {
    pub thread_id: String,
    /// `running`, `passed`, `issues`, `failed` or `stopped`.
    pub state: String,
    pub head: Option<String>,
    pub summary: Option<String>,
    pub issues: Vec<String>,
    pub verdict: Option<String>,
    pub fixes: u32,
    pub extra_rounds: u32,
    pub updated_at: String,
    pub started_at: Option<String>,
    pub reviewers: Vec<ReviewerRun>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewerRun {
    pub thread_id: String,
    pub label: String,
    pub state: String,
    pub summary: Option<String>,
    pub issues: Vec<String>,
    pub verdict: Option<String>,
}

/// What an agent wrote about the task's changes (`ChangeSummary`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChangeSummary {
    pub thread_id: String,
    pub label: String,
    pub name: Option<String>,
    /// `running`, `done`, `failed` or `stopped`.
    pub state: String,
    pub head: Option<String>,
    pub text: Option<String>,
    pub skills: Vec<String>,
    /// It was asked by words of the project's own.
    pub custom_prompt: bool,
    pub updated_at: String,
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
    /// `plan`, `artifact` or `diagram`: what its documents are.
    pub labels: Vec<String>,
    /// The group of projects a group task plans for.
    pub group_name: Option<String>,
    pub number: u64,
    pub key: String,
    pub pen_id: Option<String>,
    pub fanout_id: Option<String>,
    /// The task whose agent made it.
    pub created_by: Option<String>,
    /// The first task of the set it is in.
    pub lead_id: Option<String>,
    pub work_dir: Option<String>,
    pub position: f64,
    pub title: String,
    /// It was set by hand, so it doesn't follow the messages.
    pub title_pinned: bool,
    pub description: String,
    pub status: Status,
    /// How a done task ended: `done`, `not_done` or `wont_fix`.
    pub resolution: Option<String>,
    pub done_at: Option<String>,
    pub attention_reason: Option<String>,
    pub pr_url: Option<String>,
    pub pr_checks: Option<PrChecks>,
    pub preview_url: Option<String>,
    pub external_links: Vec<ExternalLink>,
    pub tracked: Vec<TrackedItem>,
    pub context: Option<Context>,
    pub document_at: Option<String>,
    pub remind_at: Option<String>,
    /// What to be reminded of.
    pub reminder: Option<String>,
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
    /// When the usage limit that stopped its agent is over.
    pub limit_reset_at: Option<String>,
    pub model_fallback: Option<ModelFallback>,
    pub servers: Vec<TaskServer>,
    pub queued_message: Option<String>,
    pub steering: Vec<Steer>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub output_style: Option<String>,
    /// `default`, `acceptEdits`, `plan`, `auto` or `bypassPermissions`; the project's own when there is none.
    pub permission_mode: Option<String>,
    pub claude_config_id: Option<String>,
    /// The tools its agent was allowed for good.
    pub auto_allow: Vec<String>,
    pub branch: Option<String>,
    /// The branch that the tasks of its set share, before it has its own.
    pub set_branch: Option<String>,
    /// What its branch goes into, when it isn't the project's own.
    pub base_branch: Option<String>,
    pub use_worktree: bool,
    pub worktree_path: Option<String>,
    /// `none`, `setting_up`, `ready`, `tearing_down` or `error`.
    pub worktree_state: String,
    pub worktree_error: Option<String>,
    /// What its branch began at.
    pub start_from: Option<StartFrom>,
    /// The task whose branch its own goes into.
    pub merges_into: Option<String>,
    /// `due` or `conflict`: its branch has to go onto the one below again.
    pub restack: Option<String>,
    pub github_stack: Option<u64>,
    pub stack_title: Option<String>,
    pub stack_description: Option<String>,
    pub stack_pinned: bool,
    /// The merge of the whole stack that this level is in.
    pub stack_run: Option<String>,
    /// The tasks that must be merged before its agent starts.
    pub depends_on: Vec<String>,
    pub merging: bool,
    /// It left the merge queue to change something and goes back once it has.
    pub remerge: bool,
    /// `pending` or `approved`.
    pub merge_approval: Option<String>,
    pub review: Option<Review>,
    pub review_unread: bool,
    pub settled_at: Option<String>,
    pub summaries: Vec<ChangeSummary>,
    /// Its conversation goes on from before a turn with the next run.
    pub rewind: Option<Rewind>,
    pub detail_omitted: bool,
    pub created_at: String,
    pub updated_at: String,
    pub last_activity_at: String,
    /// The project whose assistant this thread is.
    pub assistant_project_id: Option<String>,
    /// The subject that this thread teaches.
    pub learning_subject_id: Option<String>,
}

/// Tasks of a profile that a person keeps together. Those of one name on several hosts are shown as one.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Pen {
    pub host_id: String,
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub position: f64,
    pub active: bool,
    pub thread_id: Option<String>,
    pub color: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub host_id: String,
    pub id: String,
    pub name: String,
    /// The logins its threads can have, the default first.
    pub claude_config_ids: Vec<String>,
    pub default_model: Option<String>,
    pub default_output_style: Option<String>,
    /// The profiles whose agents can use its board; `*` is all of them.
    pub agent_access: Vec<String>,
    /// The host its assistant was put on, when it isn't the profile's own.
    pub assistant_host: Option<String>,
    /// The Asana account it is connected to; whether it links tasks to Asana at all.
    pub asana_user: Option<String>,
    pub asana_enabled: Option<bool>,
    /// The account its agents are on GitHub, and where its repositories are cloned to.
    pub github_account: Option<String>,
    pub clone_dir: Option<String>,
    /// What is done when a login has no usage left: wait for more, or start new tasks with the next login.
    pub limit_wait: bool,
    pub limit_switch: bool,
    pub reviewers: Vec<Reviewer>,
    pub summarizers: Vec<Reviewer>,
    pub merge_approval: bool,
    pub require_pr_approval: bool,
    /// What its assistant starts a conversation with, and what the threads of its pens do.
    pub assistant_config_id: Option<String>,
    pub assistant_model: Option<String>,
    pub assistant_effort: Option<String>,
    pub threads_config_id: Option<String>,
    /// Whether its tasks are said of to the host's telemetry, and with their titles.
    pub telemetry: bool,
    pub telemetry_titles: bool,
    /// The colour the board takes on while it is shown, as `#rrggbb`.
    pub tint: Option<String>,
}

/// Who reviews a task's changes or sums them up, in a thread of its own (`Reviewer` in packages/contracts/src/project.ts).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reviewer {
    pub claude_config_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub host_id: String,
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub key: String,
    /// Keys its tasks went by before.
    pub former_keys: Vec<String>,
    pub repo_path: String,
    pub base_branch: Option<String>,
    pub archived_at: Option<String>,
    /// The group it is listed under.
    pub group_name: Option<String>,
    pub model: Option<String>,
    pub output_style: Option<String>,
    /// The logins its threads can have, when they aren't the profile's.
    pub claude_config_ids: Option<Vec<String>>,
    pub permission_mode: Option<String>,
    pub is_git: bool,
    pub has_commits: bool,
    pub use_worktrees: bool,
    /// The thread that makes its folder a git repository.
    pub setup_task_id: Option<String>,
    /// Its reviews are a workflow's.
    pub use_workflows: bool,
    pub auto_review: bool,
    pub auto_summary: Option<bool>,
    /// How often a review's issues are sent to the agent to fix.
    pub review_rounds: Option<u32>,
    pub scratch_path: String,
    pub worktrees_root: String,
    /// What each new worktree is given: patterns of files to copy and folders to link, one a line.
    pub copy_files: String,
    pub link_folders: String,
    pub setup_script: String,
    pub teardown_script: String,
    pub status_script: String,
    /// What runs as a task goes to a column, by its status.
    pub status_scripts: BTreeMap<String, String>,
    /// Its agents can wake each other as often as they like.
    pub unlimited_agent_messages: bool,
    pub github_account: Option<String>,
    pub reviewers: Vec<Reviewer>,
    pub summarizers: Vec<Reviewer>,
    pub pull_requests: bool,
    /// `off`, `failures` or `all`.
    pub watch_pull_requests: String,
    pub pr_preview_url: Option<String>,
    /// The profile's when they are none.
    pub require_pr_approval: Option<bool>,
    pub merge_approval: Option<bool>,
    pub done_when_merged: bool,
    /// The host's when they are none.
    pub start_prompt: Option<String>,
    pub review_prompt: Option<String>,
    pub merge_prompt: Option<String>,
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
    pub config_dir: Option<String>,
    /// What an ACP agent is run with.
    pub command: Option<String>,
    /// Whether what is left of its plan is looked at, and its next window started as soon as the last is over.
    pub show_usage: bool,
    pub restart_window: bool,
    /// The proxy its requests go to: its own, or the one its directory's settings name.
    pub api_url: Option<String>,
    pub settings_api_url: Option<String>,
    pub has_api_key: bool,
    pub has_management_key: bool,
}

/// How much of one of a login's limits is used (`UsageLimit` in packages/contracts/src/usage.ts).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct UsageLimit {
    /// `session`, `weekly`, or that of a model.
    pub id: String,
    pub label: String,
    pub group: Option<String>,
    pub percent: f64,
    pub resets_at: Option<String>,
}

/// One of the accounts that a proxy spreads a login's work over.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct UsageAccount {
    pub name: String,
    pub limits: Vec<UsageLimit>,
    pub error: Option<String>,
}

/// What a login has used of its plan (`Usage`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub host_id: String,
    pub config_id: String,
    pub limits: Vec<UsageLimit>,
    pub plan: Option<String>,
    pub updated_at: Option<String>,
    pub error: Option<String>,
    pub out_until: Option<String>,
    pub accounts: Option<Vec<UsageAccount>>,
}

/// A program that opens in a terminal of its own beside a task (`TerminalTool`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalTool {
    pub id: String,
    pub name: String,
    pub command: String,
}

/// What a host is set to do (`HostSettings`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct HostSettings {
    pub default_model: Option<String>,
    pub default_effort: Option<String>,
    /// What its tasks' agents ask before doing, unless their project or they say otherwise.
    pub default_permission_mode: Option<String>,
    pub image_generator: Option<String>,
    pub scratch_host: Option<String>,
    pub terminal_tools: Vec<TerminalTool>,
    pub public_url: Option<String>,
    pub release_prereleases: bool,
    pub socks_proxy: Option<String>,
    pub settings_sync: bool,
    pub experiments: Vec<String>,
    /// `projects`, or `access` for a computer that only shows the others' boards.
    pub role: Option<String>,
}

/// A computer the hub knows (`Host` in packages/contracts/src/host.ts).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Host {
    pub id: String,
    pub name: String,
    pub local: bool,
    pub connected: bool,
    /// How this board reaches it: `local`, `outbound`, `inbound`, `ssh`, `reverse`, `hub` or `mesh`.
    pub mode: String,
    pub url: Option<String>,
    pub status: String,
    pub status_reason: Option<String>,
    pub last_seen: Option<String>,
    /// The host in between, for one in the mesh.
    pub through: Option<String>,
    /// Whether it may reach this board, where that can be said.
    pub mesh: Option<bool>,
    pub role: Option<String>,
    /// Its agents may use the other hosts' boards.
    pub uplink: bool,
    pub protocol: Option<i64>,
    pub version: Option<String>,
    pub commit: Option<String>,
    /// `checkout` or `releases`.
    pub updates_from: Option<String>,
    /// The host's own settings, as its board says them.
    pub settings: HostSettings,
    /// False on a host that runs no agents.
    pub agents: Option<bool>,
    /// It shows a board that can't be changed.
    pub read_only: bool,
    /// The board that it is a copy of, to try a switch with.
    pub rehearsal: Option<Rehearsal>,
    /// What it has that an older one may not.
    pub capabilities: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Rehearsal {
    pub from: String,
    pub imported_at: String,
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

/// How a subagent that a call started is getting on (`SubagentState`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubagentState {
    /// `running`, `completed`, `failed` or `stopped`.
    pub status: String,
    pub background: Option<bool>,
    pub agent_type: Option<String>,
    pub model: Option<String>,
    pub activity: Option<String>,
    pub tool_uses: Option<f64>,
    pub summary: Option<String>,
    pub ended_at: Option<String>,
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
    pub subagent: Option<SubagentState>,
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

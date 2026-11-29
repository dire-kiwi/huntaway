//! The task (packages/contracts/src/task.ts), the values kept on it, and what `tasks.list` and `tasks.get` take.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{js_number, nullable};

// ---- enumerations ---------------------------------------------------------------------------------------------

/// The column a task is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Backlog,
    Todo,
    InProgress,
    NeedsAttention,
    InReview,
    ReadyForMerge,
    Done,
}

impl Status {
    /// Every status, in the contract's order (`Schema.Literals`).
    pub const ALL: [Status; 7] = [
        Status::Backlog,
        Status::Todo,
        Status::InProgress,
        Status::NeedsAttention,
        Status::InReview,
        Status::ReadyForMerge,
        Status::Done,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Status::Backlog => "backlog",
            Status::Todo => "todo",
            Status::InProgress => "in_progress",
            Status::NeedsAttention => "needs_attention",
            Status::InReview => "in_review",
            Status::ReadyForMerge => "ready_for_merge",
            Status::Done => "done",
        }
    }

    pub fn parse(text: &str) -> Option<Status> {
        Status::ALL.into_iter().find(|s| s.as_str() == text)
    }
}

/// How a done task ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    Done,
    NotDone,
    WontFix,
}

/// `task`, or `review`: a thread under a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Task,
    Review,
}

/// What a thread is, if not a code task or a review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskType {
    Scratch,
    Assistant,
    Routine,
    Pens,
    Pen,
    Stack,
    Learning,
    Summary,
    Workflow,
}

/// A document a task's agent writes besides its other work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentLabel {
    Plan,
    Artifact,
    Diagram,
}

/// A permission mode, by Claude Code's name for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionMode {
    #[serde(rename = "default")]
    Default,
    #[serde(rename = "acceptEdits")]
    AcceptEdits,
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "plan")]
    Plan,
    #[serde(rename = "dontAsk")]
    DontAsk,
    #[serde(rename = "bypassPermissions")]
    BypassPermissions,
}

/// A thread's effort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Ultra,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeState {
    None,
    SettingUp,
    Ready,
    TearingDown,
    Error,
}

// ---- values kept on a task -----------------------------------------------------------------------------------
//
// Literal fields of nested values are kept as text: a stored value whose text the contract doesn't list is passed on.

/// What a task's worktree starts from instead of the project's base branch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StartFrom {
    Branch {
        branch: String,
    },
    Task {
        task_id: String,
    },
    PullRequest {
        number: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
    },
    Commit {
        commit: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Carries {
    pub key: Option<String>,
    pub commit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExternalLink {
    /// `asana`.
    pub provider: String,
    pub id: String,
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FailedCheck {
    pub name: String,
    pub conclusion: String,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrChecks {
    pub url: String,
    pub head: String,
    /// `failed`, `passed`, `pending` or `none`.
    pub outcome: String,
    pub failed: Vec<FailedCheck>,
    pub more_failed: i64,
    pub pending: i64,
    pub passed: i64,
    pub since: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Context {
    pub tokens: i64,
    pub max_tokens: Option<i64>,
    pub compact_at: Option<i64>,
    pub model: Option<String>,
    pub updated_at: String,
    pub detail_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Todo {
    pub text: String,
    /// `pending`, `in_progress` or `completed`.
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackedItem {
    pub id: String,
    pub title: String,
    pub note: Option<String>,
    pub status: String,
    pub task_id: Option<String>,
    pub task_key: Option<String>,
    pub url: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaitTask {
    pub id: String,
    pub key: String,
    pub status: Status,
    #[serde(
        default,
        deserialize_with = "nullable::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub review_at: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaitPr {
    pub url: String,
    pub repo: String,
    pub number: i64,
    pub events: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub news: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelFallback {
    pub from: String,
    pub to: String,
    /// `refusal` or `error`.
    pub reason: String,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentWait {
    pub reason: Option<String>,
    pub since: String,
    pub until: String,
    pub tasks: Vec<WaitTask>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub call_id: String,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent_finished: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<WaitPr>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackgroundItem {
    pub id: Option<String>,
    /// `shell`, `subagent` or `other`.
    pub kind: String,
    pub description: Option<String>,
    pub command: Option<String>,
    pub since: Option<String>,
    pub waited: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackgroundWork {
    pub run_id: String,
    pub idle: bool,
    pub tasks: Vec<BackgroundItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskServer {
    pub port: i64,
    pub address: String,
    pub pid: i64,
    pub pgid: i64,
    pub command: String,
    pub since: String,
    pub detached: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forwarded: Option<String>,
}

/// A message sent to a running agent, kept until the agent takes it in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Steer {
    pub id: String,
    pub text: String,
    pub from_agent: bool,
    pub run_id: String,
    pub written: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine_runs: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewerRun {
    pub thread_id: String,
    pub label: String,
    /// `running`, `passed`, `issues`, `failed` or `stopped`.
    pub state: String,
    pub summary: Option<String>,
    pub issues: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_run: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Review {
    pub thread_id: String,
    pub state: String,
    pub head: Option<String>,
    pub summary: Option<String>,
    pub issues: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    pub fixes: i64,
    pub extra_rounds: i64,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    pub reviewers: Vec<ReviewerRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangeSummary {
    pub thread_id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_prompt: Option<bool>,
    /// `running`, `done`, `failed` or `stopped`.
    pub state: String,
    pub head: Option<String>,
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_run: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rewind {
    pub turn: i64,
    pub message_id: i64,
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_turn: Option<String>,
}

// ---- the task ------------------------------------------------------------------------------------------------

/// The task: the board's central type. Fields in the contract's order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    // identity and placement
    pub id: String,
    pub profile_id: String,
    pub project_id: Option<String>,
    pub kind: TaskKind,
    pub parent_id: Option<String>,
    pub task_type: Option<TaskType>,
    pub labels: Vec<DocumentLabel>,
    pub group_name: Option<String>,
    pub number: i64,
    /// "HE-2": worked out by the server, so no client derives it.
    pub key: String,
    pub pen_id: Option<String>,
    pub fanout_id: Option<String>,
    pub created_by: Option<String>,
    #[serde(
        default,
        deserialize_with = "nullable::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub lead_id: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "nullable::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub learning_subject_id: Option<Option<String>>,
    #[serde(with = "js_number")]
    pub position: f64,
    pub work_dir: Option<String>,

    // what the user sees
    pub title: String,
    pub title_pinned: bool,
    pub description: String,
    pub status: Status,
    pub resolution: Option<Resolution>,
    pub done_at: Option<String>,
    pub attention_reason: Option<String>,
    pub starred: bool,
    pub remind_at: Option<String>,
    pub reminder: Option<String>,
    pub preview_url: Option<String>,
    pub pr_url: Option<String>,
    pub pr_checks: Option<PrChecks>,
    pub external_links: Vec<ExternalLink>,
    pub todos: Vec<Todo>,
    pub tracked: Vec<TrackedItem>,
    pub context: Option<Context>,
    pub document_at: Option<String>,
    #[serde(with = "js_number")]
    pub cost_usd: f64,
    pub last_activity_at: String,
    pub created_at: String,
    pub updated_at: String,

    // git and merging
    pub use_worktree: bool,
    pub worktree_path: Option<String>,
    pub worktree_state: WorktreeState,
    pub worktree_error: Option<String>,
    pub branch: Option<String>,
    pub base_branch: Option<String>,
    #[serde(
        default,
        deserialize_with = "nullable::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub set_branch: Option<Option<String>>,
    pub start_from: Option<StartFrom>,
    pub merges_into: Option<String>,
    pub carries: Option<Carries>,
    /// `due` or `conflict`.
    pub restack: Option<String>,
    pub github_stack: Option<i64>,
    pub stack_title: Option<String>,
    pub stack_description: Option<String>,
    pub stack_pinned: bool,
    pub stack_run: Option<String>,
    pub merging: bool,
    pub remerge: bool,
    /// `pending` or `approved`.
    pub merge_approval: Option<String>,
    pub depends_on: Vec<String>,
    pub waiting: bool,

    // the agent and its run
    pub session_id: Option<String>,
    pub running: bool,
    pub run_started_at: Option<String>,
    pub steerable: bool,
    pub limit_reset_at: Option<String>,
    #[serde(
        default,
        deserialize_with = "nullable::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub model_fallback: Option<Option<ModelFallback>>,
    pub agent_wait: Option<AgentWait>,
    pub background_work: Option<BackgroundWork>,
    pub servers: Vec<TaskServer>,
    pub queued_message: Option<String>,
    pub steering: Vec<Steer>,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub permission_mode: Option<PermissionMode>,
    #[serde(
        default,
        deserialize_with = "nullable::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub output_style: Option<Option<String>>,
    pub claude_config_id: Option<String>,
    pub auto_allow: Vec<String>,
    pub review: Option<Review>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_unread: Option<bool>,
    pub summaries: Vec<ChangeSummary>,
    pub rewind: Option<Rewind>,
}

// ---- requests ------------------------------------------------------------------------------------------------

/// Which tasks `tasks.list` returns. Review threads are never listed unless `kind: "review"` asks for a project's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum TaskFilter {
    /// A project's tasks (or its review threads), in board order.
    ByProject {
        project_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<TaskKind>,
    },
    /// A profile's tasks in every project and none, without its assistant, routine, pens and pen threads unless
    /// `include_assistant` asks for the assistant.
    ByProfile {
        profile_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_assistant: Option<bool>,
    },
    /// A profile's tasks in no project, with the assistant, the pens thread and the pens' own threads when asked for.
    Projectless {
        profile_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_assistant: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_pens: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_pen_threads: Option<bool>,
    },
}

/// `tasks.list`'s payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TasksList {
    pub filter: TaskFilter,
}

/// `tasks.get`'s payload: an id, a key (`HE-2`), a former key or `<profile>:<key>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TasksGet {
    pub id: String,
}

/// The letter before a task's number when it is in no project: `keyLetter(threadKindOf(task), null)` in contracts'
/// threadKind.ts. `G` a group task, `S` a scratch task, the pens threads and a learning thread, `A` the assistant and
/// its routines, `T` anything else.
pub fn key_letter(
    kind: TaskKind,
    task_type: Option<TaskType>,
    work_dir: Option<&str>,
    project_id: Option<&str>,
    group_name: Option<&str>,
) -> &'static str {
    if kind == TaskKind::Review {
        return "T";
    }
    match task_type {
        Some(TaskType::Assistant | TaskType::Routine) => return "A",
        Some(TaskType::Pens | TaskType::Pen | TaskType::Learning | TaskType::Scratch) => return "S",
        Some(TaskType::Stack) => return "T",
        Some(TaskType::Summary | TaskType::Workflow) | None => {}
    }
    if work_dir.is_some() {
        return "T";
    }
    match (project_id, group_name) {
        (None, None) => "S",
        (None, Some(_)) => "G",
        (Some(_), _) => "T",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_decodes_as_the_contract_has_it() {
        let f: TasksList =
            serde_json::from_str(r#"{"filter":{"_tag":"ByProject","project_id":"p"}}"#).unwrap();
        assert_eq!(
            f.filter,
            TaskFilter::ByProject {
                project_id: "p".into(),
                kind: None
            }
        );
        assert!(serde_json::from_str::<TasksList>(r#"{"filter":{"project_id":"p"}}"#).is_err());
    }

    #[test]
    fn key_letters() {
        assert_eq!(
            key_letter(TaskKind::Task, Some(TaskType::Scratch), None, None, None),
            "S"
        );
        assert_eq!(key_letter(TaskKind::Task, None, None, None, Some("g")), "G");
        assert_eq!(
            key_letter(TaskKind::Task, Some(TaskType::Routine), None, None, None),
            "A"
        );
        assert_eq!(
            key_letter(TaskKind::Review, Some(TaskType::Scratch), None, None, None),
            "T"
        );
        assert_eq!(key_letter(TaskKind::Task, None, Some("d"), None, None), "T");
    }
}

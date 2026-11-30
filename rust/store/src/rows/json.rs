//! The values the core tables keep as JSON, and the fixed sets of text values their columns hold, as
//! packages/contracts/src/{task,project,pen,host}.ts define them. Field order is the TypeScript schemas', which is the
//! order `JSON.stringify` writes them in after a decode. Objects keep unknown fields in `extra` and write them back after
//! their own. `optional` fields are left out when unset, as the TypeScript leaves them out; `NullOr` ones are written
//! as null.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::text_enum;

/// Fields of a stored object this crate doesn't know.
pub type Extra = Map<String, Value>;

text_enum!(
    /// The column a task is in.
    Status { Backlog = "backlog", Todo = "todo", InProgress = "in_progress", NeedsAttention = "needs_attention",
        InReview = "in_review", ReadyForMerge = "ready_for_merge", Done = "done" }
);
text_enum!(
    /// How a done task ended.
    Resolution { Done = "done", NotDone = "not_done", WontFix = "wont_fix" }
);
text_enum!(
    /// `task`, or `review`: a thread under a task.
    TaskKind { Task = "task", Review = "review" }
);
text_enum!(
    /// What a thread is, if not a code task or a review.
    TaskType { Scratch = "scratch", Assistant = "assistant", Routine = "routine", Pens = "pens", Pen = "pen",
        Stack = "stack", Learning = "learning", Summary = "summary", Workflow = "workflow" }
);
text_enum!(
    /// A document a task's agent writes besides its other work.
    DocumentLabel { Plan = "plan", Artifact = "artifact", Diagram = "diagram" }
);
text_enum!(
    /// A permission mode, by Claude Code's name for it.
    PermissionMode { Default = "default", AcceptEdits = "acceptEdits", Auto = "auto", Plan = "plan",
        DontAsk = "dontAsk", BypassPermissions = "bypassPermissions" }
);
text_enum!(
    /// A thread's effort.
    Effort { Minimal = "minimal", Low = "low", Medium = "medium", High = "high", Xhigh = "xhigh", Max = "max",
        Ultra = "ultra" }
);
text_enum!(
    /// A host's default effort (`HostEffort`).
    HostEffort { Low = "low", Medium = "medium", High = "high", Xhigh = "xhigh", Max = "max" }
);
text_enum!(
    /// The agent CLI of a config.
    Agent { Claude = "claude", Codex = "codex", Acp = "acp" }
);
text_enum!(
    /// Where a task's worktree is.
    WorktreeState { None = "none", SettingUp = "setting_up", Ready = "ready", TearingDown = "tearing_down",
        Error = "error" }
);
text_enum!(
    /// `tasks.merge_approval`.
    MergeApproval { Pending = "pending", Approved = "approved" }
);
text_enum!(
    /// `tasks.restack` (any other text reads as null).
    Restack { Due = "due", Conflict = "conflict" }
);
text_enum!(
    /// The state of a review or a reviewer's part of one.
    ReviewState { Running = "running", Passed = "passed", Issues = "issues", Failed = "failed", Stopped = "stopped" }
);
text_enum!(
    /// The state of a change summary.
    SummaryState { Running = "running", Done = "done", Failed = "failed", Stopped = "stopped" }
);
text_enum!(
    /// How a pull request's checks stood.
    ChecksOutcome { Failed = "failed", Passed = "passed", Pending = "pending", None = "none" }
);
text_enum!(
    /// A todo's state.
    TodoStatus { Pending = "pending", InProgress = "in_progress", Completed = "completed" }
);
text_enum!(
    /// A tracked item's state.
    TrackedStatus { Working = "working", WaitingUser = "waiting_user", WaitingTask = "waiting_task", Done = "done",
        Failed = "failed" }
);
text_enum!(
    /// What ends a pull request wait.
    WaitPrEvent { ChecksFailed = "checks_failed", ChecksPassed = "checks_passed", Comments = "comments",
        Conflicts = "conflicts" }
);
text_enum!(
    /// Why Claude Code fell back to another model.
    FallbackReason { Refusal = "refusal", Error = "error" }
);
text_enum!(
    /// A background task's kind.
    BackgroundKind { Shell = "shell", Subagent = "subagent", Other = "other" }
);
text_enum!(
    /// A pen's colour, in the order new pens get them.
    PenColor { Blue = "blue", Orange = "orange", Green = "green", Pink = "pink", Violet = "violet", Teal = "teal",
        Amber = "amber", Red = "red", Lime = "lime", Indigo = "indigo" }
);
text_enum!(
    /// `projects.watch_pull_requests`.
    WatchPullRequests { Off = "off", Failures = "failures", All = "all" }
);
text_enum!(
    /// What a host is for.
    HostRole { Projects = "projects", Access = "access" }
);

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

/// Commits a task may still carry from a closed or deleted task it was built on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Carries {
    pub key: Option<String>,
    pub commit: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A task in another tracker (Asana's) that a task is for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExternalLink {
    /// Always `asana`.
    pub provider: String,
    pub id: String,
    pub url: String,
    pub title: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FailedCheck {
    pub name: String,
    pub conclusion: String,
    pub url: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// How a task's pull request's checks stood on its head commit when last read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrChecks {
    pub url: String,
    pub head: String,
    pub outcome: ChecksOutcome,
    pub failed: Vec<FailedCheck>,
    pub more_failed: i64,
    pub pending: i64,
    pub passed: i64,
    pub since: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// How much of a thread's context window its session uses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Context {
    pub tokens: i64,
    pub max_tokens: Option<i64>,
    pub compact_at: Option<i64>,
    pub model: Option<String>,
    pub updated_at: String,
    pub detail_at: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// An item of a task's todo list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Todo {
    pub text: String,
    pub status: TodoStatus,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Something an assistant is doing or following for the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackedItem {
    pub id: String,
    pub title: String,
    pub note: Option<String>,
    pub status: TrackedStatus,
    pub task_id: Option<String>,
    pub task_key: Option<String>,
    pub url: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A task a wait watches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaitTask {
    pub id: String,
    pub key: String,
    pub status: Status,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "super::double_option"
    )]
    pub review_at: Option<Option<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The pull request a wait watches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaitPr {
    pub url: String,
    pub repo: String,
    pub number: i64,
    pub events: Vec<WaitPrEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub news: Option<Value>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Claude Code switched the task's session to another model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelFallback {
    pub from: String,
    pub to: String,
    pub reason: FallbackReason,
    pub at: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// What an agent in the `wait` tool is waiting for.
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
    #[serde(flatten)]
    pub extra: Extra,
}

/// One of the running agent's background tasks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackgroundItem {
    pub id: Option<String>,
    pub kind: BackgroundKind,
    pub description: Option<String>,
    pub command: Option<String>,
    pub since: Option<String>,
    pub waited: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

/// What the running agent has going in the background.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackgroundWork {
    pub run_id: String,
    pub idle: bool,
    pub tasks: Vec<BackgroundItem>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A TCP port one of the task's processes listens on.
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
    #[serde(flatten)]
    pub extra: Extra,
}

/// One reviewer's part of a review.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewerRun {
    pub thread_id: String,
    pub label: String,
    pub state: ReviewState,
    pub summary: Option<String>,
    pub issues: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_run: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A task's latest automatic review.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Review {
    pub thread_id: String,
    pub state: ReviewState,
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
    #[serde(flatten)]
    pub extra: Extra,
}

/// A summary of a task's changes.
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
    pub state: SummaryState,
    pub head: Option<String>,
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_run: Option<String>,
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The conversation rollback a task's next run makes, after a rewind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rewind {
    pub turn: i64,
    pub message_id: i64,
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_turn: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A reviewer or a summarizer of a project's or a profile's tasks.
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
    #[serde(flatten)]
    pub extra: Extra,
}

/// A TUI program offered as a shortcut in task terminals (the `terminal_tools` setting).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerminalTool {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn objects_keep_fields_they_dont_know_and_their_order() {
        let text = r#"{"text":"a","status":"pending","newer":{"x":1}}"#;
        let todo: Todo = serde_json::from_str(text).unwrap();
        assert_eq!(todo.status, TodoStatus::Pending);
        assert_eq!(serde_json::to_string(&todo).unwrap(), text);
    }

    #[test]
    fn optional_fields_are_left_out_and_nullable_ones_written_null() {
        let wait = WaitTask {
            id: "t".into(),
            key: "HE-1".into(),
            status: Status::Todo,
            review_at: None,
            extra: Extra::new(),
        };
        assert_eq!(
            serde_json::to_string(&wait).unwrap(),
            r#"{"id":"t","key":"HE-1","status":"todo"}"#
        );
        let with_null: WaitTask =
            serde_json::from_str(r#"{"id":"t","key":"HE-1","status":"todo","review_at":null}"#)
                .unwrap();
        assert_eq!(with_null.review_at, Some(None));
        assert_eq!(
            serde_json::to_string(&with_null).unwrap(),
            r#"{"id":"t","key":"HE-1","status":"todo","review_at":null}"#
        );
        let carries = Carries {
            key: None,
            commit: Some("abc".into()),
            extra: Extra::new(),
        };
        assert_eq!(
            serde_json::to_string(&carries).unwrap(),
            r#"{"key":null,"commit":"abc"}"#
        );
    }

    #[test]
    fn start_from_is_tagged_by_type() {
        let from: StartFrom =
            serde_json::from_str(r#"{"type":"pull_request","number":12}"#).unwrap();
        assert_eq!(
            from,
            StartFrom::PullRequest {
                number: 12,
                repo: None
            }
        );
        assert_eq!(
            serde_json::to_string(&from).unwrap(),
            r#"{"type":"pull_request","number":12}"#
        );
    }

    #[test]
    fn a_value_outside_a_set_does_not_read() {
        assert!(serde_json::from_str::<Todo>(r#"{"text":"a","status":"later"}"#).is_err());
        assert_eq!(
            PermissionMode::parse("acceptEdits"),
            Some(PermissionMode::AcceptEdits)
        );
    }
}

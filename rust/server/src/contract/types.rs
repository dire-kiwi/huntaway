//! Written by rust/server/contract.mjs from packages/contracts: don't change it by hand.
#![allow(clippy::derivable_impls, clippy::enum_variant_names, clippy::large_enum_variant)]

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL: i64 = 1;
pub const EXPERIMENTS: &[&str] = &["fold_turns", "draft_cards", "check_ins", "a2ui", "code_mode", "claude_chrome", "learning"];
/// The same with their names and descriptions, as JSON.
pub const EXPERIMENTS_TOLD: &str = r##"[{"id":"fold_turns","name":"Fold finished turns","description":"A finished turn's tool calls and its result line fold into one row, “Worked for 2m 10s · 7 steps”, with an amber dot if a step waited for approval and a red one if a step failed or was refused. Click it to see the steps."},{"id":"draft_cards","name":"Show outgoing mail and events as drafts","description":"When an agent asks to send a mail or to add or change a calendar event (the assistant's Google tools), its prompt shows the mail or the event as it will go out, rather than the tool's input: Send or Discard a mail, and edit its To, Subject and body before sending it (on Claude Code)."},{"id":"check_ins","name":"Assistant check-ins","description":"The assistant's Routines tab offers Add check-ins: at the times you pick (say 11:00 and 16:30 on weekdays) the assistant looks over your boards and messages you only if something needs you, and stays quiet otherwise. It leaves you be while you're talking to it."},{"id":"a2ui","name":"Interactive replies (A2UI)","description":"Agents are told they can put interactive UI in a reply: an A2UI block, drawn in the thread as cards, choices, forms and buttons in the board's look. What you pick or fill in goes back to the agent as your message. Blocks are drawn whether this is on or not; it decides whether new runs are told about them."},{"id":"code_mode","name":"Claude Code's Code Mode","description":"New Claude Code conversations start in Code Mode (Claude Code's own experiment, CLAUDE_CODE_EXPERIMENTAL_CODE_MODE): the agent works by writing scripts that call its tools, rather than one tool call at a time. A conversation keeps the mode it started in, so switching this on or off applies to new conversations (a new task, or /new in a thread). Claude Code decides whether a conversation gets it (for now only on the Anthropic API, not through a gateway or cloud provider, and only for newer models); when it doesn't, the thread says why and the agent goes on with the ordinary tools."},{"id":"claude_chrome","name":"Claude in Chrome","description":"Claude Code runs start with Claude in Chrome on (its --chrome): the agent gets Claude Code's own tools for your real Chrome, with your tabs and sign-ins, beside the task's own browser. It needs the Claude extension installed in Chrome on the host the task runs on, signed in to the same Claude account; without it the tools are there but find no browser. Claude Code decides what asks: opening a site and acting on it ask first, but some tab and window tools (listing your tabs, closing one, resizing the window) don't. In Bypass nothing asks, and the extension is told to skip its own checks for sites too, so a Bypass task can go anywhere your Chrome is signed in. Reviews don't get the tools, and a project is kept out by turning off the server claude-in-chrome, by that name, under MCP servers in its settings. Applies from a thread's next run."},{"id":"learning","name":"Learning","description":"Learn a subject from an agent, a part of a project or anything else: it writes a guide you read on the board, with the real code in editors you can explore and change and your questions about it answered in place, then quizzes you one question at a time, checking each answer against the code or its sources, until you know the subject. Each subject has its own thread and record of what you were asked and how well you know each objective, so you can stop and carry on later."}]"##;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum Action {
    #[serde(rename = "create_task")]
    CreateTask {
        title: String,
        description: String,
        #[serde(default)]
        task_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        labels: Option<Vec<DocumentLabel>>,
        #[serde(default)]
        claude_config_id: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<String>,
        status: ActionStatus,
        start: bool,
    },
    #[serde(rename = "send_to_task")]
    SendToTask { task_id: String, message: String },
    #[serde(rename = "message_assistant")]
    MessageAssistant { message: String, mode: AssistantMode },
}

impl Default for Action {
    fn default() -> Self {
        Self::CreateTask {
            title: Default::default(),
            description: Default::default(),
            task_type: Default::default(),
            labels: Default::default(),
            claude_config_id: Default::default(),
            model: Default::default(),
            effort: Default::default(),
            status: Default::default(),
            start: Default::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum ActionInput {
    #[serde(rename = "create_task")]
    CreateTask {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        labels: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        claude_config_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start: Option<bool>,
    },
    #[serde(rename = "send_to_task")]
    SendToTask { task_id: String, message: String },
    #[serde(rename = "message_assistant")]
    MessageAssistant {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<AssistantMode>,
    },
}

impl Default for ActionInput {
    fn default() -> Self {
        Self::CreateTask {
            title: Default::default(),
            description: Default::default(),
            task_type: Default::default(),
            labels: Default::default(),
            claude_config_id: Default::default(),
            model: Default::default(),
            effort: Default::default(),
            status: Default::default(),
            start: Default::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ActionOutcome {
    #[default]
    #[serde(rename = "pending")]
    Pending,
    #[serde(rename = "allowed")]
    Allowed,
    #[serde(rename = "denied")]
    Denied,
    #[serde(rename = "expired")]
    Expired,
    #[serde(rename = "skipped")]
    Skipped,
    #[serde(rename = "blocked")]
    Blocked,
}

impl ActionOutcome {
    pub const ALL: &'static [Self] = &[Self::Pending, Self::Allowed, Self::Denied, Self::Expired, Self::Skipped, Self::Blocked];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Allowed => "allowed",
            Self::Denied => "denied",
            Self::Expired => "expired",
            Self::Skipped => "skipped",
            Self::Blocked => "blocked",
        }
    }
}
super::word!(ActionOutcome);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ActionStatus {
    #[default]
    #[serde(rename = "todo")]
    Todo,
    #[serde(rename = "backlog")]
    Backlog,
}

impl ActionStatus {
    pub const ALL: &'static [Self] = &[Self::Todo, Self::Backlog];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::Backlog => "backlog",
        }
    }
}
super::word!(ActionStatus);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActiveHours {
    pub start: String,
    pub end: String,
    pub weekdays: Vec<Weekday>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActiveHoursInput {
    pub start: String,
    pub end: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weekdays: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AddHost {
    pub url: String,
    pub token: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AddSshHost {
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_port: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_port: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AdminEventLoopPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AdminRestartPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebuild: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AdminTestTelemetryPayload {
    pub patch: TelemetryPatch,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AdminUpdateReleasePayload {
    pub version: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Agent {
    #[default]
    #[serde(rename = "claude")]
    Claude,
    #[serde(rename = "codex")]
    Codex,
    #[serde(rename = "acp")]
    Acp,
}

impl Agent {
    pub const ALL: &'static [Self] = &[Self::Claude, Self::Codex, Self::Acp];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Acp => "acp",
        }
    }
}
super::word!(Agent);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentConfig {
    pub id: String,
    pub name: String,
    pub config_dir: String,
    pub agent: Agent,
    #[serde(default)]
    pub command: Option<String>,
    pub show_usage: bool,
    pub restart_window: bool,
    #[serde(default)]
    pub api_url: Option<String>,
    #[serde(default)]
    pub settings_api_url: Option<String>,
    pub has_api_key: bool,
    pub has_management_key: bool,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentConfigPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Agent>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub command: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub api_url: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub api_key: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub management_key: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_usage: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart_window: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentModel {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub is_default: bool,
    pub efforts: Vec<String>,
    #[serde(default)]
    pub default_effort: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentNode {
    pub kind: String,
    pub name: String,
    pub prompt: String,
    pub output: WorkflowOutput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_config_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_mcp_servers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_conversation: Option<bool>,
    pub id: String,
    pub x: f64,
    pub y: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<WorkflowJoin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentToolSwitch {
    pub scope: SwitchScope,
    pub scope_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentToolsAddServerPayload {
    #[serde(default)]
    pub project_id: Option<String>,
    pub server: McpServerInput,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentToolsAddSkillPayload {
    #[serde(default)]
    pub project_id: Option<String>,
    pub skill: SkillInput,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentToolsAddSourcePayload {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subdir: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentToolsProjectPayload {
    pub project_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentToolsRemoveServerPayload {
    #[serde(default)]
    pub project_id: Option<String>,
    pub id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentToolsRemoveSourcePayload {
    pub id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentToolsUpdateProjectPayload {
    pub project_id: String,
    pub patch: ProjectAgentToolsPatch,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentToolsUpdateServerPayload {
    #[serde(default)]
    pub project_id: Option<String>,
    pub id: String,
    pub server: McpServerInput,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentToolsUpdateSkillPayload {
    #[serde(default)]
    pub project_id: Option<String>,
    pub id: String,
    pub skill: SkillInput,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentWait {
    #[serde(default)]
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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalyticsContextStatsPayload {
    pub profile_id: String,
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalyticsDiskUsagePayload {
    pub profile_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalyticsProject {
    pub id: String,
    pub name: String,
    pub key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalyticsReport {
    pub events: Vec<AnalyticsReportEvent>,
    pub runs: Vec<AnalyticsReportRun>,
    pub tasks: Vec<AnalyticsTask>,
    pub projects: Vec<AnalyticsProject>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalyticsReportEvent {
    pub at: String,
    pub task_id: String,
    pub kind: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalyticsReportRun {
    pub task_id: String,
    pub kind: String,
    pub started_at: String,
    #[serde(default)]
    pub ended_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalyticsTask {
    pub id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub kind: String,
    pub number: i64,
    pub title: String,
    pub status: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AnsweredBy {
    #[default]
    #[serde(rename = "user")]
    User,
    #[serde(rename = "push")]
    Push,
    #[serde(rename = "telegram")]
    Telegram,
    #[serde(rename = "expiry")]
    Expiry,
    #[serde(rename = "mode")]
    Mode,
    #[serde(rename = "rule")]
    Rule,
    #[serde(rename = "ended")]
    Ended,
    #[serde(rename = "message")]
    Message,
}

impl AnsweredBy {
    pub const ALL: &'static [Self] = &[Self::User, Self::Push, Self::Telegram, Self::Expiry, Self::Mode, Self::Rule, Self::Ended, Self::Message];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Push => "push",
            Self::Telegram => "telegram",
            Self::Expiry => "expiry",
            Self::Mode => "mode",
            Self::Rule => "rule",
            Self::Ended => "ended",
            Self::Message => "message",
        }
    }
}
super::word!(AnsweredBy);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApprovalAction {
    pub id: String,
    pub task_id: String,
    #[serde(default)]
    pub request_id: Option<String>,
    pub tool_name: String,
    pub summary: String,
    pub rule: String,
    pub decision: ApprovalActionDecision,
    pub outcome: ActionOutcome,
    #[serde(default)]
    pub answered_by: Option<AnsweredBy>,
    pub created_at: String,
    #[serde(default)]
    pub decided_at: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ApprovalActionDecision {
    #[default]
    #[serde(rename = "ask")]
    Ask,
    #[serde(rename = "never")]
    Never,
}

impl ApprovalActionDecision {
    pub const ALL: &'static [Self] = &[Self::Ask, Self::Never];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Never => "never",
        }
    }
}
super::word!(ApprovalActionDecision);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRule {
    pub tool: String,
    pub decision: RuleDecision,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRulesLogPayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRulesSetPayload {
    pub profile_id: String,
    pub update: ApprovalRulesUpdate,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRulesUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Vec<ApprovalRule>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expiry_minutes: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRulesView {
    pub rules: Vec<ApprovalRule>,
    pub expiry_minutes: i64,
    pub is_default: bool,
    pub defaults: ApprovalRulesViewDefaults,
    pub board_server: String,
    pub google_server: String,
    pub create_task_tools: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRulesViewDefaults {
    pub rules: Vec<ApprovalRule>,
    pub expiry_minutes: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AsanaTask {
    pub gid: String,
    pub name: String,
    pub url: String,
    pub completed: bool,
    pub notes: String,
    #[serde(default)]
    pub assignee: Option<String>,
    pub projects: Vec<String>,
    #[serde(default)]
    pub workspace: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AspectRatio {
    #[default]
    #[serde(rename = "1:1")]
    N11,
    #[serde(rename = "16:9")]
    N169,
    #[serde(rename = "9:16")]
    N916,
    #[serde(rename = "4:3")]
    N43,
    #[serde(rename = "3:4")]
    N34,
}

impl AspectRatio {
    pub const ALL: &'static [Self] = &[Self::N11, Self::N169, Self::N916, Self::N43, Self::N34];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::N11 => "1:1",
            Self::N169 => "16:9",
            Self::N916 => "9:16",
            Self::N43 => "4:3",
            Self::N34 => "3:4",
        }
    }
}
super::word!(AspectRatio);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssertedSession {
    pub kind: AssertedSessionKind,
    pub scopes: Vec<Scope>,
    #[serde(default)]
    pub device_id: Option<String>,
    pub exp: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AssertedSessionKind {
    #[default]
    #[serde(rename = "board")]
    Board,
    #[serde(rename = "device")]
    Device,
    #[serde(rename = "link")]
    Link,
}

impl AssertedSessionKind {
    pub const ALL: &'static [Self] = &[Self::Board, Self::Device, Self::Link];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Board => "board",
            Self::Device => "device",
            Self::Link => "link",
        }
    }
}
super::word!(AssertedSessionKind);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantAddBriefPayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weekdays: Option<Vec<Weekday>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantAddCheckInPayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub times: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weekdays: Option<Vec<Weekday>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantBriefFeedbackPayload {
    pub profile_id: String,
    pub rating: BriefRating,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantGetPayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub here: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantGooglePayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantImportMemoryPayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantMemoryDiffPayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub rev: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantMemoryFilePayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantMemoryHistoryPayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantMemoryPayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantMessage {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, Value>>,
    pub r#type: String,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AssistantMode {
    #[default]
    #[serde(rename = "fresh")]
    Fresh,
    #[serde(rename = "thread")]
    Thread,
}

impl AssistantMode {
    pub const ALL: &'static [Self] = &[Self::Fresh, Self::Thread];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Thread => "thread",
        }
    }
}
super::word!(AssistantMode);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantRestoreMemoryPayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub path: String,
    pub rev: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantSendPayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub here: Option<bool>,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantTask {
    pub id: String,
    pub profile_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub kind: TaskKind,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub task_type: Option<TaskType>,
    pub labels: Vec<DocumentLabel>,
    #[serde(default)]
    pub group_name: Option<String>,
    pub number: i64,
    pub key: String,
    #[serde(default)]
    pub pen_id: Option<String>,
    #[serde(default)]
    pub fanout_id: Option<String>,
    #[serde(default)]
    pub created_by: Option<String>,
    #[serde(default)]
    pub lead_id: Option<String>,
    #[serde(default)]
    pub learning_subject_id: Option<String>,
    #[serde(default)]
    pub assistant_project_id: Option<String>,
    pub position: f64,
    #[serde(default)]
    pub work_dir: Option<String>,
    pub title: String,
    pub title_pinned: bool,
    pub description: String,
    pub status: Status,
    #[serde(default)]
    pub resolution: Option<Resolution>,
    #[serde(default)]
    pub done_at: Option<String>,
    #[serde(default)]
    pub attention_reason: Option<String>,
    pub starred: bool,
    #[serde(default)]
    pub remind_at: Option<String>,
    #[serde(default)]
    pub reminder: Option<String>,
    #[serde(default)]
    pub preview_url: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub pr_checks: Option<PrChecks>,
    pub external_links: Vec<ExternalLink>,
    pub todos: Vec<Todo>,
    pub tracked: Vec<TrackedItem>,
    #[serde(default)]
    pub context: Option<Context>,
    #[serde(default)]
    pub document_at: Option<String>,
    pub cost_usd: f64,
    pub last_activity_at: String,
    pub created_at: String,
    pub updated_at: String,
    pub use_worktree: bool,
    #[serde(default)]
    pub worktree_path: Option<String>,
    pub worktree_state: WorktreeState,
    #[serde(default)]
    pub worktree_error: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub set_branch: Option<String>,
    #[serde(default)]
    pub start_from: Option<StartFrom>,
    #[serde(default)]
    pub merges_into: Option<String>,
    #[serde(default)]
    pub carries: Option<Carries>,
    #[serde(default)]
    pub restack: Option<AssistantTaskRestack>,
    #[serde(default)]
    pub github_stack: Option<i64>,
    #[serde(default)]
    pub stack_title: Option<String>,
    #[serde(default)]
    pub stack_description: Option<String>,
    pub stack_pinned: bool,
    #[serde(default)]
    pub stack_run: Option<String>,
    pub merging: bool,
    pub remerge: bool,
    #[serde(default)]
    pub merge_approval: Option<AssistantTaskMergeApproval>,
    pub depends_on: Vec<String>,
    pub waiting: bool,
    #[serde(default)]
    pub session_id: Option<String>,
    pub running: bool,
    #[serde(default)]
    pub run_started_at: Option<String>,
    pub steerable: bool,
    #[serde(default)]
    pub limit_reset_at: Option<String>,
    #[serde(default)]
    pub model_fallback: Option<ModelFallback>,
    #[serde(default)]
    pub agent_wait: Option<AgentWait>,
    #[serde(default)]
    pub background_work: Option<BackgroundWork>,
    pub servers: Vec<TaskServer>,
    #[serde(default)]
    pub queued_message: Option<String>,
    pub steering: Vec<Steer>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<Effort>,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default)]
    pub output_style: Option<String>,
    #[serde(default)]
    pub claude_config_id: Option<String>,
    pub auto_allow: Vec<String>,
    #[serde(default)]
    pub review: Option<Review>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_unread: Option<bool>,
    #[serde(default)]
    pub settled_at: Option<String>,
    pub summaries: Vec<ChangeSummary>,
    #[serde(default)]
    pub rewind: Option<Rewind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_omitted: Option<bool>,
    pub host_id: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AssistantTaskMergeApproval {
    #[default]
    #[serde(rename = "pending")]
    Pending,
    #[serde(rename = "approved")]
    Approved,
}

impl AssistantTaskMergeApproval {
    pub const ALL: &'static [Self] = &[Self::Pending, Self::Approved];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
        }
    }
}
super::word!(AssistantTaskMergeApproval);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AssistantTaskRestack {
    #[default]
    #[serde(rename = "due")]
    Due,
    #[serde(rename = "conflict")]
    Conflict,
}

impl AssistantTaskRestack {
    pub const ALL: &'static [Self] = &[Self::Due, Self::Conflict];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Due => "due",
            Self::Conflict => "conflict",
        }
    }
}
super::word!(AssistantTaskRestack);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AssistantWriteMemoryFilePayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub path: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub path: String,
    pub size: i64,
    pub mime: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AttachmentData {
    pub name: String,
    pub size: i64,
    pub mime: String,
    pub data: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AttachmentsGetPayload {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AttachmentsUploadPayload {
    pub name: String,
    pub data: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Automation {
    pub id: String,
    pub profile_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub name: String,
    pub enabled: bool,
    pub trigger: Trigger,
    pub action: Action,
    #[serde(default)]
    pub active_hours: Option<ActiveHours>,
    #[serde(default)]
    pub precheck: Option<String>,
    #[serde(default)]
    pub budget_usd: Option<f64>,
    #[serde(default)]
    pub next_run_at: Option<String>,
    #[serde(default)]
    pub last_run_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub cost_usd: f64,
    pub cost_today_usd: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_secret: Option<bool>,
    #[serde(default)]
    pub last_run: Option<AutomationRun>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutomationList {
    pub automations: Vec<Automation>,
    pub time_zone: HostTimeZone,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutomationPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<TriggerInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ActionInput>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub secret: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotate_token: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub active_hours: Option<Option<ActiveHoursInput>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub precheck: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub budget_usd: Option<Option<f64>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutomationRun {
    pub id: String,
    pub automation_id: String,
    pub source: RunSource,
    pub status: AutomationRunStatus,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub outcome: Option<RunOutcome>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub delivery_id: Option<String>,
    #[serde(default)]
    pub event: Option<String>,
    pub count: i64,
    #[serde(default)]
    pub batch_id: Option<String>,
    #[serde(default)]
    pub due_at: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<AutomationRunTask>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AutomationRunStatus {
    #[default]
    #[serde(rename = "pending")]
    Pending,
    #[serde(rename = "coalesced")]
    Coalesced,
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "ok")]
    Ok,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "skipped")]
    Skipped,
    #[serde(rename = "filtered")]
    Filtered,
    #[serde(rename = "duplicate")]
    Duplicate,
    #[serde(rename = "rejected")]
    Rejected,
}

impl AutomationRunStatus {
    pub const ALL: &'static [Self] =
        &[Self::Pending, Self::Coalesced, Self::Running, Self::Ok, Self::Failed, Self::Skipped, Self::Filtered, Self::Duplicate, Self::Rejected];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Coalesced => "coalesced",
            Self::Running => "running",
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
            Self::Filtered => "filtered",
            Self::Duplicate => "duplicate",
            Self::Rejected => "rejected",
        }
    }
}
super::word!(AutomationRunStatus);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutomationRunTask {
    pub key: String,
    pub title: String,
    pub status: Status,
    pub running: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutomationRuns {
    pub runs: Vec<AutomationRun>,
    #[serde(default)]
    pub latest_delivery: Option<AutomationRunsLatestDelivery>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutomationRunsLatestDelivery {
    pub body: Value,
    #[serde(default)]
    pub event: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutomationsCreatePayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    pub automation: NewAutomation,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutomationsListPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutomationsRunPayload {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutomationsUpdatePayload {
    pub id: String,
    pub patch: AutomationPatch,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BackgroundItem {
    #[serde(default)]
    pub id: Option<String>,
    pub kind: BackgroundItemKind,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub since: Option<String>,
    pub waited: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BackgroundItemKind {
    #[default]
    #[serde(rename = "shell")]
    Shell,
    #[serde(rename = "subagent")]
    Subagent,
    #[serde(rename = "other")]
    Other,
}

impl BackgroundItemKind {
    pub const ALL: &'static [Self] = &[Self::Shell, Self::Subagent, Self::Other];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::Subagent => "subagent",
            Self::Other => "other",
        }
    }
}
super::word!(BackgroundItemKind);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BackgroundWork {
    pub run_id: String,
    pub idle: bool,
    pub tasks: Vec<BackgroundItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum BoardEvent {
    #[serde(rename = "hello")]
    Hello { host_id: String, boot: String, seq: i64 },
    #[serde(rename = "resync")]
    Resync { seq: i64 },
    #[serde(rename = "task")]
    Task { task: Task, seq: i64 },
    #[serde(rename = "task_patch")]
    TaskPatch { id: String, patch: TaskDelta, seq: i64 },
    #[serde(rename = "task_deleted")]
    TaskDeleted {
        id: String,
        #[serde(default)]
        project_id: Option<String>,
        seq: i64,
    },
    #[serde(rename = "project")]
    Project { project: Project, seq: i64 },
    #[serde(rename = "project_deleted")]
    ProjectDeleted { id: String, seq: i64 },
    #[serde(rename = "profiles_changed")]
    ProfilesChanged { profiles: Vec<Profile>, configs: Vec<AgentConfig>, seq: i64 },
    #[serde(rename = "settings_changed")]
    SettingsChanged { settings: HostSettings, seq: i64 },
    #[serde(rename = "agent_tools_changed")]
    AgentToolsChanged { seq: i64 },
    #[serde(rename = "pens")]
    Pens { profile_id: String, pens: Vec<Pen>, seq: i64 },
    #[serde(rename = "usage")]
    Usage { usage: Usage, seq: i64 },
    #[serde(rename = "approval_rules")]
    ApprovalRules { profile_id: String, rules: ApprovalRulesView, seq: i64 },
    #[serde(rename = "approval_log")]
    ApprovalLog { profile_id: String, task_id: String, action: ApprovalAction, seq: i64 },
    #[serde(rename = "approval")]
    Approval {
        request_id: String,
        #[serde(default)]
        approval: Option<Value>,
        seq: i64,
    },
    #[serde(rename = "restart")]
    Restart {
        phase: RestartPhase,
        #[serde(default)]
        error: Option<String>,
        seq: i64,
    },
    #[serde(rename = "restart_log")]
    RestartLog { line: String, seq: i64 },
    #[serde(rename = "release_checked")]
    ReleaseChecked { seq: i64 },
    #[serde(rename = "release_download")]
    ReleaseDownload {
        #[serde(default)]
        download: Option<ReleaseDownload>,
        seq: i64,
    },
    #[serde(rename = "checkpoints")]
    Checkpoints { task_id: String, seq: i64 },
    #[serde(rename = "assistant_reply")]
    AssistantReply { task_id: String, profile_id: String, seq: i64 },
    #[serde(rename = "routine_report")]
    RoutineReport { id: String, task_id: String, automation: String, outcome: BoardWatchAnswerOutcome, text: String, seq: i64 },
    #[serde(rename = "automations_changed")]
    AutomationsChanged {
        #[serde(default)]
        project_id: Option<String>,
        profile_id: String,
        automation_id: String,
        seq: i64,
    },
    #[serde(rename = "docs")]
    Docs {
        profile_id: String,
        slug: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deleted: Option<bool>,
        seq: i64,
    },
    #[serde(rename = "doc_comments")]
    DocComments { profile_id: String, slug: String, seq: i64 },
    #[serde(rename = "docs_site")]
    DocsSite { profile_id: String, seq: i64 },
    #[serde(rename = "workflows_changed")]
    WorkflowsChanged { project_id: String, workflow_id: String, seq: i64 },
    #[serde(rename = "workflow_runs_changed")]
    WorkflowRunsChanged { task_id: String, seq: i64 },
    #[serde(rename = "plugin")]
    Plugin {
        plugin: String,
        topic: String,
        #[serde(default)]
        profile_id: Option<String>,
        data: Value,
        reload: bool,
        seq: i64,
    },
    #[serde(rename = "learning")]
    Learning {
        profile_id: String,
        #[serde(default)]
        project_id: Option<String>,
        subject_id: String,
        removed: bool,
        seq: i64,
    },
    #[serde(rename = "images")]
    Images { project_id: String, seq: i64 },
}

impl Default for BoardEvent {
    fn default() -> Self {
        Self::Hello { host_id: Default::default(), boot: Default::default(), seq: Default::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoardPreviewStatusPayload {
    pub url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoardSnapshot {
    pub r#type: String,
    pub seq: i64,
    pub profiles: Vec<Profile>,
    pub configs: Vec<AgentConfig>,
    pub projects: Vec<Project>,
    pub archived_projects: Vec<Project>,
    pub tasks: Vec<Task>,
    pub pens: Vec<Pen>,
    pub settings: HostSettings,
    pub usage: Vec<Usage>,
    pub approvals: Vec<Value>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BoardWatchAnswerOutcome {
    #[default]
    #[serde(rename = "reported")]
    Reported,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "asked")]
    Asked,
}

impl BoardWatchAnswerOutcome {
    pub const ALL: &'static [Self] = &[Self::Reported, Self::Failed, Self::Asked];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reported => "reported",
            Self::Failed => "failed",
            Self::Asked => "asked",
        }
    }
}
super::word!(BoardWatchAnswerOutcome);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoardWatchPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<BoardWatchPayloadSince>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deltas: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoardWatchPayloadSince {
    pub boot: String,
    pub seq: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Branch {
    pub name: String,
    pub remote: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BriefFeedback {
    #[serde(default)]
    pub line: Option<String>,
    pub content: String,
    #[serde(default)]
    pub commit: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BriefItem {
    pub kind: BriefKind,
    pub topic: String,
    pub title: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BriefKind {
    #[default]
    #[serde(rename = "calendar")]
    Calendar,
    #[serde(rename = "mail")]
    Mail,
    #[serde(rename = "drive")]
    Drive,
    #[serde(rename = "board")]
    Board,
    #[serde(rename = "other")]
    Other,
}

impl BriefKind {
    pub const ALL: &'static [Self] = &[Self::Calendar, Self::Mail, Self::Drive, Self::Board, Self::Other];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Calendar => "calendar",
            Self::Mail => "mail",
            Self::Drive => "drive",
            Self::Board => "board",
            Self::Other => "other",
        }
    }
}
super::word!(BriefKind);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BriefRating {
    #[default]
    #[serde(rename = "up")]
    Up,
    #[serde(rename = "down")]
    Down,
    #[serde(rename = "clear")]
    Clear,
}

impl BriefRating {
    pub const ALL: &'static [Self] = &[Self::Up, Self::Down, Self::Clear];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Clear => "clear",
        }
    }
}
super::word!(BriefRating);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BringResult {
    pub import: TeleportImport,
    pub imported: Vec<String>,
    pub skipped: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BringSignIns {
    pub id: String,
    pub browser: String,
    pub profile: String,
    pub sites: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wipe_after: Option<WipeAfter>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum BrowserClientFrame {
    #[serde(rename = "ack")]
    Ack,
    #[serde(rename = "resize")]
    Resize { width: i64, height: i64 },
    #[serde(rename = "mouse")]
    Mouse {
        action: BrowserClientFrameAction,
        x: f64,
        y: f64,
        button: BrowserClientFrameButton,
        buttons: i64,
        #[serde(rename = "clickCount")]
        click_count: i64,
        modifiers: i64,
    },
    #[serde(rename = "wheel")]
    Wheel { x: f64, y: f64, dx: f64, dy: f64, modifiers: i64 },
    #[serde(rename = "key")]
    Key {
        action: BrowserClientFrameAction2,
        key: String,
        code: String,
        #[serde(rename = "keyCode")]
        key_code: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        modifiers: i64,
    },
    #[serde(rename = "text")]
    Text { text: String },
    #[serde(rename = "navigate")]
    Navigate { url: String },
    #[serde(rename = "go")]
    Go { go: BrowserClientFrameGo },
}

impl Default for BrowserClientFrame {
    fn default() -> Self {
        Self::Ack
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BrowserClientFrameAction {
    #[default]
    #[serde(rename = "down")]
    Down,
    #[serde(rename = "up")]
    Up,
    #[serde(rename = "move")]
    Move,
}

impl BrowserClientFrameAction {
    pub const ALL: &'static [Self] = &[Self::Down, Self::Up, Self::Move];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Up => "up",
            Self::Move => "move",
        }
    }
}
super::word!(BrowserClientFrameAction);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BrowserClientFrameAction2 {
    #[default]
    #[serde(rename = "down")]
    Down,
    #[serde(rename = "up")]
    Up,
}

impl BrowserClientFrameAction2 {
    pub const ALL: &'static [Self] = &[Self::Down, Self::Up];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Up => "up",
        }
    }
}
super::word!(BrowserClientFrameAction2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BrowserClientFrameButton {
    #[default]
    #[serde(rename = "none")]
    None,
    #[serde(rename = "left")]
    Left,
    #[serde(rename = "middle")]
    Middle,
    #[serde(rename = "right")]
    Right,
}

impl BrowserClientFrameButton {
    pub const ALL: &'static [Self] = &[Self::None, Self::Left, Self::Middle, Self::Right];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Left => "left",
            Self::Middle => "middle",
            Self::Right => "right",
        }
    }
}
super::word!(BrowserClientFrameButton);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BrowserClientFrameGo {
    #[default]
    #[serde(rename = "back")]
    Back,
    #[serde(rename = "forward")]
    Forward,
    #[serde(rename = "reload")]
    Reload,
    #[serde(rename = "stop")]
    Stop,
}

impl BrowserClientFrameGo {
    pub const ALL: &'static [Self] = &[Self::Back, Self::Forward, Self::Reload, Self::Stop];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Back => "back",
            Self::Forward => "forward",
            Self::Reload => "reload",
            Self::Stop => "stop",
        }
    }
}
super::word!(BrowserClientFrameGo);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BrowserKind {
    #[default]
    #[serde(rename = "chromium")]
    Chromium,
    #[serde(rename = "firefox")]
    Firefox,
}

impl BrowserKind {
    pub const ALL: &'static [Self] = &[Self::Chromium, Self::Firefox];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chromium => "chromium",
            Self::Firefox => "firefox",
        }
    }
}
super::word!(BrowserKind);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrowserOpenAnswer {
    pub ticket: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrowserOpenPayload {
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrowserPage {
    pub url: String,
    pub title: String,
    pub loading: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrowserPanePayload {
    pub task_id: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BrowserRole {
    #[default]
    #[serde(rename = "view")]
    View,
    #[serde(rename = "desktop")]
    Desktop,
}

impl BrowserRole {
    pub const ALL: &'static [Self] = &[Self::View, Self::Desktop];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::View => "view",
            Self::Desktop => "desktop",
        }
    }
}
super::word!(BrowserRole);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum BrowserServerFrame {
    #[serde(rename = "page")]
    Page { url: String, title: String, loading: bool },
    #[serde(rename = "viewport")]
    Viewport { width: i64, height: i64 },
    #[serde(rename = "installing")]
    Installing { phase: String, received: f64, total: f64 },
    #[serde(rename = "desktop")]
    Desktop,
    #[serde(rename = "error")]
    Error { message: String },
}

impl Default for BrowserServerFrame {
    fn default() -> Self {
        Self::Page { url: Default::default(), title: Default::default(), loading: Default::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrowserSource {
    pub key: String,
    pub kind: BrowserKind,
    pub label: String,
    pub profiles: Vec<BrowserSourceProfile>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrowserSourceProfile {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Carries {
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub commit: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChangeSummary {
    pub thread_id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_prompt: Option<bool>,
    pub state: ChangeSummaryState,
    #[serde(default)]
    pub head: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_run: Option<String>,
    pub updated_at: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ChangeSummaryState {
    #[default]
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "done")]
    Done,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "stopped")]
    Stopped,
}

impl ChangeSummaryState {
    pub const ALL: &'static [Self] = &[Self::Running, Self::Done, Self::Failed, Self::Stopped];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}
super::word!(ChangeSummaryState);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CheckpointsRewindPayload {
    pub task_id: String,
    pub message_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CheckpointsTurnDiffPayload {
    pub task_id: String,
    pub from: i64,
    pub to: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CheckpointsTurnsAnswer1 {
    pub available: bool,
    pub turns: Vec<Turn>,
    #[serde(default)]
    pub head: Option<String>,
    #[serde(default)]
    pub rewind: Option<Rewind>,
    pub agent: Agent,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CheckpointsTurnsAnswer2 {
    pub available: bool,
    pub reason: String,
    pub turns: Vec<Turn>,
    #[serde(default)]
    pub rewind: Option<Rewind>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CloneProject {
    pub profile_id: String,
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub repo_path: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub name: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub key: Option<Option<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ColumnNode {
    pub kind: String,
    pub status: Status,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_when: Option<WorkflowDoneWhen>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rounds: Option<i64>,
    pub id: String,
    pub x: f64,
    pub y: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<WorkflowJoin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Command {
    #[serde(rename = "send")]
    Send {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
        text: String,
    },
    #[serde(rename = "interrupt")]
    Interrupt {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
    },
    #[serde(rename = "respond")]
    Respond {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
        request_id: String,
        resolution: RequestResolution,
    },
    #[serde(rename = "set_options")]
    SetOptions {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<Effort>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        permission_mode: Option<ThreadPermissionMode>,
    },
    #[serde(rename = "rewind")]
    Rewind {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
        item_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<bool>,
    },
    #[serde(rename = "new_session")]
    NewSession {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
    },
    #[serde(rename = "compact")]
    Compact {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
    },
}

impl Default for Command {
    fn default() -> Self {
        Self::Send { thread_id: Default::default(), text: Default::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactBoardSnapshot {
    pub r#type: String,
    pub seq: i64,
    pub profiles: Vec<Profile>,
    pub configs: Vec<AgentConfig>,
    pub projects: Vec<Project>,
    pub archived_projects: Vec<Project>,
    pub tasks: Vec<CompactTask>,
    pub pens: Vec<Pen>,
    pub settings: HostSettings,
    pub usage: Vec<Usage>,
    pub approvals: Vec<Value>,
    pub compact: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactBoardSnapshotApprovalAutomation {
    pub request_id: String,
    pub status: CompactBoardSnapshotApprovalToolStatus,
    #[serde(default)]
    pub note: Option<String>,
    pub task_id: String,
    pub created_at: String,
    pub kind: String,
    pub tool_name: CompactBoardSnapshotApprovalAutomationToolName,
    pub input: CompactBoardSnapshotApprovalAutomationInput,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactBoardSnapshotApprovalAutomationInput {
    pub op: CompactBoardSnapshotApprovalAutomationInputOp,
    #[serde(default)]
    pub project: Option<ProjectChangeProject>,
    #[serde(default)]
    pub profile: Option<CompactBoardSnapshotApprovalAutomationInputProfile>,
    #[serde(default)]
    pub task: Option<ProjectChangeTask>,
    pub automation: CompactBoardSnapshotApprovalAutomationInputAutomation,
    #[serde(default)]
    pub before: Option<CompactBoardSnapshotApprovalAutomationInputAutomation>,
    #[serde(default)]
    pub changes: Option<Vec<String>>,
    #[serde(default)]
    pub time_zone: Option<HostTimeZone>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactBoardSnapshotApprovalAutomationInputAutomation {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub trigger: Value,
    pub action: Value,
    pub signed: bool,
    #[serde(default)]
    pub target: Option<CompactBoardSnapshotApprovalAutomationInputAutomationTarget>,
    #[serde(default)]
    pub config: Option<CompactBoardSnapshotApprovalAutomationInputAutomationConfig>,
    pub active_hours: Value,
    #[serde(default)]
    pub precheck: Option<String>,
    #[serde(default)]
    pub budget_usd: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactBoardSnapshotApprovalAutomationInputAutomationConfig {
    pub id: String,
    pub name: String,
    pub agent: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactBoardSnapshotApprovalAutomationInputAutomationTarget {
    pub id: String,
    pub key: String,
    pub title: String,
    pub status: Status,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum CompactBoardSnapshotApprovalAutomationInputOp {
    #[default]
    #[serde(rename = "create")]
    Create,
    #[serde(rename = "update")]
    Update,
    #[serde(rename = "delete")]
    Delete,
}

impl CompactBoardSnapshotApprovalAutomationInputOp {
    pub const ALL: &'static [Self] = &[Self::Create, Self::Update, Self::Delete];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }
}
super::word!(CompactBoardSnapshotApprovalAutomationInputOp);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactBoardSnapshotApprovalAutomationInputProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub host: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum CompactBoardSnapshotApprovalAutomationToolName {
    #[default]
    #[serde(rename = "create_automation")]
    CreateAutomation,
    #[serde(rename = "update_automation")]
    UpdateAutomation,
    #[serde(rename = "delete_automation")]
    DeleteAutomation,
}

impl CompactBoardSnapshotApprovalAutomationToolName {
    pub const ALL: &'static [Self] = &[Self::CreateAutomation, Self::UpdateAutomation, Self::DeleteAutomation];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::CreateAutomation => "create_automation",
            Self::UpdateAutomation => "update_automation",
            Self::DeleteAutomation => "delete_automation",
        }
    }
}
super::word!(CompactBoardSnapshotApprovalAutomationToolName);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactBoardSnapshotApprovalDeleteTask {
    pub request_id: String,
    pub status: CompactBoardSnapshotApprovalToolStatus,
    #[serde(default)]
    pub note: Option<String>,
    pub task_id: String,
    pub created_at: String,
    pub kind: String,
    pub tool_name: String,
    pub input: TaskDeletion,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactBoardSnapshotApprovalProject {
    pub request_id: String,
    pub status: CompactBoardSnapshotApprovalToolStatus,
    #[serde(default)]
    pub note: Option<String>,
    pub task_id: String,
    pub created_at: String,
    pub kind: String,
    pub tool_name: String,
    pub input: ProjectChange,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactBoardSnapshotApprovalProject2 {
    pub request_id: String,
    pub status: CompactBoardSnapshotApprovalToolStatus,
    #[serde(default)]
    pub note: Option<String>,
    pub task_id: String,
    pub created_at: String,
    pub kind: String,
    pub tool_name: String,
    pub input: ProjectCreation,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactBoardSnapshotApprovalTool {
    pub request_id: String,
    pub status: CompactBoardSnapshotApprovalToolStatus,
    #[serde(default)]
    pub note: Option<String>,
    pub task_id: String,
    pub created_at: String,
    pub kind: String,
    pub tool_name: String,
    pub input: Value,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum CompactBoardSnapshotApprovalToolStatus {
    #[default]
    #[serde(rename = "pending")]
    Pending,
    #[serde(rename = "allowed")]
    Allowed,
    #[serde(rename = "denied")]
    Denied,
    #[serde(rename = "expired")]
    Expired,
    #[serde(rename = "skipped")]
    Skipped,
}

impl CompactBoardSnapshotApprovalToolStatus {
    pub const ALL: &'static [Self] = &[Self::Pending, Self::Allowed, Self::Denied, Self::Expired, Self::Skipped];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Allowed => "allowed",
            Self::Denied => "denied",
            Self::Expired => "expired",
            Self::Skipped => "skipped",
        }
    }
}
super::word!(CompactBoardSnapshotApprovalToolStatus);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactBoardSnapshotApprovalWorkflow {
    pub request_id: String,
    pub status: CompactBoardSnapshotApprovalToolStatus,
    #[serde(default)]
    pub note: Option<String>,
    pub task_id: String,
    pub created_at: String,
    pub kind: String,
    pub tool_name: CompactBoardSnapshotApprovalWorkflowToolName,
    pub input: WorkflowChange,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum CompactBoardSnapshotApprovalWorkflowToolName {
    #[default]
    #[serde(rename = "create_workflow")]
    CreateWorkflow,
    #[serde(rename = "update_workflow")]
    UpdateWorkflow,
    #[serde(rename = "delete_workflow")]
    DeleteWorkflow,
}

impl CompactBoardSnapshotApprovalWorkflowToolName {
    pub const ALL: &'static [Self] = &[Self::CreateWorkflow, Self::UpdateWorkflow, Self::DeleteWorkflow];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::CreateWorkflow => "create_workflow",
            Self::UpdateWorkflow => "update_workflow",
            Self::DeleteWorkflow => "delete_workflow",
        }
    }
}
super::word!(CompactBoardSnapshotApprovalWorkflowToolName);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactTask {
    pub id: String,
    pub profile_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub kind: TaskKind,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub task_type: Option<TaskType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<DocumentLabel>>,
    #[serde(default)]
    pub group_name: Option<String>,
    pub number: i64,
    pub key: String,
    #[serde(default)]
    pub pen_id: Option<String>,
    #[serde(default)]
    pub fanout_id: Option<String>,
    #[serde(default)]
    pub created_by: Option<String>,
    #[serde(default)]
    pub lead_id: Option<String>,
    #[serde(default)]
    pub learning_subject_id: Option<String>,
    #[serde(default)]
    pub assistant_project_id: Option<String>,
    pub position: f64,
    #[serde(default)]
    pub work_dir: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub status: Status,
    #[serde(default)]
    pub resolution: Option<Resolution>,
    #[serde(default)]
    pub done_at: Option<String>,
    #[serde(default)]
    pub attention_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starred: Option<bool>,
    #[serde(default)]
    pub remind_at: Option<String>,
    #[serde(default)]
    pub reminder: Option<String>,
    #[serde(default)]
    pub preview_url: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub pr_checks: Option<PrChecks>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_links: Option<Vec<ExternalLink>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todos: Option<Vec<Todo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracked: Option<Vec<TrackedItem>>,
    #[serde(default)]
    pub context: Option<Context>,
    #[serde(default)]
    pub document_at: Option<String>,
    pub cost_usd: f64,
    pub last_activity_at: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_worktree: Option<bool>,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_state: Option<WorktreeState>,
    #[serde(default)]
    pub worktree_error: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub set_branch: Option<String>,
    #[serde(default)]
    pub start_from: Option<StartFrom>,
    #[serde(default)]
    pub merges_into: Option<String>,
    #[serde(default)]
    pub carries: Option<Carries>,
    #[serde(default)]
    pub restack: Option<AssistantTaskRestack>,
    #[serde(default)]
    pub github_stack: Option<i64>,
    #[serde(default)]
    pub stack_title: Option<String>,
    #[serde(default)]
    pub stack_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack_pinned: Option<bool>,
    #[serde(default)]
    pub stack_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merging: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remerge: Option<bool>,
    #[serde(default)]
    pub merge_approval: Option<AssistantTaskMergeApproval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depends_on: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<bool>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<bool>,
    #[serde(default)]
    pub run_started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steerable: Option<bool>,
    #[serde(default)]
    pub limit_reset_at: Option<String>,
    #[serde(default)]
    pub model_fallback: Option<ModelFallback>,
    #[serde(default)]
    pub agent_wait: Option<AgentWait>,
    #[serde(default)]
    pub background_work: Option<BackgroundWork>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub servers: Option<Vec<TaskServer>>,
    #[serde(default)]
    pub queued_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steering: Option<Vec<Steer>>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<Effort>,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default)]
    pub output_style: Option<String>,
    #[serde(default)]
    pub claude_config_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_allow: Option<Vec<String>>,
    #[serde(default)]
    pub review: Option<Review>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_unread: Option<bool>,
    #[serde(default)]
    pub settled_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summaries: Option<Vec<ChangeSummary>>,
    #[serde(default)]
    pub rewind: Option<Rewind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_omitted: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Compaction {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, Value>>,
    pub r#type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<ItemTrigger>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_before: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigArchive {
    pub archive: String,
    pub files: Vec<String>,
    pub bytes: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigsCreatePayload {
    pub config: NewAgentConfig,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigsImportArchiveAnswer {
    pub dir: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigsImportArchivePayload {
    pub id: String,
    pub archive: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overwrite: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigsUpdatePayload {
    pub id: String,
    pub patch: AgentConfigPatch,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Conflict {
    pub _tag: String,
    pub reason: ConflictReason,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ConflictReason {
    #[default]
    #[serde(rename = "agent_running")]
    AgentRunning,
    #[serde(rename = "worktree_made")]
    WorktreeMade,
    #[serde(rename = "merging")]
    Merging,
    #[serde(rename = "todos_unfinished")]
    TodosUnfinished,
    #[serde(rename = "pr_not_approved")]
    PrNotApproved,
    #[serde(rename = "changed_meanwhile")]
    ChangedMeanwhile,
    #[serde(rename = "has_session")]
    HasSession,
    #[serde(rename = "archived")]
    Archived,
    #[serde(rename = "already_running")]
    AlreadyRunning,
    #[serde(rename = "not_pending")]
    NotPending,
    #[serde(rename = "moved_on")]
    MovedOn,
    #[serde(rename = "duplicate_name")]
    DuplicateName,
    #[serde(rename = "restart_in_progress")]
    RestartInProgress,
    #[serde(rename = "in_use")]
    InUse,
    #[serde(rename = "worktree_kept")]
    WorktreeKept,
    #[serde(rename = "git_refused")]
    GitRefused,
    #[serde(rename = "whole_repository")]
    WholeRepository,
    #[serde(rename = "pr_not_open")]
    PrNotOpen,
    #[serde(rename = "nothing_failed")]
    NothingFailed,
    #[serde(rename = "nothing_to_choose")]
    NothingToChoose,
    #[serde(rename = "stack_not_ready")]
    StackNotReady,
    #[serde(rename = "not_connected")]
    NotConnected,
    #[serde(rename = "no_task")]
    NoTask,
    #[serde(rename = "nothing_to_send")]
    NothingToSend,
    #[serde(rename = "no_profile")]
    NoProfile,
}

impl ConflictReason {
    pub const ALL: &'static [Self] = &[
        Self::AgentRunning,
        Self::WorktreeMade,
        Self::Merging,
        Self::TodosUnfinished,
        Self::PrNotApproved,
        Self::ChangedMeanwhile,
        Self::HasSession,
        Self::Archived,
        Self::AlreadyRunning,
        Self::NotPending,
        Self::MovedOn,
        Self::DuplicateName,
        Self::RestartInProgress,
        Self::InUse,
        Self::WorktreeKept,
        Self::GitRefused,
        Self::WholeRepository,
        Self::PrNotOpen,
        Self::NothingFailed,
        Self::NothingToChoose,
        Self::StackNotReady,
        Self::NotConnected,
        Self::NoTask,
        Self::NothingToSend,
        Self::NoProfile,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AgentRunning => "agent_running",
            Self::WorktreeMade => "worktree_made",
            Self::Merging => "merging",
            Self::TodosUnfinished => "todos_unfinished",
            Self::PrNotApproved => "pr_not_approved",
            Self::ChangedMeanwhile => "changed_meanwhile",
            Self::HasSession => "has_session",
            Self::Archived => "archived",
            Self::AlreadyRunning => "already_running",
            Self::NotPending => "not_pending",
            Self::MovedOn => "moved_on",
            Self::DuplicateName => "duplicate_name",
            Self::RestartInProgress => "restart_in_progress",
            Self::InUse => "in_use",
            Self::WorktreeKept => "worktree_kept",
            Self::GitRefused => "git_refused",
            Self::WholeRepository => "whole_repository",
            Self::PrNotOpen => "pr_not_open",
            Self::NothingFailed => "nothing_failed",
            Self::NothingToChoose => "nothing_to_choose",
            Self::StackNotReady => "stack_not_ready",
            Self::NotConnected => "not_connected",
            Self::NoTask => "no_task",
            Self::NothingToSend => "nothing_to_send",
            Self::NoProfile => "no_profile",
        }
    }
}
super::word!(ConflictReason);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectionState {
    pub connected: bool,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Context {
    pub tokens: i64,
    #[serde(default)]
    pub max_tokens: Option<i64>,
    #[serde(default)]
    pub compact_at: Option<i64>,
    #[serde(default)]
    pub model: Option<String>,
    pub updated_at: String,
    #[serde(default)]
    pub detail_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ContextReport {
    pub stats: Vec<ContextStat>,
    pub tasks: Vec<AnalyticsTask>,
    pub projects: Vec<AnalyticsProject>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ContextStat {
    pub at: String,
    pub task_id: String,
    pub kind: String,
    #[serde(default)]
    pub tokens: Option<i64>,
    #[serde(default)]
    pub start_tokens: Option<i64>,
    #[serde(default)]
    pub post_tokens: Option<i64>,
    #[serde(default)]
    pub max_tokens: Option<i64>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub duration_ms: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CopyConfig {
    pub from_host: String,
    pub to_host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overwrite: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreatedRepo {
    pub full_name: String,
    pub pushed: bool,
    #[serde(default)]
    pub push_error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DefaultPrompts {
    pub start_prompt: String,
    pub review_prompt: String,
    pub merge_prompt: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Delta {
    pub r#type: String,
    pub thread_id: String,
    pub seq: i64,
    pub item_id: String,
    pub kind: ThreadsWatchAnswerKind,
    pub offset: i64,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Deployed {
    #[serde(default)]
    pub commit: Option<String>,
    pub checked_at: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopCheck {
    pub enabled: bool,
    pub platform: String,
    #[serde(default)]
    pub release: Option<DesktopCheckRelease>,
    #[serde(default)]
    pub installed: Option<DesktopCheckInstalled>,
    #[serde(default)]
    pub install: Option<DesktopInstall>,
    pub driver: DesktopDriverStatus,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub locked: Option<bool>,
    #[serde(default)]
    pub in_use_by: Option<DesktopCheckInUseBy>,
    pub check: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopCheckInUseBy {
    pub task_id: String,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopCheckInstalled {
    pub path: String,
    pub source: DesktopCheckInstalledSource,
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DesktopCheckInstalledSource {
    #[default]
    #[serde(rename = "installed")]
    Installed,
    #[serde(rename = "env")]
    Env,
    #[serde(rename = "path")]
    Path,
}

impl DesktopCheckInstalledSource {
    pub const ALL: &'static [Self] = &[Self::Installed, Self::Env, Self::Path];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Env => "env",
            Self::Path => "path",
        }
    }
}
super::word!(DesktopCheckInstalledSource);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopCheckRelease {
    pub version: String,
    pub bytes: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopDriverStatus {
    pub state: DesktopDriverStatusState,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub last_call_at: Option<String>,
    pub tools: i64,
    pub stderr: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DesktopDriverStatusState {
    #[default]
    #[serde(rename = "stopped")]
    Stopped,
    #[serde(rename = "starting")]
    Starting,
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "failed")]
    Failed,
}

impl DesktopDriverStatusState {
    pub const ALL: &'static [Self] = &[Self::Stopped, Self::Starting, Self::Running, Self::Failed];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Failed => "failed",
        }
    }
}
super::word!(DesktopDriverStatusState);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopFrame {
    pub mime: String,
    pub data: String,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub pid: Option<i64>,
    #[serde(default)]
    pub window_id: Option<i64>,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopFramePayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub if_none_match: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopFrameResult {
    #[serde(default)]
    pub frame: Option<DesktopFrame>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchanged: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopInstall {
    pub version: String,
    pub phase: DesktopInstallPhase,
    pub received: i64,
    pub total: i64,
    #[serde(default)]
    pub error: Option<String>,
    pub started_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DesktopInstallPhase {
    #[default]
    #[serde(rename = "downloading")]
    Downloading,
    #[serde(rename = "verifying")]
    Verifying,
    #[serde(rename = "unpacking")]
    Unpacking,
    #[serde(rename = "done")]
    Done,
    #[serde(rename = "failed")]
    Failed,
}

impl DesktopInstallPhase {
    pub const ALL: &'static [Self] = &[Self::Downloading, Self::Verifying, Self::Unpacking, Self::Done, Self::Failed];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Downloading => "downloading",
            Self::Verifying => "verifying",
            Self::Unpacking => "unpacking",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}
super::word!(DesktopInstallPhase);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopOp {
    pub id: String,
    pub task_id: String,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub op_id: Option<String>,
    pub tool: DesktopOpTool,
    pub summary: String,
    pub status: DesktopOpStatus,
    #[serde(default)]
    pub result: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DesktopOpStatus {
    #[default]
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "ok")]
    Ok,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "interrupted")]
    Interrupted,
}

impl DesktopOpStatus {
    pub const ALL: &'static [Self] = &[Self::Running, Self::Ok, Self::Failed, Self::Interrupted];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
        }
    }
}
super::word!(DesktopOpStatus);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DesktopOpTool {
    #[default]
    #[serde(rename = "act")]
    Act,
    #[serde(rename = "launch")]
    Launch,
    #[serde(rename = "clipboard")]
    Clipboard,
}

impl DesktopOpTool {
    pub const ALL: &'static [Self] = &[Self::Act, Self::Launch, Self::Clipboard];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Act => "act",
            Self::Launch => "launch",
            Self::Clipboard => "clipboard",
        }
    }
}
super::word!(DesktopOpTool);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopSetEnabledPayload {
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopShell {
    #[serde(default)]
    pub version: Option<String>,
    pub install: String,
    #[serde(default)]
    pub path: Option<String>,
    pub outdated: bool,
    #[serde(default)]
    pub package: Option<ReleaseAsset>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopStatus {
    pub enabled: bool,
    pub platform: String,
    #[serde(default)]
    pub release: Option<DesktopCheckRelease>,
    #[serde(default)]
    pub installed: Option<DesktopCheckInstalled>,
    #[serde(default)]
    pub install: Option<DesktopInstall>,
    pub driver: DesktopDriverStatus,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub locked: Option<bool>,
    #[serde(default)]
    pub in_use_by: Option<DesktopCheckInUseBy>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DesktopTarget {
    pub pid: i64,
    #[serde(default)]
    pub window_id: Option<i64>,
    pub at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub created_at: String,
    #[serde(default)]
    pub last_used_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DeviceList {
    pub devices: Vec<Device>,
    #[serde(default)]
    pub pairing: Option<Pairing>,
    #[serde(default)]
    pub current: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DiffResult {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub merge_base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commits: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untracked: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub is_git: bool,
    pub hidden: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DirListing {
    pub path: String,
    #[serde(default)]
    pub parent: Option<String>,
    pub exists: bool,
    pub is_git: bool,
    pub entries: Vec<DirEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DiskProject {
    pub id: String,
    pub name: String,
    pub key: String,
    pub repo_path: String,
    #[serde(default)]
    pub repo: Option<DiskSize>,
    #[serde(default)]
    pub git: Option<DiskSize>,
    pub worktrees: Vec<DiskWorktree>,
    pub other: DiskSize,
    pub runs: DiskSize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DiskReport {
    pub projects: Vec<DiskProject>,
    pub scratch: DiskSize,
    pub runs: DiskSize,
    pub runs_kept_days: i64,
    #[serde(default)]
    pub database: Option<f64>,
    #[serde(default)]
    pub backups: Option<DiskSize>,
    #[serde(default)]
    pub filesystem: Option<DiskReportFilesystem>,
    pub elapsed_ms: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DiskReportFilesystem {
    pub total: f64,
    pub free: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DiskSize {
    pub bytes: f64,
    pub files: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DiskWorktree {
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub number: Option<i64>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    pub path: String,
    pub size: DiskSize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DocumentLabel {
    #[default]
    #[serde(rename = "plan")]
    Plan,
    #[serde(rename = "artifact")]
    Artifact,
    #[serde(rename = "diagram")]
    Diagram,
}

impl DocumentLabel {
    pub const ALL: &'static [Self] = &[Self::Plan, Self::Artifact, Self::Diagram];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Artifact => "artifact",
            Self::Diagram => "diagram",
        }
    }
}
super::word!(DocumentLabel);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DocumentVersion {
    pub version: i64,
    pub open: bool,
    pub created_at: String,
    pub updated_at: String,
    pub size: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Effort {
    #[default]
    #[serde(rename = "minimal")]
    Minimal,
    #[serde(rename = "low")]
    Low,
    #[serde(rename = "medium")]
    Medium,
    #[serde(rename = "high")]
    High,
    #[serde(rename = "xhigh")]
    Xhigh,
    #[serde(rename = "max")]
    Max,
    #[serde(rename = "ultra")]
    Ultra,
}

impl Effort {
    pub const ALL: &'static [Self] = &[Self::Minimal, Self::Low, Self::Medium, Self::High, Self::Xhigh, Self::Max, Self::Ultra];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
            Self::Ultra => "ultra",
        }
    }
}
super::word!(Effort);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EventLoopReport {
    pub since: String,
    pub stall_log_ms: f64,
    #[serde(default)]
    pub delay_ms: Option<EventLoopReportDelayMs>,
    pub stalls: Vec<EventLoopReportStall>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EventLoopReportDelayMs {
    pub count: i64,
    pub min: f64,
    pub mean: f64,
    pub p50: f64,
    pub p90: f64,
    pub p99: f64,
    pub max: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EventLoopReportStall {
    pub at: String,
    pub ms: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ExperimentId {
    #[default]
    #[serde(rename = "fold_turns")]
    FoldTurns,
    #[serde(rename = "draft_cards")]
    DraftCards,
    #[serde(rename = "check_ins")]
    CheckIns,
    #[serde(rename = "a2ui")]
    A2ui,
    #[serde(rename = "code_mode")]
    CodeMode,
    #[serde(rename = "claude_chrome")]
    ClaudeChrome,
    #[serde(rename = "learning")]
    Learning,
}

impl ExperimentId {
    pub const ALL: &'static [Self] = &[Self::FoldTurns, Self::DraftCards, Self::CheckIns, Self::A2ui, Self::CodeMode, Self::ClaudeChrome, Self::Learning];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::FoldTurns => "fold_turns",
            Self::DraftCards => "draft_cards",
            Self::CheckIns => "check_ins",
            Self::A2ui => "a2ui",
            Self::CodeMode => "code_mode",
            Self::ClaudeChrome => "claude_chrome",
            Self::Learning => "learning",
        }
    }
}
super::word!(ExperimentId);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct External {
    pub _tag: String,
    pub service: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExternalLink {
    pub provider: String,
    pub id: String,
    pub url: String,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FanoutFacts {
    pub id: String,
    pub run_secs: f64,
    pub runs: i64,
    pub working: bool,
    pub uncommitted: Vec<String>,
    pub uncommitted_count: i64,
    #[serde(default)]
    pub uncommitted_error: Option<String>,
    pub stray_commits: i64,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub pushed: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub op: FileChangeOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_to: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum FileChangeOp {
    #[default]
    #[serde(rename = "add")]
    Add,
    #[serde(rename = "update")]
    Update,
    #[serde(rename = "delete")]
    Delete,
}

impl FileChangeOp {
    pub const ALL: &'static [Self] = &[Self::Add, Self::Update, Self::Delete];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }
}
super::word!(FileChangeOp);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub path: String,
    pub op: FilterOp,
    pub value: Value,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum FilterOp {
    #[default]
    #[serde(rename = "equals")]
    Equals,
    #[serde(rename = "not_equals")]
    NotEquals,
    #[serde(rename = "starts_with")]
    StartsWith,
    #[serde(rename = "contains")]
    Contains,
    #[serde(rename = "in")]
    In,
    #[serde(rename = "not_in")]
    NotIn,
    #[serde(rename = "exists")]
    Exists,
    #[serde(rename = "not_exists")]
    NotExists,
}

impl FilterOp {
    pub const ALL: &'static [Self] = &[Self::Equals, Self::NotEquals, Self::StartsWith, Self::Contains, Self::In, Self::NotIn, Self::Exists, Self::NotExists];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Equals => "equals",
            Self::NotEquals => "not_equals",
            Self::StartsWith => "starts_with",
            Self::Contains => "contains",
            Self::In => "in",
            Self::NotIn => "not_in",
            Self::Exists => "exists",
            Self::NotExists => "not_exists",
        }
    }
}
super::word!(FilterOp);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Forbidden {
    pub _tag: String,
    pub scope: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FoundHost {
    #[serde(default)]
    pub host_id: Option<String>,
    pub name: String,
    pub url: String,
    pub via: FoundHostVia,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub protocol: Option<i64>,
    #[serde(default)]
    pub capabilities: Option<Vec<String>>,
    pub linked: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum FoundHostVia {
    #[default]
    #[serde(rename = "lan")]
    Lan,
    #[serde(rename = "tailscale")]
    Tailscale,
    #[serde(rename = "mesh")]
    Mesh,
}

impl FoundHostVia {
    pub const ALL: &'static [Self] = &[Self::Lan, Self::Tailscale, Self::Mesh];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lan => "lan",
            Self::Tailscale => "tailscale",
            Self::Mesh => "mesh",
        }
    }
}
super::word!(FoundHostVia);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitApplyPayload {
    pub id: String,
    pub patch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverse: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitCommit {
    pub sha: String,
    pub author: String,
    pub time: f64,
    pub subject: String,
    pub on_branch: bool,
    pub unpushed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitCommitAnswer {
    pub head: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitCommitPayload {
    pub id: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amend: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reword: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitDiffPayload {
    pub id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untracked: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitDiscardPayload {
    pub id: String,
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitFile {
    pub path: String,
    #[serde(default)]
    pub orig_path: Option<String>,
    pub x: String,
    pub y: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitFileContent {
    pub path: String,
    pub size: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub too_large: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_utf8: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitFileDiff {
    pub patch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub too_large: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_utf8: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitFilesPayload {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitReadFilePayload {
    pub id: String,
    pub path: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum GitResetMode {
    #[default]
    #[serde(rename = "soft")]
    Soft,
    #[serde(rename = "mixed")]
    Mixed,
    #[serde(rename = "hard")]
    Hard,
}

impl GitResetMode {
    pub const ALL: &'static [Self] = &[Self::Soft, Self::Mixed, Self::Hard];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Soft => "soft",
            Self::Mixed => "mixed",
            Self::Hard => "hard",
        }
    }
}
super::word!(GitResetMode);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitResetPayload {
    pub id: String,
    pub rev: String,
    pub mode: GitResetMode,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitShowPayload {
    pub id: String,
    pub rev: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stash: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitShown {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub patch: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitStagePayload {
    pub id: String,
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitStash {
    pub index: i64,
    pub sha: String,
    pub time: f64,
    pub subject: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum GitStashAction {
    #[default]
    #[serde(rename = "push")]
    Push,
    #[serde(rename = "apply")]
    Apply,
    #[serde(rename = "pop")]
    Pop,
    #[serde(rename = "drop")]
    Drop,
}

impl GitStashAction {
    pub const ALL: &'static [Self] = &[Self::Push, Self::Apply, Self::Pop, Self::Drop];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Push => "push",
            Self::Apply => "apply",
            Self::Pop => "pop",
            Self::Drop => "drop",
        }
    }
}
super::word!(GitStashAction);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitStashAnswer {
    pub output: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum GitStashMode {
    #[default]
    #[serde(rename = "all")]
    All,
    #[serde(rename = "staged")]
    Staged,
    #[serde(rename = "unstaged")]
    Unstaged,
}

impl GitStashMode {
    pub const ALL: &'static [Self] = &[Self::All, Self::Staged, Self::Unstaged];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Staged => "staged",
            Self::Unstaged => "unstaged",
        }
    }
}
super::word!(GitStashMode);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitStashPayload {
    pub id: String,
    pub action: GitStashAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<GitStashMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitStatus {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub head: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub upstream: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<i64>,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub merge_base: Option<String>,
    #[serde(default)]
    pub state: Option<RepoState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<GitFile>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commits: Option<Vec<GitCommit>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stashes: Option<Vec<GitStash>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitSymbol {
    pub name: String,
    pub hits: Vec<GitSymbolHit>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitSymbolHit {
    pub path: String,
    pub line: i64,
    pub column: i64,
    pub text: String,
    pub definition: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitSymbolPayload {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitTeardownWorktreePayload {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_branch: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitTree {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub folder: Option<String>,
    pub files: Vec<String>,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubAccount {
    pub account: String,
    pub host: String,
    pub login: String,
    pub active: bool,
    pub ok: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubAccounts {
    pub accounts: Vec<GithubAccount>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubRepo {
    pub full_name: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub private: bool,
    pub fork: bool,
    pub archived: bool,
    #[serde(default)]
    pub pushed_at: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GithubRepoList {
    #[serde(default)]
    pub account: Option<String>,
    pub repos: Vec<GithubRepo>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GlobalAgentTools {
    pub skills: Vec<Skill>,
    pub mcp_servers: Vec<McpServer>,
    pub skill_sources: Vec<SkillSource>,
    pub profile_switches: BTreeMap<String, BTreeMap<String, bool>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GoogleAccount {
    pub email: String,
    pub file: String,
    pub refresh_token: bool,
    pub private: bool,
    pub scopes: Vec<String>,
    pub missing_scopes: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GoogleFile {
    pub path: String,
    pub exists: bool,
    pub private: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GoogleServer {
    pub id: String,
    pub enabled: bool,
    pub on: bool,
    pub command: String,
    pub command_found: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GoogleStatus {
    pub connected: bool,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub problem: Option<String>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub server: Option<GoogleServer>,
    pub client_secret: GoogleFile,
    pub credentials_dir: String,
    pub accounts: Vec<GoogleAccount>,
    pub consent_command: String,
    pub host: String,
    pub consent_port: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuideAnchor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<GuideFileRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuideComment {
    pub id: String,
    pub subject_id: String,
    pub number: i64,
    pub page: String,
    pub quote: String,
    pub anchor: GuideAnchor,
    pub messages: Vec<GuideMessage>,
    pub resolved: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuideFile {
    pub root: GuideRoot,
    pub path: String,
    pub content: String,
    pub edited: bool,
    #[serde(default)]
    pub language: Option<String>,
    pub uri: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuideFileRef {
    pub root: GuideRoot,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuideMessage {
    pub by: GuideMessageBy,
    pub text: String,
    pub at: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum GuideMessageBy {
    #[default]
    #[serde(rename = "user")]
    User,
    #[serde(rename = "agent")]
    Agent,
}

impl GuideMessageBy {
    pub const ALL: &'static [Self] = &[Self::User, Self::Agent];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Agent => "agent",
        }
    }
}
super::word!(GuideMessageBy);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GuidePage {
    pub path: String,
    pub title: String,
    pub content: String,
    pub updated_at: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum GuideRoot {
    #[default]
    #[serde(rename = "repo")]
    Repo,
    #[serde(rename = "work")]
    Work,
}

impl GuideRoot {
    pub const ALL: &'static [Self] = &[Self::Repo, Self::Work];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Repo => "repo",
            Self::Work => "work",
        }
    }
}
super::word!(GuideRoot);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Health {
    pub ok: bool,
    pub host_id: String,
    pub version: String,
    pub protocol: i64,
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub r#type: String,
    pub host_id: String,
    pub boot: String,
    pub seq: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Host {
    pub id: String,
    pub name: String,
    pub local: bool,
    pub connected: bool,
    pub mode: HostMode,
    #[serde(default)]
    pub agents: Option<bool>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub protocol: Option<i64>,
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub updates_from: Option<UpdatesFrom>,
    #[serde(default)]
    pub last_seen: Option<String>,
    #[serde(default)]
    pub last_message_at: Option<String>,
    pub uplink: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<bool>,
    #[serde(default)]
    pub through: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<HostRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<LinkStatus>,
    #[serde(default)]
    pub status_reason: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum HostEffort {
    #[default]
    #[serde(rename = "low")]
    Low,
    #[serde(rename = "medium")]
    Medium,
    #[serde(rename = "high")]
    High,
    #[serde(rename = "xhigh")]
    Xhigh,
    #[serde(rename = "max")]
    Max,
}

impl HostEffort {
    pub const ALL: &'static [Self] = &[Self::Low, Self::Medium, Self::High, Self::Xhigh, Self::Max];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}
super::word!(HostEffort);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostInfo {
    pub host_id: String,
    pub host_name: String,
    pub build_id: String,
    pub version: String,
    pub protocol: i64,
    pub capabilities: Vec<String>,
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rehearsal: Option<HostInfoRehearsal>,
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub updates_from: Option<UpdatesFrom>,
    pub agents: bool,
    pub agent_clis: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<HostRole>,
    pub data_dir: String,
    pub hostname: String,
    #[serde(default)]
    pub home: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostInfoRehearsal {
    pub from: String,
    pub imported_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostListDirsPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum HostMode {
    #[default]
    #[serde(rename = "local")]
    Local,
    #[serde(rename = "outbound")]
    Outbound,
    #[serde(rename = "inbound")]
    Inbound,
    #[serde(rename = "ssh")]
    Ssh,
    #[serde(rename = "reverse")]
    Reverse,
    #[serde(rename = "hub")]
    Hub,
    #[serde(rename = "mesh")]
    Mesh,
}

impl HostMode {
    pub const ALL: &'static [Self] = &[Self::Local, Self::Outbound, Self::Inbound, Self::Ssh, Self::Reverse, Self::Hub, Self::Mesh];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Outbound => "outbound",
            Self::Inbound => "inbound",
            Self::Ssh => "ssh",
            Self::Reverse => "reverse",
            Self::Hub => "hub",
            Self::Mesh => "mesh",
        }
    }
}
super::word!(HostMode);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostOffline {
    pub _tag: String,
    pub host_id: String,
    pub host_name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostRefused {
    pub _tag: String,
    pub host_id: String,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum HostRole {
    #[default]
    #[serde(rename = "projects")]
    Projects,
    #[serde(rename = "access")]
    Access,
}

impl HostRole {
    pub const ALL: &'static [Self] = &[Self::Projects, Self::Access];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Projects => "projects",
            Self::Access => "access",
        }
    }
}
super::word!(HostRole);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostSettings {
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub default_effort: Option<HostEffort>,
    #[serde(default)]
    pub default_permission_mode: Option<PermissionMode>,
    #[serde(default)]
    pub image_generator: Option<ImageGenerator>,
    #[serde(default)]
    pub scratch_host: Option<String>,
    pub terminal_tools: Vec<TerminalTool>,
    #[serde(default)]
    pub public_url: Option<String>,
    pub release_prereleases: bool,
    #[serde(default)]
    pub socks_proxy: Option<String>,
    pub settings_sync: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experiments: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<HostRole>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostSettingsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub default_model: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub default_effort: Option<Option<HostEffort>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub default_permission_mode: Option<Option<PermissionMode>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub image_generator: Option<Option<ImageGenerator>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub scratch_host: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_tools: Option<Vec<HostSettingsPatchTerminalTool>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub public_url: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_prereleases: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub socks_proxy: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_sync: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experiments: Option<Vec<ExperimentId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<HostRole>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostSettingsPatchTerminalTool {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub command: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostTimeZone {
    #[serde(default)]
    pub name: Option<String>,
    pub offset: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostUpdateSettingsPayload {
    pub patch: HostSettingsPatch,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostUsagePayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HubHostsAddSshAnswer {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub started: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HubHostsCopyConfigAnswer {
    pub ok: bool,
    #[serde(default)]
    pub files: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HubHostsDiscoverAnswer {
    pub tailscale: bool,
    pub hosts: Vec<FoundHost>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HubHostsOpenRelayPayload {
    pub host_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#as: Option<HubHostsOpenRelayPayloadAs>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HubHostsOpenRelayPayloadAs {
    pub kind: HubHostsOpenRelayPayloadAsKind,
    pub scopes: Vec<Scope>,
    #[serde(default)]
    pub device_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum HubHostsOpenRelayPayloadAsKind {
    #[default]
    #[serde(rename = "board")]
    Board,
    #[serde(rename = "device")]
    Device,
}

impl HubHostsOpenRelayPayloadAsKind {
    pub const ALL: &'static [Self] = &[Self::Board, Self::Device];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Board => "board",
            Self::Device => "device",
        }
    }
}
super::word!(HubHostsOpenRelayPayloadAsKind);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HubHostsSshKeyAnswer {
    pub public_key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HubHostsUpdatePayload {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uplink: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HubPushSubscribePayload {
    pub endpoint: String,
    pub keys: PushKeys,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<PushEventsPatch>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HubPushUpdatePayload {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<PushEventsPatch>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ImageGenerator {
    #[default]
    #[serde(rename = "antigravity")]
    Antigravity,
    #[serde(rename = "gpt_image")]
    GptImage,
}

impl ImageGenerator {
    pub const ALL: &'static [Self] = &[Self::Antigravity, Self::GptImage];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::GptImage => "gpt_image",
        }
    }
}
super::word!(ImageGenerator);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ImagesAttachPayload {
    pub id: String,
    pub attached: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Invalid {
    pub _tag: String,
    pub field: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Item {
    #[serde(rename = "user_message")]
    UserMessage {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Map<String, Value>>,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steered: Option<bool>,
    },
    #[serde(rename = "assistant_message")]
    AssistantMessage {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Map<String, Value>>,
        text: String,
    },
    #[serde(rename = "reasoning")]
    Reasoning {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Map<String, Value>>,
        text: String,
    },
    #[serde(rename = "tool_call")]
    ToolCall {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Map<String, Value>>,
        name: String,
        kind: ToolKind,
        input: Value,
        status: ToolStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<ToolResult>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        changes: Option<Vec<FileChange>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        todos: Option<Vec<Todo>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent: Option<SubagentState>,
    },
    #[serde(rename = "compaction")]
    Compaction {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Map<String, Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger: Option<ItemTrigger>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tokens_before: Option<f64>,
    },
    #[serde(rename = "notice")]
    Notice {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Map<String, Value>>,
        level: ItemLevel,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    #[serde(rename = "turn_result")]
    TurnResult {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Map<String, Value>>,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interrupted: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<f64>,
    },
}

impl Default for Item {
    fn default() -> Self {
        Self::UserMessage {
            id: Default::default(),
            parent_id: Default::default(),
            created_at: Default::default(),
            metadata: Default::default(),
            text: Default::default(),
            steered: Default::default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ItemAdded {
    pub r#type: String,
    pub thread_id: String,
    pub seq: i64,
    pub item: Item,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ItemLevel {
    #[default]
    #[serde(rename = "info")]
    Info,
    #[serde(rename = "warning")]
    Warning,
    #[serde(rename = "error")]
    Error,
}

impl ItemLevel {
    pub const ALL: &'static [Self] = &[Self::Info, Self::Warning, Self::Error];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}
super::word!(ItemLevel);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ItemPage {
    pub thread_id: String,
    pub items: Vec<Item>,
    pub requests: Vec<ThreadRequest>,
    pub start: i64,
    pub context: Vec<i64>,
    pub seq: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ItemTrigger {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "manual")]
    Manual,
}

impl ItemTrigger {
    pub const ALL: &'static [Self] = &[Self::Auto, Self::Manual];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
        }
    }
}
super::word!(ItemTrigger);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct JoinInfo {
    pub hub_token: String,
    pub host_token: String,
    pub command: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LanguageServerTicket {
    pub ticket: String,
    pub id: String,
    pub name: String,
    pub languages: Vec<String>,
    pub repo_uri: String,
    pub work_uri: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LearningAskPayload {
    pub id: String,
    pub question: NewGuideQuestion,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LearningCreatePayload {
    pub subject: NewSubject,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LearningFilePayload {
    pub id: String,
    pub file: GuideFileRef,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LearningGuide {
    pub subject_id: String,
    #[serde(default)]
    pub published_at: Option<String>,
    pub pages: Vec<GuidePage>,
    pub comments: Vec<GuideComment>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LearningLanguageServerPayload {
    pub id: String,
    pub language: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LearningObjective {
    pub id: String,
    pub subject_id: String,
    pub number: i64,
    pub text: String,
    pub core: bool,
    pub refs: Vec<String>,
    pub kinds: Vec<QuestionKind>,
    #[serde(default)]
    pub check: Option<String>,
    pub retired: bool,
    pub created_at: String,
    pub updated_at: String,
    pub level: Level,
    pub counting: Vec<String>,
    #[serde(default)]
    pub needs: Option<ObjectiveNeeds>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LearningReplyPayload {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LearningResolvePayload {
    pub id: String,
    pub resolved: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LearningSaveFilePayload {
    pub id: String,
    pub file: GuideFileRef,
    pub content: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LearningSubject {
    pub id: String,
    pub profile_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub name: String,
    pub scope: String,
    #[serde(default)]
    pub guide: Option<String>,
    #[serde(default)]
    pub guide_at: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub commit: Option<String>,
    pub status: SubjectStatus,
    #[serde(default)]
    pub known_at: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub build_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projects: Option<Vec<String>>,
    pub created_at: String,
    pub updated_at: String,
    pub levels: LevelCounts,
    #[serde(default)]
    pub last_asked_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LearningSubjectDetail {
    pub subject: LearningSubject,
    pub objectives: Vec<LearningObjective>,
    pub questions: Vec<QuizQuestion>,
    pub known: bool,
    #[serde(default)]
    pub r#final: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LearningUpdatePayload {
    pub id: String,
    pub patch: SubjectPatch,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Level {
    #[default]
    #[serde(rename = "new")]
    New,
    #[serde(rename = "shaky")]
    Shaky,
    #[serde(rename = "solid")]
    Solid,
}

impl Level {
    pub const ALL: &'static [Self] = &[Self::New, Self::Shaky, Self::Solid];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Shaky => "shaky",
            Self::Solid => "solid",
        }
    }
}
super::word!(Level);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LevelCounts {
    pub new: i64,
    pub shaky: i64,
    pub solid: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkHello {
    pub host_id: String,
    pub name: String,
    pub protocol: i64,
    pub version: String,
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub commit: Option<String>,
    pub agents: bool,
    #[serde(default)]
    pub updates_from: Option<UpdatesFrom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<HostRole>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkRefused {
    pub _tag: String,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum LinkStatus {
    #[default]
    #[serde(rename = "connecting")]
    Connecting,
    #[serde(rename = "connected")]
    Connected,
    #[serde(rename = "offline")]
    Offline,
    #[serde(rename = "needs_update")]
    NeedsUpdate,
    #[serde(rename = "refused")]
    Refused,
}

impl LinkStatus {
    pub const ALL: &'static [Self] = &[Self::Connecting, Self::Connected, Self::Offline, Self::NeedsUpdate, Self::Refused];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Offline => "offline",
            Self::NeedsUpdate => "needs_update",
            Self::Refused => "refused",
        }
    }
}
super::word!(LinkStatus);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkTicketPayload {
    pub path: String,
    pub session: AssertedSession,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Mark {
    #[default]
    #[serde(rename = "correct")]
    Correct,
    #[serde(rename = "partly")]
    Partly,
    #[serde(rename = "wrong")]
    Wrong,
    #[serde(rename = "unanswered")]
    Unanswered,
}

impl Mark {
    pub const ALL: &'static [Self] = &[Self::Correct, Self::Partly, Self::Wrong, Self::Unanswered];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Correct => "correct",
            Self::Partly => "partly",
            Self::Wrong => "wrong",
            Self::Unanswered => "unanswered",
        }
    }
}
super::word!(Mark);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct McpServer {
    pub id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub name: String,
    pub config: McpServerConfig,
    pub enabled: bool,
    pub auto_allow: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct McpServerConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<McpServerConfigType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum McpServerConfigType {
    #[default]
    #[serde(rename = "stdio")]
    Stdio,
    #[serde(rename = "http")]
    Http,
    #[serde(rename = "sse")]
    Sse,
}

impl McpServerConfigType {
    pub const ALL: &'static [Self] = &[Self::Stdio, Self::Http, Self::Sse];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
            Self::Sse => "sse",
        }
    }
}
super::word!(McpServerConfigType);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct McpServerInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_allow: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryCommit {
    pub sha: String,
    pub author: String,
    pub date: String,
    pub message: String,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryDiff {
    pub rev: String,
    pub diff: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryFileContent {
    pub path: String,
    pub content: String,
    #[serde(default)]
    pub rev: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryFileInfo {
    pub path: String,
    pub kind: MemoryFileKind,
    pub size: f64,
    #[serde(default)]
    pub chars: Option<f64>,
    #[serde(default)]
    pub modified: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MemoryFileKind {
    #[default]
    #[serde(rename = "user")]
    User,
    #[serde(rename = "memory")]
    Memory,
    #[serde(rename = "log")]
    Log,
    #[serde(rename = "other")]
    Other,
}

impl MemoryFileKind {
    pub const ALL: &'static [Self] = &[Self::User, Self::Memory, Self::Log, Self::Other];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Memory => "memory",
            Self::Log => "log",
            Self::Other => "other",
        }
    }
}
super::word!(MemoryFileKind);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryHistory {
    pub commits: Vec<MemoryCommit>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryOverview {
    pub task_id: String,
    pub dir: String,
    pub cap: f64,
    pub cap_bytes: f64,
    pub today: String,
    pub history: bool,
    pub files: Vec<MemoryFileInfo>,
    pub import_prompt: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryWrite {
    pub path: String,
    pub content: String,
    #[serde(default)]
    pub commit: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MergeWork {
    #[serde(default)]
    pub base: Option<String>,
    pub branch: MergeWorkBranch,
    pub worktree: MergeWorkBranch,
    #[serde(default)]
    pub commits: Option<i64>,
    #[serde(default)]
    pub uncommitted: Option<i64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MergeWorkBranch {
    #[default]
    #[serde(rename = "ok")]
    Ok,
    #[serde(rename = "none")]
    None,
    #[serde(rename = "gone")]
    Gone,
}

impl MergeWorkBranch {
    pub const ALL: &'static [Self] = &[Self::Ok, Self::None, Self::Gone];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::None => "none",
            Self::Gone => "gone",
        }
    }
}
super::word!(MergeWorkBranch);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MergedWorktreeResult {
    pub task_id: String,
    pub number: i64,
    pub title: String,
    pub removed: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelFallback {
    pub from: String,
    pub to: String,
    pub reason: ModelFallbackReason,
    pub at: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ModelFallbackReason {
    #[default]
    #[serde(rename = "refusal")]
    Refusal,
    #[serde(rename = "error")]
    Error,
}

impl ModelFallbackReason {
    pub const ALL: &'static [Self] = &[Self::Refusal, Self::Error];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Refusal => "refusal",
            Self::Error => "error",
        }
    }
}
super::word!(ModelFallbackReason);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewAgentConfig {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Agent>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub command: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub api_url: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub api_key: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub management_key: Option<Option<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewAutomation {
    pub name: String,
    pub trigger: TriggerInput,
    pub action: ActionInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_hours: Option<ActiveHoursInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precheck: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_usd: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewGithubProject {
    pub profile_id: String,
    pub repo_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub name: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub key: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub repo_name: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub owner: Option<Option<String>>,
    pub visibility: NewGithubProjectVisibility,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum NewGithubProjectVisibility {
    #[default]
    #[serde(rename = "public")]
    Public,
    #[serde(rename = "private")]
    Private,
}

impl NewGithubProjectVisibility {
    pub const ALL: &'static [Self] = &[Self::Public, Self::Private];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
        }
    }
}
super::word!(NewGithubProjectVisibility);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewGuideQuestion {
    pub page: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<GuideAnchor>,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewPen {
    pub profile_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub color: Option<Option<PenColor>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewProfile {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_config_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub default_model: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub default_output_style: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_access: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub github_account: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub clone_dir: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asana_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_wait: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_switch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub reviewers: Option<Option<Vec<Reviewer>>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub summarizers: Option<Option<Vec<Reviewer>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_approval: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub require_pr_approval: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub assistant_host: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub assistant_config_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub assistant_model: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub assistant_effort: Option<Option<Effort>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub threads_config_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub tint: Option<Option<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewProject {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub repo_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub key: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub base_branch: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub use_worktrees: Option<Option<bool>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewSignIn {
    pub profile_id: String,
    pub url: String,
    pub username: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub label: Option<Option<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewSpace {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub claude_config_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub codex_config_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewSubject {
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub project_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub guide: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub model: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub build_model: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub effort: Option<Option<Effort>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projects: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewTask {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub resolution: Option<Option<Resolution>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub use_worktree: Option<Option<bool>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub model: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub effort: Option<Option<Effort>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub output_style: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub claude_config_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depends_on: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub task_type: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<DocumentLabel>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_links: Option<Vec<ExternalLink>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub fanout_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub start_from: Option<Option<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub merges_into: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub pen: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub also_in: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewWorkflow {
    pub project_id: String,
    pub name: String,
    pub graph: WorkflowGraph,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NotFound {
    pub _tag: String,
    pub what: String,
    pub id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, Value>>,
    pub r#type: String,
    pub level: ItemLevel,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ObjectiveNeeds {
    pub answers: i64,
    pub other_than: Vec<QuestionKind>,
    pub applied: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OpenStream {
    pub id: String,
    pub path: String,
    pub session: AssertedSession,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Paired {
    pub token: String,
    pub device: Device,
    pub host_id: String,
    pub host_name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pairing {
    pub pin: String,
    pub expires_at: String,
    pub tries_left: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pen {
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub position: f64,
    pub active: bool,
    #[serde(default)]
    pub thread_id: Option<String>,
    pub color: PenColor,
    pub created_at: String,
    pub updated_at: String,
    pub task_count: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PenColor {
    #[default]
    #[serde(rename = "blue")]
    Blue,
    #[serde(rename = "orange")]
    Orange,
    #[serde(rename = "green")]
    Green,
    #[serde(rename = "pink")]
    Pink,
    #[serde(rename = "violet")]
    Violet,
    #[serde(rename = "teal")]
    Teal,
    #[serde(rename = "amber")]
    Amber,
    #[serde(rename = "red")]
    Red,
    #[serde(rename = "lime")]
    Lime,
    #[serde(rename = "indigo")]
    Indigo,
}

impl PenColor {
    pub const ALL: &'static [Self] =
        &[Self::Blue, Self::Orange, Self::Green, Self::Pink, Self::Violet, Self::Teal, Self::Amber, Self::Red, Self::Lime, Self::Indigo];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blue => "blue",
            Self::Orange => "orange",
            Self::Green => "green",
            Self::Pink => "pink",
            Self::Violet => "violet",
            Self::Teal => "teal",
            Self::Amber => "amber",
            Self::Red => "red",
            Self::Lime => "lime",
            Self::Indigo => "indigo",
        }
    }
}
super::word!(PenColor);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PenPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<PenColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PendingPermission {
    pub id: String,
    pub task_id: String,
    pub tool_name: String,
    pub input: Value,
    pub created_at: String,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub rule: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PensCreatePayload {
    pub pen: NewPen,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PensUpdatePayload {
    pub id: String,
    pub patch: PenPatch,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PermissionAnswer {
    pub decision: PermissionAnswerDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<Vec<Vec<String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PermissionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<serde_json::Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation: Option<PermissionAnswerAutomation>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PermissionAnswerAutomation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PermissionAnswerDecision {
    #[default]
    #[serde(rename = "allow")]
    Allow,
    #[serde(rename = "allow_always")]
    AllowAlways,
    #[serde(rename = "deny")]
    Deny,
}

impl PermissionAnswerDecision {
    pub const ALL: &'static [Self] = &[Self::Allow, Self::AllowAlways, Self::Deny];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::AllowAlways => "allow_always",
            Self::Deny => "deny",
        }
    }
}
super::word!(PermissionAnswerDecision);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PermissionAnswered {
    pub status: PermissionAnsweredStatus,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PermissionAnsweredStatus {
    #[default]
    #[serde(rename = "allowed")]
    Allowed,
    #[serde(rename = "denied")]
    Denied,
}

impl PermissionAnsweredStatus {
    pub const ALL: &'static [Self] = &[Self::Allowed, Self::Denied];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Denied => "denied",
        }
    }
}
super::word!(PermissionAnsweredStatus);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PermissionMode {
    #[default]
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

impl PermissionMode {
    pub const ALL: &'static [Self] = &[Self::Default, Self::AcceptEdits, Self::Auto, Self::Plan, Self::DontAsk, Self::BypassPermissions];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::AcceptEdits => "acceptEdits",
            Self::Auto => "auto",
            Self::Plan => "plan",
            Self::DontAsk => "dontAsk",
            Self::BypassPermissions => "bypassPermissions",
        }
    }
}
super::word!(PermissionMode);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<RequestResolution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, Value>>,
    pub r#type: String,
    pub name: String,
    pub kind: ToolKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    pub input: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PermissionsAnswerPayload {
    pub id: String,
    pub answer: PermissionAnswer,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PermissionsPendingPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PickFanout {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_branches: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_prs: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard_uncommitted: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PickOutcome {
    pub id: String,
    pub key: String,
    pub stopped: bool,
    pub completed: bool,
    pub worktree: PickOutcomeWorktree,
    pub branch: PickOutcomeBranch,
    pub pushed_branch: PickOutcomeBranch,
    pub pr: PickOutcomePr,
    pub notes: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PickOutcomeBranch {
    #[default]
    #[serde(rename = "deleted")]
    Deleted,
    #[serde(rename = "kept")]
    Kept,
    #[serde(rename = "none")]
    None,
}

impl PickOutcomeBranch {
    pub const ALL: &'static [Self] = &[Self::Deleted, Self::Kept, Self::None];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Deleted => "deleted",
            Self::Kept => "kept",
            Self::None => "none",
        }
    }
}
super::word!(PickOutcomeBranch);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PickOutcomePr {
    #[default]
    #[serde(rename = "closed")]
    Closed,
    #[serde(rename = "kept")]
    Kept,
    #[serde(rename = "none")]
    None,
}

impl PickOutcomePr {
    pub const ALL: &'static [Self] = &[Self::Closed, Self::Kept, Self::None];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Kept => "kept",
            Self::None => "none",
        }
    }
}
super::word!(PickOutcomePr);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PickOutcomeWorktree {
    #[default]
    #[serde(rename = "removed")]
    Removed,
    #[serde(rename = "kept")]
    Kept,
    #[serde(rename = "none")]
    None,
}

impl PickOutcomeWorktree {
    pub const ALL: &'static [Self] = &[Self::Removed, Self::Kept, Self::None];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Removed => "removed",
            Self::Kept => "kept",
            Self::None => "none",
        }
    }
}
super::word!(PickOutcomeWorktree);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginFailed {
    pub _tag: String,
    pub plugin: String,
    pub reason: PluginFailedReason,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PluginFailedReason {
    #[default]
    #[serde(rename = "not_found")]
    NotFound,
    #[serde(rename = "invalid")]
    Invalid,
    #[serde(rename = "conflict")]
    Conflict,
    #[serde(rename = "unavailable")]
    Unavailable,
    #[serde(rename = "forbidden")]
    Forbidden,
    #[serde(rename = "failed")]
    Failed,
}

impl PluginFailedReason {
    pub const ALL: &'static [Self] = &[Self::NotFound, Self::Invalid, Self::Conflict, Self::Unavailable, Self::Forbidden, Self::Failed];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::Invalid => "invalid",
            Self::Conflict => "conflict",
            Self::Unavailable => "unavailable",
            Self::Forbidden => "forbidden",
            Self::Failed => "failed",
        }
    }
}
super::word!(PluginFailedReason);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub nav: Option<PluginInfoNav>,
    #[serde(default)]
    pub settings: Option<PluginInfoNav>,
    pub task: bool,
    #[serde(default)]
    pub mcp: Option<PluginInfoMcp>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginInfoMcp {
    pub tools: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginInfoNav {
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum PluginPage {
    #[serde(rename = "html")]
    Html {
        #[serde(default)]
        title: Option<String>,
        html: String,
        empty: bool,
    },
    #[serde(rename = "redirect")]
    Redirect { path: String },
}

impl Default for PluginPage {
    fn default() -> Self {
        Self::Html { title: Default::default(), html: Default::default(), empty: Default::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginPageRequest {
    pub plugin: String,
    pub slot: PluginPageRequestSlot,
    pub path: String,
    pub query: BTreeMap<String, String>,
    #[serde(default)]
    pub task_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PluginPageRequestSlot {
    #[default]
    #[serde(rename = "page")]
    Page,
    #[serde(rename = "settings")]
    Settings,
    #[serde(rename = "task")]
    Task,
}

impl PluginPageRequestSlot {
    pub const ALL: &'static [Self] = &[Self::Page, Self::Settings, Self::Task];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Settings => "settings",
            Self::Task => "task",
        }
    }
}
super::word!(PluginPageRequestSlot);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginsCallPayload {
    pub plugin: String,
    pub method: String,
    pub payload: Value,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PortForward {
    pub address: String,
    pub port: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrChecks {
    pub url: String,
    pub head: String,
    pub outcome: PrChecksOutcome,
    pub failed: Vec<PrChecksFailedItem>,
    pub more_failed: i64,
    pub pending: i64,
    pub passed: i64,
    pub since: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PrChecksFailedItem {
    pub name: String,
    pub conclusion: String,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PrChecksOutcome {
    #[default]
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "passed")]
    Passed,
    #[serde(rename = "pending")]
    Pending,
    #[serde(rename = "none")]
    None,
}

impl PrChecksOutcome {
    pub const ALL: &'static [Self] = &[Self::Failed, Self::Passed, Self::Pending, Self::None];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Passed => "passed",
            Self::Pending => "pending",
            Self::None => "none",
        }
    }
}
super::word!(PrChecksOutcome);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Preview {
    pub item_id: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PreviewStatus {
    pub up: bool,
    #[serde(default)]
    pub status: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub claude_config_ids: Vec<String>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub default_output_style: Option<String>,
    pub agent_access: Vec<String>,
    #[serde(default)]
    pub github_account: Option<String>,
    #[serde(default)]
    pub clone_dir: Option<String>,
    #[serde(default)]
    pub asana_user: Option<String>,
    pub asana_enabled: bool,
    pub limit_wait: bool,
    pub limit_switch: bool,
    pub reviewers: Vec<Reviewer>,
    pub summarizers: Vec<Reviewer>,
    pub merge_approval: bool,
    pub require_pr_approval: bool,
    #[serde(default)]
    pub assistant_host: Option<String>,
    #[serde(default)]
    pub assistant_config_id: Option<String>,
    #[serde(default)]
    pub assistant_model: Option<String>,
    #[serde(default)]
    pub assistant_effort: Option<Effort>,
    #[serde(default)]
    pub threads_config_id: Option<String>,
    pub telemetry: bool,
    pub telemetry_titles: bool,
    #[serde(default)]
    pub tint: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfilePatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_config_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub default_model: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub default_output_style: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_access: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub github_account: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub clone_dir: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asana_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_wait: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_switch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub reviewers: Option<Option<Vec<Reviewer>>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub summarizers: Option<Option<Vec<Reviewer>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_approval: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub require_pr_approval: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub assistant_host: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub assistant_config_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub assistant_model: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub assistant_effort: Option<Option<Effort>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub threads_config_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub tint: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub asana_token: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry_titles: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfilesAsanaTasksPayload {
    pub profile_id: String,
    pub q: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfilesCreatePayload {
    pub profile: NewProfile,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfilesGithubReposPayload {
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub account: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub q: Option<Option<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfilesUpdatePayload {
    pub id: String,
    pub patch: ProfilePatch,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub key: String,
    pub former_keys: Vec<String>,
    pub repo_path: String,
    pub scratch_path: String,
    pub worktrees_root: String,
    #[serde(default)]
    pub base_branch: Option<String>,
    pub setup_script: String,
    pub teardown_script: String,
    pub copy_files: String,
    pub link_folders: String,
    pub status_script: String,
    pub status_scripts: StatusScripts,
    pub use_worktrees: bool,
    pub is_git: bool,
    pub has_commits: bool,
    #[serde(default)]
    pub setup_task_id: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub output_style: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlimited_agent_messages: Option<bool>,
    #[serde(default)]
    pub claude_config_ids: Option<Vec<String>>,
    pub auto_review: bool,
    pub done_when_merged: bool,
    pub use_workflows: bool,
    pub pull_requests: bool,
    pub review_rounds: i64,
    pub reviewers: Vec<Reviewer>,
    pub auto_summary: bool,
    pub summarizers: Vec<Reviewer>,
    #[serde(default)]
    pub merge_approval: Option<bool>,
    #[serde(default)]
    pub require_pr_approval: Option<bool>,
    #[serde(default)]
    pub start_prompt: Option<String>,
    #[serde(default)]
    pub review_prompt: Option<String>,
    #[serde(default)]
    pub merge_prompt: Option<String>,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub archived_at: Option<String>,
    #[serde(default)]
    pub github_account: Option<String>,
    pub watch_pull_requests: WatchPullRequests,
    #[serde(default)]
    pub pr_preview_url: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectAgentTools {
    pub skills: Vec<Skill>,
    pub mcp_servers: Vec<McpServer>,
    pub disabled_skills: Vec<String>,
    pub disabled_mcp_servers: Vec<String>,
    pub seen: BTreeMap<String, SeenTools>,
    pub global_skills: Vec<Skill>,
    pub global_mcp_servers: Vec<McpServer>,
    pub skill_sources: Vec<SkillSource>,
    pub profile_switches: BTreeMap<String, bool>,
    pub project_switches: BTreeMap<String, bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectAgentToolsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_skills: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_mcp_servers: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectChange {
    pub project: ProjectChangeProject,
    #[serde(default)]
    pub task: Option<ProjectChangeTask>,
    pub changes: Vec<ProjectChangeChange>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectChangeChange {
    pub field: String,
    pub from: Value,
    pub to: Value,
    pub needs_approval: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectChangeProject {
    pub id: String,
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub host: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectChangeTask {
    pub id: String,
    #[serde(default)]
    pub key: Option<String>,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectChanged {
    pub r#type: String,
    pub project: Project,
    pub seq: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectCreation {
    pub op: String,
    pub project: ProjectChangeProject,
    #[serde(default)]
    pub task: Option<ProjectChangeTask>,
    pub board: String,
    pub repo_path: String,
    pub exists: bool,
    pub git: bool,
    pub permission_mode: String,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectImage {
    pub id: String,
    pub project_id: String,
    #[serde(default)]
    pub task_id: Option<String>,
    pub attached: bool,
    pub title: String,
    pub prompt: String,
    #[serde(default)]
    pub aspect_ratio: Option<AspectRatio>,
    pub name: String,
    pub size: i64,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_repo: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub base_branch: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub setup_script: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub teardown_script: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub status_script: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub status_scripts: Option<Option<StatusScripts>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_worktrees: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub permission_mode: Option<Option<PermissionMode>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub model: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub output_style: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlimited_agent_messages: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktrees_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_review: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_rounds: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub reviewers: Option<Option<Vec<Reviewer>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_summary: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub summarizers: Option<Option<Vec<Reviewer>>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub claude_config_ids: Option<Option<Vec<String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub start_prompt: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub review_prompt: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub merge_prompt: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub group_name: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub merge_approval: Option<Option<bool>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub require_pr_approval: Option<Option<bool>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub github_account: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_when_merged: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_workflows: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_requests: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_pull_requests: Option<WatchPullRequests>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub pr_preview_url: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub copy_files: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub link_folders: Option<Option<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectsClonePayload {
    pub clone: CloneProject,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectsCreateOnGithubAnswer {
    pub project: Project,
    pub github: CreatedRepo,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectsCreateOnGithubPayload {
    pub project: NewGithubProject,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectsCreatePayload {
    pub project: NewProject,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectsListPayload {
    pub profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectsSetupThreadPayload {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectsSystemPromptPayload {
    pub id: String,
    pub options: SystemPromptOptions,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectsUpdatePayload {
    pub id: String,
    pub patch: ProjectPatch,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PublicOpenTokenAnswer {
    pub token: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PublicPairPayload {
    pub pin: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PushDevice {
    pub id: String,
    pub endpoint: String,
    pub kind: PushKind,
    #[serde(default)]
    pub device_id: Option<String>,
    pub name: String,
    pub events: PushEvents,
    pub created_at: String,
    #[serde(default)]
    pub last_sent_at: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PushEvents {
    pub attention: bool,
    pub review: bool,
    pub merge: bool,
    pub done: bool,
    pub prompts: PushPrompts,
    pub replies: bool,
    pub reports: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PushEventsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompts: Option<PushPrompts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replies: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reports: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PushInfo {
    pub public_key: String,
    pub subscriptions: Vec<PushDevice>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PushKeys {
    pub p256dh: String,
    pub auth: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PushKind {
    #[default]
    #[serde(rename = "web")]
    Web,
    #[serde(rename = "expo")]
    Expo,
}

impl PushKind {
    pub const ALL: &'static [Self] = &[Self::Web, Self::Expo];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Expo => "expo",
        }
    }
}
super::word!(PushKind);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PushPrompts {
    #[default]
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "assistant")]
    Assistant,
    #[serde(rename = "all")]
    All,
}

impl PushPrompts {
    pub const ALL: &'static [Self] = &[Self::Off, Self::Assistant, Self::All];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Assistant => "assistant",
            Self::All => "all",
        }
    }
}
super::word!(PushPrompts);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<QuestionOption>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi_select: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_other: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum QuestionKind {
    #[default]
    #[serde(rename = "pick")]
    Pick,
    #[serde(rename = "find")]
    Find,
    #[serde(rename = "read")]
    Read,
    #[serde(rename = "explain")]
    Explain,
    #[serde(rename = "predict")]
    Predict,
    #[serde(rename = "fix")]
    Fix,
    #[serde(rename = "write")]
    Write,
}

impl QuestionKind {
    pub const ALL: &'static [Self] = &[Self::Pick, Self::Find, Self::Read, Self::Explain, Self::Predict, Self::Fix, Self::Write];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pick => "pick",
            Self::Find => "find",
            Self::Read => "read",
            Self::Explain => "explain",
            Self::Predict => "predict",
            Self::Fix => "fix",
            Self::Write => "write",
        }
    }
}
super::word!(QuestionKind);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QuestionRequest {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<RequestResolution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, Value>>,
    pub r#type: String,
    pub questions: Vec<Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QuizCard {
    pub subject_id: String,
    pub question_id: String,
    pub number: i64,
    pub kind: QuestionKind,
    pub objectives: Vec<String>,
    pub r#final: bool,
    #[serde(default)]
    pub options: Option<Vec<String>>,
    #[serde(default)]
    pub starter: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QuizQuestion {
    pub id: String,
    pub subject_id: String,
    pub number: i64,
    pub objectives: Vec<String>,
    pub kind: QuestionKind,
    pub r#final: bool,
    pub prompt: String,
    #[serde(default)]
    pub options: Option<Vec<String>>,
    #[serde(default)]
    pub starter: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub expected: Option<String>,
    #[serde(default)]
    pub check: Option<String>,
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub request_id: Option<String>,
    pub asked_at: String,
    #[serde(default)]
    pub answer: Option<String>,
    #[serde(default)]
    pub answered_at: Option<String>,
    #[serde(default)]
    pub mark: Option<Mark>,
    pub hinted: bool,
    #[serde(default)]
    pub feedback: Option<String>,
    #[serde(default)]
    pub marked_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: f64,
    #[serde(default)]
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReleaseDownload {
    pub version: String,
    pub phase: ReleaseDownloadPhase,
    pub bytes: f64,
    #[serde(default)]
    pub total: Option<f64>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ReleaseDownloadPhase {
    #[default]
    #[serde(rename = "downloading")]
    Downloading,
    #[serde(rename = "verifying")]
    Verifying,
    #[serde(rename = "installing")]
    Installing,
    #[serde(rename = "failed")]
    Failed,
}

impl ReleaseDownloadPhase {
    pub const ALL: &'static [Self] = &[Self::Downloading, Self::Verifying, Self::Installing, Self::Failed];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Downloading => "downloading",
            Self::Verifying => "verifying",
            Self::Installing => "installing",
            Self::Failed => "failed",
        }
    }
}
super::word!(ReleaseDownloadPhase);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReleaseStatus {
    pub repo: String,
    pub running: String,
    #[serde(default)]
    pub exe: Option<String>,
    #[serde(default)]
    pub latest: Option<ReleaseStatusLatest>,
    pub prereleases: bool,
    #[serde(default)]
    pub checked_at: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub rate_limit_reset: Option<String>,
    #[serde(default)]
    pub shell: Option<DesktopShell>,
    #[serde(default)]
    pub bundled_server: Option<String>,
    #[serde(default)]
    pub staged: Option<String>,
    #[serde(default)]
    pub download: Option<ReleaseDownload>,
    #[serde(default)]
    pub previous: Option<String>,
    pub bad: Vec<String>,
    #[serde(default)]
    pub rollback_to: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReleaseStatusLatest {
    pub version: String,
    pub prerelease: bool,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    pub url: String,
    pub asset: ReleaseAsset,
    pub newer: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RemoteToolCall {
    pub profile: String,
    pub tool: String,
    pub args: Value,
    #[serde(default)]
    pub call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hops: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlimited_hops: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RepoState {
    #[default]
    #[serde(rename = "rebasing")]
    Rebasing,
    #[serde(rename = "merging")]
    Merging,
    #[serde(rename = "cherry-picking")]
    CherryPicking,
    #[serde(rename = "reverting")]
    Reverting,
}

impl RepoState {
    pub const ALL: &'static [Self] = &[Self::Rebasing, Self::Merging, Self::CherryPicking, Self::Reverting];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rebasing => "rebasing",
            Self::Merging => "merging",
            Self::CherryPicking => "cherry-picking",
            Self::Reverting => "reverting",
        }
    }
}
super::word!(RepoState);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RequestOpened {
    pub r#type: String,
    pub thread_id: String,
    pub seq: i64,
    pub request: ThreadRequest,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RequestResolution {
    pub outcome: RequestResolutionOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub always: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<ThreadPermissionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<BTreeMap<String, Vec<String>>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RequestResolutionOutcome {
    #[default]
    #[serde(rename = "allow")]
    Allow,
    #[serde(rename = "deny")]
    Deny,
    #[serde(rename = "answer")]
    Answer,
    #[serde(rename = "cancel")]
    Cancel,
}

impl RequestResolutionOutcome {
    pub const ALL: &'static [Self] = &[Self::Allow, Self::Deny, Self::Answer, Self::Cancel];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Answer => "answer",
            Self::Cancel => "cancel",
        }
    }
}
super::word!(RequestResolutionOutcome);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Resolution {
    #[default]
    #[serde(rename = "done")]
    Done,
    #[serde(rename = "not_done")]
    NotDone,
    #[serde(rename = "wont_fix")]
    WontFix,
}

impl Resolution {
    pub const ALL: &'static [Self] = &[Self::Done, Self::NotDone, Self::WontFix];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::NotDone => "not_done",
            Self::WontFix => "wont_fix",
        }
    }
}
super::word!(Resolution);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RestartJob {
    pub phase: RestartPhase,
    pub log: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RestartPhase {
    #[default]
    #[serde(rename = "starting")]
    Starting,
    #[serde(rename = "building_ui")]
    BuildingUi,
    #[serde(rename = "building_server")]
    BuildingServer,
    #[serde(rename = "downloading")]
    Downloading,
    #[serde(rename = "verifying")]
    Verifying,
    #[serde(rename = "installing")]
    Installing,
    #[serde(rename = "restarting")]
    Restarting,
    #[serde(rename = "failed")]
    Failed,
}

impl RestartPhase {
    pub const ALL: &'static [Self] =
        &[Self::Starting, Self::BuildingUi, Self::BuildingServer, Self::Downloading, Self::Verifying, Self::Installing, Self::Restarting, Self::Failed];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::BuildingUi => "building_ui",
            Self::BuildingServer => "building_server",
            Self::Downloading => "downloading",
            Self::Verifying => "verifying",
            Self::Installing => "installing",
            Self::Restarting => "restarting",
            Self::Failed => "failed",
        }
    }
}
super::word!(RestartPhase);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Review {
    pub thread_id: String,
    pub state: ReviewState,
    #[serde(default)]
    pub head: Option<String>,
    #[serde(default)]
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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReviewRow {
    pub task_id: String,
    pub thread_id: String,
    pub at: String,
    pub verdict: String,
    pub serious: i64,
    #[serde(default)]
    pub minor: Option<i64>,
    pub minor_noted: bool,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    pub round: i64,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub task_model: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ReviewState {
    #[default]
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "passed")]
    Passed,
    #[serde(rename = "issues")]
    Issues,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "stopped")]
    Stopped,
}

impl ReviewState {
    pub const ALL: &'static [Self] = &[Self::Running, Self::Passed, Self::Issues, Self::Failed, Self::Stopped];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Passed => "passed",
            Self::Issues => "issues",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}
super::word!(ReviewState);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reviewer {
    #[serde(default)]
    pub claude_config_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReviewerRun {
    pub thread_id: String,
    pub label: String,
    pub state: ReviewState,
    #[serde(default)]
    pub summary: Option<String>,
    pub issues: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_run: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rewind {
    pub turn: i64,
    pub message_id: i64,
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_turn: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RewindCommand {
    pub r#type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    pub item_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RewindResult {
    pub message: RewindResultMessage,
    #[serde(default)]
    pub task: Option<Task>,
    pub written: i64,
    pub removed: i64,
    pub skipped: Vec<String>,
    #[serde(default)]
    pub branch: Option<RewindResultBranch>,
    pub kept: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RewindResultBranch {
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RewindResultMessage {
    #[serde(default)]
    pub text: Option<String>,
    pub auto: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RoundRow {
    pub task_id: String,
    pub round: i64,
    pub at: String,
    pub verdict: String,
    pub serious: i64,
    pub reviewers: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RuleDecision {
    #[default]
    #[serde(rename = "allow")]
    Allow,
    #[serde(rename = "ask")]
    Ask,
    #[serde(rename = "never")]
    Never,
}

impl RuleDecision {
    pub const ALL: &'static [Self] = &[Self::Allow, Self::Ask, Self::Never];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Never => "never",
        }
    }
}
super::word!(RuleDecision);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RunOutcome {
    #[default]
    #[serde(rename = "quiet")]
    Quiet,
    #[serde(rename = "reported")]
    Reported,
    #[serde(rename = "asked")]
    Asked,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "stopped")]
    Stopped,
}

impl RunOutcome {
    pub const ALL: &'static [Self] = &[Self::Quiet, Self::Reported, Self::Asked, Self::Failed, Self::Stopped];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Quiet => "quiet",
            Self::Reported => "reported",
            Self::Asked => "asked",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}
super::word!(RunOutcome);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RunSource {
    #[default]
    #[serde(rename = "schedule")]
    Schedule,
    #[serde(rename = "webhook")]
    Webhook,
    #[serde(rename = "manual")]
    Manual,
}

impl RunSource {
    pub const ALL: &'static [Self] = &[Self::Schedule, Self::Webhook, Self::Manual];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Schedule => "schedule",
            Self::Webhook => "webhook",
            Self::Manual => "manual",
        }
    }
}
super::word!(RunSource);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum SavedEvent {
    #[serde(rename = "item.added")]
    ItemAdded { thread_id: String, seq: i64, item: Item },
    #[serde(rename = "item.updated")]
    ItemUpdated { thread_id: String, seq: i64, item_id: String, patch: serde_json::Map<String, Value> },
    #[serde(rename = "request.opened")]
    RequestOpened { thread_id: String, seq: i64, request: ThreadRequest },
    #[serde(rename = "request.resolved")]
    RequestResolved { thread_id: String, seq: i64, request_id: String, resolution: RequestResolution },
}

impl Default for SavedEvent {
    fn default() -> Self {
        Self::ItemAdded { thread_id: Default::default(), seq: Default::default(), item: Default::default() }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Scope {
    #[default]
    #[serde(rename = "read")]
    Read,
    #[serde(rename = "operate")]
    Operate,
    #[serde(rename = "git")]
    Git,
    #[serde(rename = "terminal")]
    Terminal,
    #[serde(rename = "settings")]
    Settings,
    #[serde(rename = "admin")]
    Admin,
    #[serde(rename = "link")]
    Link,
}

impl Scope {
    pub const ALL: &'static [Self] = &[Self::Read, Self::Operate, Self::Git, Self::Terminal, Self::Settings, Self::Admin, Self::Link];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Operate => "operate",
            Self::Git => "git",
            Self::Terminal => "terminal",
            Self::Settings => "settings",
            Self::Admin => "admin",
            Self::Link => "link",
        }
    }
}
super::word!(Scope);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SeenTools {
    pub skills: Vec<SeenToolsSkill>,
    pub mcp_servers: Vec<SeenToolsMcpServer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_skills: Option<Vec<String>>,
    pub at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SeenToolsMcpServer {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    pub at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SeenToolsSkill {
    pub name: String,
    pub at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ServerStatus {
    pub boot_id: String,
    pub started_at: String,
    pub version: String,
    #[serde(default)]
    pub updates_from: Option<UpdatesFrom>,
    #[serde(default)]
    pub source_dir: Option<String>,
    #[serde(default)]
    pub running_commit: Option<String>,
    pub running_agents: f64,
    #[serde(default)]
    pub restart: Option<RestartJob>,
    #[serde(default)]
    pub source_commit: Option<String>,
    #[serde(default)]
    pub source_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dirty: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_commits: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_from: Option<String>,
    #[serde(default)]
    pub deployed: Option<Deployed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployed_commits: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<ReleaseStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<ServiceStatus>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub unit: String,
    pub path: String,
    pub installed: bool,
    pub enabled: bool,
    pub running: bool,
    #[serde(default)]
    pub other: Option<String>,
    pub linger: bool,
    pub user: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SettingsSyncMergeAnswer {
    pub merged: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SettingsSyncMergePayload {
    pub entries: Vec<SyncEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SettingsSyncResolvePayload {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SettingsSyncStatus {
    pub enabled: bool,
    pub host_id: String,
    pub entries: Vec<SyncEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SignIn {
    pub id: String,
    pub profile_id: String,
    pub origin: String,
    pub login_url: String,
    pub username: String,
    #[serde(default)]
    pub label: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub last_used_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SignInChange {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub label: Option<Option<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SignInsListPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SignedIn {
    pub origin: String,
    pub username_hint: String,
    pub submitted: bool,
    pub page_url: String,
    pub password_in_address: bool,
    pub session: String,
    pub target_id: String,
    pub tab_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    pub id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub name: String,
    pub description: String,
    pub content: String,
    pub enabled: bool,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin: Option<bool>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SkillInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SkillSource {
    pub id: String,
    pub url: String,
    #[serde(default)]
    pub r#ref: Option<String>,
    #[serde(default)]
    pub subdir: Option<String>,
    pub name: String,
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub synced_at: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    pub notes: Vec<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SkillSourceSynced {
    pub source: SkillSource,
    pub skills: Vec<Skill>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub thread: Thread,
    pub items: Vec<Item>,
    pub requests: Vec<ThreadRequest>,
    pub seq: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Vec<i64>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Space {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: SpaceState,
    #[serde(default)]
    pub detail: Option<String>,
    pub direct: bool,
    #[serde(default)]
    pub claude_config_id: Option<String>,
    #[serde(default)]
    pub codex_config_id: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SpaceState {
    #[default]
    #[serde(rename = "preparing")]
    Preparing,
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "stopped")]
    Stopped,
    #[serde(rename = "failed")]
    Failed,
}

impl SpaceState {
    pub const ALL: &'static [Self] = &[Self::Preparing, Self::Running, Self::Stopped, Self::Failed];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }
}
super::word!(SpaceState);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpaceView {
    pub relay_path: String,
    #[serde(default)]
    pub direct_port: Option<i64>,
    pub fragment: String,
    pub expires_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpacesSignInPayload {
    pub id: String,
    pub sign_in_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpacesStatus {
    pub docker: SpacesStatusDocker,
    pub agent_tools: bool,
    pub base_image: String,
    pub spaces: Vec<Space>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpacesStatusDocker {
    pub available: bool,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpacesViewPayload {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interactive: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpeechDownload {
    pub model: String,
    pub phase: SpeechDownloadPhase,
    pub received: i64,
    pub total: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpeechDownloadPayload {
    pub model: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SpeechDownloadPhase {
    #[default]
    #[serde(rename = "downloading")]
    Downloading,
    #[serde(rename = "verifying")]
    Verifying,
}

impl SpeechDownloadPhase {
    pub const ALL: &'static [Self] = &[Self::Downloading, Self::Verifying];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Downloading => "downloading",
            Self::Verifying => "verifying",
        }
    }
}
super::word!(SpeechDownloadPhase);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpeechModel {
    pub id: String,
    pub name: String,
    pub description: String,
    pub size: i64,
    pub languages: Vec<String>,
    pub recommended: bool,
    pub installed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpeechStatus {
    #[serde(default)]
    pub unsupported: Option<String>,
    pub models: Vec<SpeechModel>,
    #[serde(default)]
    pub active: Option<String>,
    #[serde(default)]
    pub downloading: Option<SpeechDownload>,
    #[serde(default)]
    pub failed: Option<SpeechStatusFailed>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpeechStatusFailed {
    pub model: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpeechTranscribePayload {
    pub audio: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpeechTranscript {
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum StartFrom {
    #[serde(rename = "branch")]
    Branch { branch: String },
    #[serde(rename = "task")]
    Task { task_id: String },
    #[serde(rename = "pull_request")]
    PullRequest {
        number: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
    },
    #[serde(rename = "commit")]
    Commit { commit: String },
}

impl Default for StartFrom {
    fn default() -> Self {
        Self::Branch { branch: Default::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StartupStep {
    pub step: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Status {
    #[default]
    #[serde(rename = "backlog")]
    Backlog,
    #[serde(rename = "todo")]
    Todo,
    #[serde(rename = "in_progress")]
    InProgress,
    #[serde(rename = "needs_attention")]
    NeedsAttention,
    #[serde(rename = "in_review")]
    InReview,
    #[serde(rename = "ready_for_merge")]
    ReadyForMerge,
    #[serde(rename = "done")]
    Done,
}

impl Status {
    pub const ALL: &'static [Self] = &[Self::Backlog, Self::Todo, Self::InProgress, Self::NeedsAttention, Self::InReview, Self::ReadyForMerge, Self::Done];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::Todo => "todo",
            Self::InProgress => "in_progress",
            Self::NeedsAttention => "needs_attention",
            Self::InReview => "in_review",
            Self::ReadyForMerge => "ready_for_merge",
            Self::Done => "done",
        }
    }
}
super::word!(Status);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StatusScripts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backlog: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_progress: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_attention: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_review: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_for_merge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SubagentState {
    pub status: SubagentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_uses: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SubagentStatus {
    #[default]
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "completed")]
    Completed,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "stopped")]
    Stopped,
}

impl SubagentStatus {
    pub const ALL: &'static [Self] = &[Self::Running, Self::Completed, Self::Failed, Self::Stopped];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}
super::word!(SubagentStatus);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SubjectPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub guide: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<SubjectStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub commit: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub build_model: Option<Option<String>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SubjectStatus {
    #[default]
    #[serde(rename = "learning")]
    Learning,
    #[serde(rename = "paused")]
    Paused,
    #[serde(rename = "known")]
    Known,
}

impl SubjectStatus {
    pub const ALL: &'static [Self] = &[Self::Learning, Self::Paused, Self::Known];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Learning => "learning",
            Self::Paused => "paused",
            Self::Known => "known",
        }
    }
}
super::word!(SubjectStatus);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SuggestionAction {
    #[default]
    #[serde(rename = "done")]
    Done,
    #[serde(rename = "wont_fix")]
    WontFix,
    #[serde(rename = "merge")]
    Merge,
    #[serde(rename = "remind")]
    Remind,
    #[serde(rename = "backlog")]
    Backlog,
    #[serde(rename = "start")]
    Start,
    #[serde(rename = "message")]
    Message,
    #[serde(rename = "delete")]
    Delete,
}

impl SuggestionAction {
    pub const ALL: &'static [Self] = &[Self::Done, Self::WontFix, Self::Merge, Self::Remind, Self::Backlog, Self::Start, Self::Message, Self::Delete];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::WontFix => "wont_fix",
            Self::Merge => "merge",
            Self::Remind => "remind",
            Self::Backlog => "backlog",
            Self::Start => "start",
            Self::Message => "message",
            Self::Delete => "delete",
        }
    }
}
super::word!(SuggestionAction);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SuggestionChoice {
    #[default]
    #[serde(rename = "done")]
    Done,
    #[serde(rename = "wont_fix")]
    WontFix,
    #[serde(rename = "merge")]
    Merge,
    #[serde(rename = "remind")]
    Remind,
    #[serde(rename = "backlog")]
    Backlog,
    #[serde(rename = "start")]
    Start,
    #[serde(rename = "message")]
    Message,
    #[serde(rename = "delete")]
    Delete,
    #[serde(rename = "keep")]
    Keep,
}

impl SuggestionChoice {
    pub const ALL: &'static [Self] =
        &[Self::Done, Self::WontFix, Self::Merge, Self::Remind, Self::Backlog, Self::Start, Self::Message, Self::Delete, Self::Keep];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::WontFix => "wont_fix",
            Self::Merge => "merge",
            Self::Remind => "remind",
            Self::Backlog => "backlog",
            Self::Start => "start",
            Self::Message => "message",
            Self::Delete => "delete",
            Self::Keep => "keep",
        }
    }
}
super::word!(SuggestionChoice);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SuggestionOutcome {
    pub choice: SuggestionChoice,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remind_at: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SwitchScope {
    #[default]
    #[serde(rename = "profile")]
    Profile,
    #[serde(rename = "project")]
    Project,
}

impl SwitchScope {
    pub const ALL: &'static [Self] = &[Self::Profile, Self::Project];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Project => "project",
        }
    }
}
super::word!(SwitchScope);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncEntry {
    pub name: String,
    pub value: Value,
    pub vv: BTreeMap<String, i64>,
    pub changed_at: String,
    pub changed_by: String,
    pub since: String,
    pub lost: Vec<SyncLost>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncLost {
    pub value: Value,
    pub by: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SystemPromptOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<SystemPromptOptionsType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<DocumentLabel>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<Agent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SystemPromptOptionsType {
    #[default]
    #[serde(rename = "task")]
    Task,
    #[serde(rename = "scratch")]
    Scratch,
}

impl SystemPromptOptionsType {
    pub const ALL: &'static [Self] = &[Self::Task, Self::Scratch];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Scratch => "scratch",
        }
    }
}
super::word!(SystemPromptOptionsType);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SystemPromptPreview {
    pub text: String,
    pub runtime: Agent,
    pub permission_mode: PermissionMode,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub profile_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub kind: TaskKind,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub task_type: Option<TaskType>,
    pub labels: Vec<DocumentLabel>,
    #[serde(default)]
    pub group_name: Option<String>,
    pub number: i64,
    pub key: String,
    #[serde(default)]
    pub pen_id: Option<String>,
    #[serde(default)]
    pub fanout_id: Option<String>,
    #[serde(default)]
    pub created_by: Option<String>,
    #[serde(default)]
    pub lead_id: Option<String>,
    #[serde(default)]
    pub learning_subject_id: Option<String>,
    #[serde(default)]
    pub assistant_project_id: Option<String>,
    pub position: f64,
    #[serde(default)]
    pub work_dir: Option<String>,
    pub title: String,
    pub title_pinned: bool,
    pub description: String,
    pub status: Status,
    #[serde(default)]
    pub resolution: Option<Resolution>,
    #[serde(default)]
    pub done_at: Option<String>,
    #[serde(default)]
    pub attention_reason: Option<String>,
    pub starred: bool,
    #[serde(default)]
    pub remind_at: Option<String>,
    #[serde(default)]
    pub reminder: Option<String>,
    #[serde(default)]
    pub preview_url: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub pr_checks: Option<PrChecks>,
    pub external_links: Vec<ExternalLink>,
    pub todos: Vec<Todo>,
    pub tracked: Vec<TrackedItem>,
    #[serde(default)]
    pub context: Option<Context>,
    #[serde(default)]
    pub document_at: Option<String>,
    pub cost_usd: f64,
    pub last_activity_at: String,
    pub created_at: String,
    pub updated_at: String,
    pub use_worktree: bool,
    #[serde(default)]
    pub worktree_path: Option<String>,
    pub worktree_state: WorktreeState,
    #[serde(default)]
    pub worktree_error: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub set_branch: Option<String>,
    #[serde(default)]
    pub start_from: Option<StartFrom>,
    #[serde(default)]
    pub merges_into: Option<String>,
    #[serde(default)]
    pub carries: Option<Carries>,
    #[serde(default)]
    pub restack: Option<AssistantTaskRestack>,
    #[serde(default)]
    pub github_stack: Option<i64>,
    #[serde(default)]
    pub stack_title: Option<String>,
    #[serde(default)]
    pub stack_description: Option<String>,
    pub stack_pinned: bool,
    #[serde(default)]
    pub stack_run: Option<String>,
    pub merging: bool,
    pub remerge: bool,
    #[serde(default)]
    pub merge_approval: Option<AssistantTaskMergeApproval>,
    pub depends_on: Vec<String>,
    pub waiting: bool,
    #[serde(default)]
    pub session_id: Option<String>,
    pub running: bool,
    #[serde(default)]
    pub run_started_at: Option<String>,
    pub steerable: bool,
    #[serde(default)]
    pub limit_reset_at: Option<String>,
    #[serde(default)]
    pub model_fallback: Option<ModelFallback>,
    #[serde(default)]
    pub agent_wait: Option<AgentWait>,
    #[serde(default)]
    pub background_work: Option<BackgroundWork>,
    pub servers: Vec<TaskServer>,
    #[serde(default)]
    pub queued_message: Option<String>,
    pub steering: Vec<Steer>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<Effort>,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default)]
    pub output_style: Option<String>,
    #[serde(default)]
    pub claude_config_id: Option<String>,
    pub auto_allow: Vec<String>,
    #[serde(default)]
    pub review: Option<Review>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_unread: Option<bool>,
    #[serde(default)]
    pub settled_at: Option<String>,
    pub summaries: Vec<ChangeSummary>,
    #[serde(default)]
    pub rewind: Option<Rewind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_omitted: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskChanged {
    pub r#type: String,
    pub task: Task,
    pub seq: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskDeletion {
    #[serde(default)]
    pub project: Option<ProjectChangeProject>,
    #[serde(default)]
    pub task: Option<ProjectChangeTask>,
    pub delete: TaskDeletionDelete,
    pub delete_branch: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskDeletionDelete {
    pub id: String,
    pub key: String,
    pub title: String,
    pub status: Status,
    #[serde(default)]
    pub branch: Option<String>,
    pub running: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskDelta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<TaskKind>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub task_type: Option<TaskType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<DocumentLabel>>,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default)]
    pub pen_id: Option<String>,
    #[serde(default)]
    pub fanout_id: Option<String>,
    #[serde(default)]
    pub created_by: Option<String>,
    #[serde(default)]
    pub lead_id: Option<String>,
    #[serde(default)]
    pub learning_subject_id: Option<String>,
    #[serde(default)]
    pub assistant_project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<f64>,
    #[serde(default)]
    pub work_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(default)]
    pub resolution: Option<Resolution>,
    #[serde(default)]
    pub done_at: Option<String>,
    #[serde(default)]
    pub attention_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starred: Option<bool>,
    #[serde(default)]
    pub remind_at: Option<String>,
    #[serde(default)]
    pub reminder: Option<String>,
    #[serde(default)]
    pub preview_url: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub pr_checks: Option<PrChecks>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_links: Option<Vec<ExternalLink>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todos: Option<Vec<Todo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracked: Option<Vec<TrackedItem>>,
    #[serde(default)]
    pub context: Option<Context>,
    #[serde(default)]
    pub document_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_worktree: Option<bool>,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_state: Option<WorktreeState>,
    #[serde(default)]
    pub worktree_error: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub set_branch: Option<String>,
    #[serde(default)]
    pub start_from: Option<StartFrom>,
    #[serde(default)]
    pub merges_into: Option<String>,
    #[serde(default)]
    pub carries: Option<Carries>,
    #[serde(default)]
    pub restack: Option<AssistantTaskRestack>,
    #[serde(default)]
    pub github_stack: Option<i64>,
    #[serde(default)]
    pub stack_title: Option<String>,
    #[serde(default)]
    pub stack_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack_pinned: Option<bool>,
    #[serde(default)]
    pub stack_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merging: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remerge: Option<bool>,
    #[serde(default)]
    pub merge_approval: Option<AssistantTaskMergeApproval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depends_on: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<bool>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<bool>,
    #[serde(default)]
    pub run_started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steerable: Option<bool>,
    #[serde(default)]
    pub limit_reset_at: Option<String>,
    #[serde(default)]
    pub model_fallback: Option<ModelFallback>,
    #[serde(default)]
    pub agent_wait: Option<AgentWait>,
    #[serde(default)]
    pub background_work: Option<BackgroundWork>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub servers: Option<Vec<TaskServer>>,
    #[serde(default)]
    pub queued_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steering: Option<Vec<Steer>>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<Effort>,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default)]
    pub output_style: Option<String>,
    #[serde(default)]
    pub claude_config_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_allow: Option<Vec<String>>,
    #[serde(default)]
    pub review: Option<Review>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_unread: Option<bool>,
    #[serde(default)]
    pub settled_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summaries: Option<Vec<ChangeSummary>>,
    #[serde(default)]
    pub rewind: Option<Rewind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_omitted: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskDesktop {
    pub ops: Vec<DesktopOp>,
    #[serde(default)]
    pub target: Option<DesktopTarget>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskDocument {
    pub label: TasksDocumentPayloadLabel,
    #[serde(default)]
    pub file: Option<String>,
    pub versions: Vec<DocumentVersion>,
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<BriefItem>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum TaskFilter {
    #[serde(rename = "ByProject")]
    ByProject {
        project_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<TaskKind>,
    },
    #[serde(rename = "ByProfile")]
    ByProfile {
        profile_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_assistant: Option<bool>,
    },
    #[serde(rename = "Projectless")]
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

impl Default for TaskFilter {
    fn default() -> Self {
        Self::ByProject { project_id: Default::default(), kind: Default::default() }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TaskKind {
    #[default]
    #[serde(rename = "task")]
    Task,
    #[serde(rename = "review")]
    Review,
}

impl TaskKind {
    pub const ALL: &'static [Self] = &[Self::Task, Self::Review];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Review => "review",
        }
    }
}
super::word!(TaskKind);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub description: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub resolution: Option<Option<Resolution>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_worktree: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub model: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub effort: Option<Option<Effort>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub base_branch: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub start_from: Option<Option<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub permission_mode: Option<Option<PermissionMode>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub preview_url: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub pr_url: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub external_links: Option<Option<Vec<ExternalLink>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_config_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depends_on: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starred: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub remind_at: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub reminder: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<DocumentLabel>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub merges_into: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub pen: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub pen_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todos_override: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remerge: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_unread: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskPatched {
    pub r#type: String,
    pub id: String,
    pub patch: TaskDelta,
    pub seq: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskSkill {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskSkills {
    pub agent: Agent,
    pub skills: Vec<TaskSkill>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_styles: Option<Vec<TaskSkill>>,
    #[serde(default)]
    pub output_style: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskSuggestion {
    pub task_id: String,
    pub key: String,
    pub title: String,
    pub reason: String,
    pub actions: Vec<SuggestionAction>,
    #[serde(default)]
    pub remind_at: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub outcome: Option<SuggestionOutcome>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskSuggestions {
    pub title: String,
    pub suggestions: Vec<TaskSuggestion>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TaskType {
    #[default]
    #[serde(rename = "scratch")]
    Scratch,
    #[serde(rename = "assistant")]
    Assistant,
    #[serde(rename = "routine")]
    Routine,
    #[serde(rename = "pens")]
    Pens,
    #[serde(rename = "pen")]
    Pen,
    #[serde(rename = "stack")]
    Stack,
    #[serde(rename = "learning")]
    Learning,
    #[serde(rename = "summary")]
    Summary,
    #[serde(rename = "workflow")]
    Workflow,
}

impl TaskType {
    pub const ALL: &'static [Self] =
        &[Self::Scratch, Self::Assistant, Self::Routine, Self::Pens, Self::Pen, Self::Stack, Self::Learning, Self::Summary, Self::Workflow];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scratch => "scratch",
            Self::Assistant => "assistant",
            Self::Routine => "routine",
            Self::Pens => "pens",
            Self::Pen => "pen",
            Self::Stack => "stack",
            Self::Learning => "learning",
            Self::Summary => "summary",
            Self::Workflow => "workflow",
        }
    }
}
super::word!(TaskType);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskWorkflowRuns {
    pub runs: Vec<WorkflowRun>,
    pub workflows: Vec<TaskWorkflowRunsWorkflow>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskWorkflowRunsWorkflow {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksContextAnswer {
    #[serde(default)]
    pub context: Option<Context>,
    pub detail: Value,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksCreatePayload {
    pub task: NewTask,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksDeletePayload {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_branch: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksDocumentPayload {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<TasksDocumentPayloadLabel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TasksDocumentPayloadLabel {
    #[default]
    #[serde(rename = "plan")]
    Plan,
    #[serde(rename = "artifact")]
    Artifact,
    #[serde(rename = "diagram")]
    Diagram,
    #[serde(rename = "brief")]
    Brief,
}

impl TasksDocumentPayloadLabel {
    pub const ALL: &'static [Self] = &[Self::Plan, Self::Artifact, Self::Diagram, Self::Brief];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Artifact => "artifact",
            Self::Diagram => "diagram",
            Self::Brief => "brief",
        }
    }
}
super::word!(TasksDocumentPayloadLabel);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksForwardServerPayload {
    pub id: String,
    pub port: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksListPayload {
    pub filter: TaskFilter,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksMergeTargetPayload {
    pub id: String,
    pub to: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksPickFanoutAnswer {
    pub task: Task,
    pub results: Vec<PickOutcome>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksPickFanoutPayload {
    pub id: String,
    pub pick: PickFanout,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksRemoveTrackedPayload {
    pub id: String,
    pub ids: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksSendPayload {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksStopAnswer {
    pub stopped: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksStopBackgroundAnswer {
    pub stopping: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksStopBackgroundPayload {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksUnmergedAnswer {
    pub unmerged: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksUpdatePayload {
    pub id: String,
    pub patch: TaskPatch,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TasksUpdateStackPayload {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regenerate: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TelemetryLogs {
    #[default]
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "warn")]
    Warn,
    #[serde(rename = "info")]
    Info,
}

impl TelemetryLogs {
    pub const ALL: &'static [Self] = &[Self::Off, Self::Warn, Self::Info];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Warn => "warn",
            Self::Info => "info",
        }
    }
}
super::word!(TelemetryLogs);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TelemetryPatch {
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub url: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub database: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub user: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub password: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logs: Option<TelemetryLogs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TelemetryState {
    #[default]
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "ok")]
    Ok,
    #[serde(rename = "retrying")]
    Retrying,
    #[serde(rename = "error")]
    Error,
}

impl TelemetryState {
    pub const ALL: &'static [Self] = &[Self::Off, Self::Ok, Self::Retrying, Self::Error];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Ok => "ok",
            Self::Retrying => "retrying",
            Self::Error => "error",
        }
    }
}
super::word!(TelemetryState);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TelemetryStatus {
    #[serde(default)]
    pub url: Option<String>,
    pub database: String,
    #[serde(default)]
    pub user: Option<String>,
    pub has_password: bool,
    pub logs: TelemetryLogs,
    pub agents: bool,
    #[serde(default)]
    pub flag_url: Option<String>,
    #[serde(default)]
    pub from: Option<TelemetryStatusFrom>,
    pub state: TelemetryState,
    pub queued: BTreeMap<String, i64>,
    pub sent: i64,
    pub dropped: i64,
    #[serde(default)]
    pub last_ok_at: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_error_at: Option<String>,
    #[serde(default)]
    pub next_attempt_at: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TelemetryStatusFrom {
    #[default]
    #[serde(rename = "settings")]
    Settings,
    #[serde(rename = "flag")]
    Flag,
}

impl TelemetryStatusFrom {
    pub const ALL: &'static [Self] = &[Self::Settings, Self::Flag];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Flag => "flag",
        }
    }
}
super::word!(TelemetryStatusFrom);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TelemetryTestResult {
    pub ok: bool,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TeleportImport {
    pub import_id: String,
    pub space_id: String,
    pub app: String,
    pub label: String,
    pub site_count: i64,
    #[serde(default)]
    pub expires_at: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TeleportRemovePayload {
    pub import_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TeleportSite {
    pub site: String,
    pub cookie_count: i64,
    pub storage_count: i64,
    pub signed_in: bool,
    pub identity_provider: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TeleportSites {
    pub browser: String,
    pub kind: BrowserKind,
    pub profile: String,
    pub sites: Vec<TeleportSite>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TeleportSitesPayload {
    pub browser: String,
    pub profile: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum TerminalClientFrame {
    #[serde(rename = "resize")]
    Resize { cols: i64, rows: i64 },
    #[serde(rename = "ack")]
    Ack { bytes: i64 },
    #[serde(rename = "pong")]
    Pong,
}

impl Default for TerminalClientFrame {
    fn default() -> Self {
        Self::Resize { cols: Default::default(), rows: Default::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TerminalKeepalivePayload {
    pub task_id: String,
    pub tool: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TerminalKillPayload {
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub tool: Option<Option<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TerminalStatus {
    pub available: bool,
    pub running: bool,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub tool: Option<TerminalTool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TerminalTool {
    pub id: String,
    pub name: String,
    pub command: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub harness: Agent,
    pub status: ThreadStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<ThreadPermissionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ThreadEvent {
    #[serde(rename = "item.added")]
    ItemAdded { thread_id: String, seq: i64, item: Item },
    #[serde(rename = "item.updated")]
    ItemUpdated { thread_id: String, seq: i64, item_id: String, patch: serde_json::Map<String, Value> },
    #[serde(rename = "request.opened")]
    RequestOpened { thread_id: String, seq: i64, request: ThreadRequest },
    #[serde(rename = "request.resolved")]
    RequestResolved { thread_id: String, seq: i64, request_id: String, resolution: RequestResolution },
    #[serde(rename = "delta")]
    Delta { thread_id: String, seq: i64, item_id: String, kind: ThreadsWatchAnswerKind, offset: i64, text: String },
}

impl Default for ThreadEvent {
    fn default() -> Self {
        Self::ItemAdded { thread_id: Default::default(), seq: Default::default(), item: Default::default() }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ThreadPermissionMode {
    #[default]
    #[serde(rename = "default")]
    Default,
    #[serde(rename = "accept_edits")]
    AcceptEdits,
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "plan")]
    Plan,
    #[serde(rename = "bypass")]
    Bypass,
    #[serde(rename = "dont_ask")]
    DontAsk,
}

impl ThreadPermissionMode {
    pub const ALL: &'static [Self] = &[Self::Default, Self::AcceptEdits, Self::Auto, Self::Plan, Self::Bypass, Self::DontAsk];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::AcceptEdits => "accept_edits",
            Self::Auto => "auto",
            Self::Plan => "plan",
            Self::Bypass => "bypass",
            Self::DontAsk => "dont_ask",
        }
    }
}
super::word!(ThreadPermissionMode);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadPreview {
    pub r#type: String,
    pub thread_id: String,
    pub seq: i64,
    pub item_id: String,
    pub offset: i64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ThreadRequest {
    #[serde(rename = "permission")]
    Permission {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_call_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolution: Option<RequestResolution>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Map<String, Value>>,
        name: String,
        kind: ToolKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server: Option<String>,
        input: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    #[serde(rename = "question")]
    Question {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_call_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolution: Option<RequestResolution>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Map<String, Value>>,
        questions: Vec<Value>,
    },
    #[serde(rename = "plan")]
    Plan {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_call_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolution: Option<RequestResolution>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Map<String, Value>>,
        plan: String,
    },
}

impl Default for ThreadRequest {
    fn default() -> Self {
        Self::Permission {
            id: Default::default(),
            tool_call_id: Default::default(),
            parent_id: Default::default(),
            resolution: Default::default(),
            created_at: Default::default(),
            metadata: Default::default(),
            name: Default::default(),
            kind: Default::default(),
            server: Default::default(),
            input: Default::default(),
            title: Default::default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadSnapshot {
    pub r#type: String,
    pub thread: Thread,
    pub items: Vec<Item>,
    pub requests: Vec<ThreadRequest>,
    pub seq: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Vec<i64>>,
    #[serde(default)]
    pub preview: Option<Preview>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ThreadStatus {
    #[default]
    #[serde(rename = "idle")]
    Idle,
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "waiting")]
    Waiting,
}

impl ThreadStatus {
    pub const ALL: &'static [Self] = &[Self::Idle, Self::Running, Self::Waiting];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Waiting => "waiting",
        }
    }
}
super::word!(ThreadStatus);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadsActOnSuggestionPayload {
    pub task_id: String,
    pub item_id: String,
    pub index: i64,
    pub choice: SuggestionChoice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todos_override: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadsAnswerQuestionPayload {
    pub task_id: String,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "super::given")]
    pub text: Option<Option<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadsCheckConnectionPayload {
    pub task_id: String,
    pub request_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadsPagePayload {
    pub task_id: String,
    pub before: i64,
    pub limit: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ThreadsWatchAnswerKind {
    #[default]
    #[serde(rename = "text")]
    Text,
    #[serde(rename = "reasoning")]
    Reasoning,
}

impl ThreadsWatchAnswerKind {
    pub const ALL: &'static [Self] = &[Self::Text, Self::Reasoning];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Reasoning => "reasoning",
        }
    }
}
super::word!(ThreadsWatchAnswerKind);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadsWatchPayload {
    pub task_id: String,
    pub limit: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Todo {
    pub text: String,
    pub status: TodoStatus,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TodoStatus {
    #[default]
    #[serde(rename = "pending")]
    Pending,
    #[serde(rename = "in_progress")]
    InProgress,
    #[serde(rename = "completed")]
    Completed,
}

impl TodoStatus {
    pub const ALL: &'static [Self] = &[Self::Pending, Self::InProgress, Self::Completed];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
        }
    }
}
super::word!(TodoStatus);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenReport {
    pub usage: Vec<UsageRow>,
    pub reviews: Vec<ReviewRow>,
    pub rounds: Vec<RoundRow>,
    pub follow_ups: Vec<TokenReportFollowUp>,
    pub tasks: Vec<UsageTask>,
    pub projects: Vec<AnalyticsProject>,
    pub pending: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenReportFollowUp {
    pub task_id: String,
    pub created_by: String,
    pub at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, Value>>,
    pub r#type: String,
    pub name: String,
    pub kind: ToolKind,
    pub input: Value,
    pub status: ToolStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ToolResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<FileChange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todos: Option<Vec<Todo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<SubagentState>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ToolKind {
    #[default]
    #[serde(rename = "shell")]
    Shell,
    #[serde(rename = "read")]
    Read,
    #[serde(rename = "edit")]
    Edit,
    #[serde(rename = "search")]
    Search,
    #[serde(rename = "web")]
    Web,
    #[serde(rename = "mcp")]
    Mcp,
    #[serde(rename = "app")]
    App,
    #[serde(rename = "subagent")]
    Subagent,
    #[serde(rename = "todo")]
    Todo,
    #[serde(rename = "other")]
    Other,
}

impl ToolKind {
    pub const ALL: &'static [Self] =
        &[Self::Shell, Self::Read, Self::Edit, Self::Search, Self::Web, Self::Mcp, Self::App, Self::Subagent, Self::Todo, Self::Other];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::Read => "read",
            Self::Edit => "edit",
            Self::Search => "search",
            Self::Web => "web",
            Self::Mcp => "mcp",
            Self::App => "app",
            Self::Subagent => "subagent",
            Self::Todo => "todo",
            Self::Other => "other",
        }
    }
}
super::word!(ToolKind);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum ToolOutcome {
    #[serde(rename = "Ok")]
    Ok { value: Value },
    #[serde(rename = "Err")]
    Err { message: String, not_found: bool },
    #[serde(rename = "Off")]
    Off {
        #[serde(default)]
        why: Option<String>,
    },
}

impl Default for ToolOutcome {
    fn default() -> Self {
        Self::Ok { value: Default::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ToolStatus {
    #[default]
    #[serde(rename = "pending")]
    Pending,
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "completed")]
    Completed,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "denied")]
    Denied,
    #[serde(rename = "cancelled")]
    Cancelled,
}

impl ToolStatus {
    pub const ALL: &'static [Self] = &[Self::Pending, Self::Running, Self::Completed, Self::Failed, Self::Denied, Self::Cancelled];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Denied => "denied",
            Self::Cancelled => "cancelled",
        }
    }
}
super::word!(ToolStatus);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolsCallPayload {
    pub profile: String,
    pub tool: String,
    pub args: Value,
    #[serde(default)]
    pub call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hops: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlimited_hops: Option<bool>,
    pub up: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TrackedItem {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub note: Option<String>,
    pub status: TrackedItemStatus,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub task_key: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TrackedItemStatus {
    #[default]
    #[serde(rename = "working")]
    Working,
    #[serde(rename = "waiting_user")]
    WaitingUser,
    #[serde(rename = "waiting_task")]
    WaitingTask,
    #[serde(rename = "done")]
    Done,
    #[serde(rename = "failed")]
    Failed,
}

impl TrackedItemStatus {
    pub const ALL: &'static [Self] = &[Self::Working, Self::WaitingUser, Self::WaitingTask, Self::Done, Self::Failed];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::WaitingUser => "waiting_user",
            Self::WaitingTask => "waiting_task",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}
super::word!(TrackedItemStatus);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum Trigger {
    #[serde(rename = "interval")]
    Interval { every_minutes: i64 },
    #[serde(rename = "daily")]
    Daily { time: String, weekdays: Vec<Weekday> },
    #[serde(rename = "cron")]
    Cron { expr: String },
    #[serde(rename = "at")]
    At { at: String },
    #[serde(rename = "webhook")]
    Webhook { filters: Vec<Filter>, coalesce_seconds: i64, coalesce_key: String },
}

impl Default for Trigger {
    fn default() -> Self {
        Self::Interval { every_minutes: Default::default() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum TriggerInput {
    #[serde(rename = "interval")]
    Interval { every_minutes: i64 },
    #[serde(rename = "daily")]
    Daily {
        time: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weekdays: Option<Vec<String>>,
    },
    #[serde(rename = "cron")]
    Cron { expr: String },
    #[serde(rename = "at")]
    At { at: String },
    #[serde(rename = "webhook")]
    Webhook {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filters: Option<Vec<TriggerInputFilter>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        coalesce_seconds: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        coalesce_key: Option<String>,
    },
}

impl Default for TriggerInput {
    fn default() -> Self {
        Self::Interval { every_minutes: Default::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TriggerInputFilter {
    pub path: String,
    pub op: FilterOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Turn {
    pub turn: i64,
    pub n: i64,
    #[serde(default)]
    pub before_n: Option<i64>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub message_id: Option<i64>,
    pub text: String,
    pub auto: bool,
    #[serde(default)]
    pub review_round: Option<i64>,
    #[serde(default)]
    pub status: Option<TurnStatus>,
    pub stale: bool,
    pub at: String,
    #[serde(default)]
    pub head: Option<String>,
    #[serde(default)]
    pub before_head: Option<String>,
    #[serde(default)]
    pub stats: Option<TurnStats>,
    pub diff: bool,
    pub rewind: Value,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnDiff {
    pub patch: String,
    pub too_large: bool,
    pub stats: TurnStats,
    pub excluded: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnResult {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, Value>>,
    pub r#type: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnRewind1 {
    pub ok: bool,
    pub conversation: Value,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnRewind1Conversation1 {
    pub ok: bool,
    pub fresh: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnRewind1Conversation2 {
    pub ok: bool,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnStats {
    pub files: i64,
    pub additions: i64,
    pub deletions: i64,
    pub excluded: Vec<String>,
    pub excluded_count: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TurnStatus {
    #[default]
    #[serde(rename = "done")]
    Done,
    #[serde(rename = "stopped")]
    Stopped,
    #[serde(rename = "failed")]
    Failed,
}

impl TurnStatus {
    pub const ALL: &'static [Self] = &[Self::Done, Self::Stopped, Self::Failed];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }
}
super::word!(TurnStatus);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Unauthorized {
    pub _tag: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Unavailable {
    pub _tag: String,
    pub what: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UnknownEvent {
    pub r#type: String,
    pub thread_id: String,
    pub seq: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpCall {
    pub id: i64,
    pub profile: String,
    pub tool: String,
    pub args: Value,
    pub call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hops: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlimited_hops: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpCallResult {
    pub id: i64,
    pub outcome: ToolOutcome,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up_to_date: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum UpdatesFrom {
    #[default]
    #[serde(rename = "checkout")]
    Checkout,
    #[serde(rename = "releases")]
    Releases,
}

impl UpdatesFrom {
    pub const ALL: &'static [Self] = &[Self::Checkout, Self::Releases];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Checkout => "checkout",
            Self::Releases => "releases",
        }
    }
}
super::word!(UpdatesFrom);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub config_id: String,
    pub limits: Vec<UsageLimit>,
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub out_until: Option<String>,
    #[serde(default)]
    pub accounts: Option<Vec<UsageAccount>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageAccount {
    pub name: String,
    pub limits: Vec<UsageLimit>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageLimit {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub percent: f64,
    #[serde(default)]
    pub resets_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageRow {
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub call_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    pub kind: String,
    pub at: String,
    pub model: String,
    pub runtime: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    #[serde(default)]
    pub cache_write_1h_tokens: Option<i64>,
    #[serde(default)]
    pub cache_write_5m_tokens: Option<i64>,
    pub reasoning_tokens: i64,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    pub estimated: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageTask {
    pub id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub kind: String,
    pub number: i64,
    pub title: String,
    pub status: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub task_type: Option<String>,
    pub subproject: bool,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserMessage {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, Value>>,
    pub r#type: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steered: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WaitPr {
    pub url: String,
    pub repo: String,
    pub number: i64,
    pub events: Vec<WaitPrEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub news: Option<Value>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WaitPrEvent {
    #[default]
    #[serde(rename = "checks_failed")]
    ChecksFailed,
    #[serde(rename = "checks_passed")]
    ChecksPassed,
    #[serde(rename = "comments")]
    Comments,
    #[serde(rename = "conflicts")]
    Conflicts,
}

impl WaitPrEvent {
    pub const ALL: &'static [Self] = &[Self::ChecksFailed, Self::ChecksPassed, Self::Comments, Self::Conflicts];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ChecksFailed => "checks_failed",
            Self::ChecksPassed => "checks_passed",
            Self::Comments => "comments",
            Self::Conflicts => "conflicts",
        }
    }
}
super::word!(WaitPrEvent);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WaitTask {
    pub id: String,
    pub key: String,
    pub status: Status,
    #[serde(default)]
    pub review_at: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WatchPullRequests {
    #[default]
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "failures")]
    Failures,
    #[serde(rename = "all")]
    All,
}

impl WatchPullRequests {
    pub const ALL: &'static [Self] = &[Self::Off, Self::Failures, Self::All];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Failures => "failures",
            Self::All => "all",
        }
    }
}
super::word!(WatchPullRequests);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Weekday {
    #[default]
    #[serde(rename = "mon")]
    Mon,
    #[serde(rename = "tue")]
    Tue,
    #[serde(rename = "wed")]
    Wed,
    #[serde(rename = "thu")]
    Thu,
    #[serde(rename = "fri")]
    Fri,
    #[serde(rename = "sat")]
    Sat,
    #[serde(rename = "sun")]
    Sun,
}

impl Weekday {
    pub const ALL: &'static [Self] = &[Self::Mon, Self::Tue, Self::Wed, Self::Thu, Self::Fri, Self::Sat, Self::Sun];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mon => "mon",
            Self::Tue => "tue",
            Self::Wed => "wed",
            Self::Thu => "thu",
            Self::Fri => "fri",
            Self::Sat => "sat",
            Self::Sun => "sun",
        }
    }
}
super::word!(Weekday);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WipeAfter {
    #[default]
    #[serde(rename = "never")]
    Never,
    #[serde(rename = "hour")]
    Hour,
    #[serde(rename = "day")]
    Day,
}

impl WipeAfter {
    pub const ALL: &'static [Self] = &[Self::Never, Self::Hour, Self::Day];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::Hour => "hour",
            Self::Day => "day",
        }
    }
}
super::word!(WipeAfter);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Workflow {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub enabled: bool,
    pub graph: WorkflowGraph,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowChange {
    pub op: CompactBoardSnapshotApprovalAutomationInputOp,
    pub project: ProjectChangeProject,
    #[serde(default)]
    pub task: Option<ProjectChangeTask>,
    pub workflow: WorkflowView,
    #[serde(default)]
    pub before: Option<WorkflowView>,
    #[serde(default)]
    pub changes: Option<Vec<String>>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WorkflowCheck {
    #[default]
    #[serde(rename = "changed")]
    Changed,
    #[serde(rename = "has_commits")]
    HasCommits,
    #[serde(rename = "has_pr")]
    HasPr,
    #[serde(rename = "task_type")]
    TaskType,
    #[serde(rename = "label")]
    Label,
}

impl WorkflowCheck {
    pub const ALL: &'static [Self] = &[Self::Changed, Self::HasCommits, Self::HasPr, Self::TaskType, Self::Label];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Changed => "changed",
            Self::HasCommits => "has_commits",
            Self::HasPr => "has_pr",
            Self::TaskType => "task_type",
            Self::Label => "label",
        }
    }
}
super::word!(WorkflowCheck);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WorkflowDoneWhen {
    #[default]
    #[serde(rename = "run_end")]
    RunEnd,
    #[serde(rename = "finish")]
    Finish,
}

impl WorkflowDoneWhen {
    pub const ALL: &'static [Self] = &[Self::RunEnd, Self::Finish];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::RunEnd => "run_end",
            Self::Finish => "finish",
        }
    }
}
super::word!(WorkflowDoneWhen);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowEdge {
    pub from: String,
    pub port: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowGraph {
    pub nodes: Vec<WorkflowNode>,
    pub edges: Vec<WorkflowEdge>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WorkflowJoin {
    #[default]
    #[serde(rename = "any")]
    Any,
    #[serde(rename = "all")]
    All,
}

impl WorkflowJoin {
    pub const ALL: &'static [Self] = &[Self::Any, Self::All];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::All => "all",
        }
    }
}
super::word!(WorkflowJoin);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum WorkflowNode {
    #[serde(rename = "trigger")]
    Trigger {
        on: String,
        id: String,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<WorkflowJoin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename = "column")]
    Column {
        status: Status,
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        done_when: Option<WorkflowDoneWhen>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_rounds: Option<i64>,
        id: String,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<WorkflowJoin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename = "condition")]
    Condition {
        check: WorkflowCheck,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        id: String,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<WorkflowJoin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename = "agent")]
    Agent {
        name: String,
        prompt: String,
        output: WorkflowOutput,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        claude_config_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skills: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        disabled_mcp_servers: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_only: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_conversation: Option<bool>,
        id: String,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<WorkflowJoin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename = "split")]
    Split {
        weights: Vec<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        each_run: Option<bool>,
        id: String,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<WorkflowJoin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename = "send_to_task")]
    SendToTask {
        message: String,
        max_rounds: i64,
        id: String,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<WorkflowJoin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename = "open_pr")]
    OpenPr {
        title: String,
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        draft: Option<bool>,
        id: String,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<WorkflowJoin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename = "text")]
    Text {
        text: String,
        id: String,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<WorkflowJoin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename = "task")]
    Task {
        id: String,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<WorkflowJoin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename = "project_prompt")]
    ProjectPrompt {
        which: WorkflowNodeWhich,
        id: String,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<WorkflowJoin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename = "compose")]
    Compose {
        template: String,
        id: String,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<WorkflowJoin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename = "join")]
    Join {
        separator: String,
        count: i64,
        id: String,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<WorkflowJoin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    #[serde(rename = "switch")]
    Switch {
        check: WorkflowCheck,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        id: String,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        join: Option<WorkflowJoin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
}

impl Default for WorkflowNode {
    fn default() -> Self {
        Self::Trigger {
            on: Default::default(),
            id: Default::default(),
            x: Default::default(),
            y: Default::default(),
            join: Default::default(),
            label: Default::default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowNodeRun {
    pub state: WorkflowNodeRunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<WorkflowNodeRunVerdict>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issues: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WorkflowNodeRunState {
    #[default]
    #[serde(rename = "pending")]
    Pending,
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "done")]
    Done,
    #[serde(rename = "skipped")]
    Skipped,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "stopped")]
    Stopped,
}

impl WorkflowNodeRunState {
    pub const ALL: &'static [Self] = &[Self::Pending, Self::Running, Self::Done, Self::Skipped, Self::Failed, Self::Stopped];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Done => "done",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}
super::word!(WorkflowNodeRunState);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WorkflowNodeRunVerdict {
    #[default]
    #[serde(rename = "pass")]
    Pass,
    #[serde(rename = "issues")]
    Issues,
}

impl WorkflowNodeRunVerdict {
    pub const ALL: &'static [Self] = &[Self::Pass, Self::Issues];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Issues => "issues",
        }
    }
}
super::word!(WorkflowNodeRunVerdict);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WorkflowNodeWhich {
    #[default]
    #[serde(rename = "start")]
    Start,
    #[serde(rename = "review")]
    Review,
    #[serde(rename = "merge")]
    Merge,
}

impl WorkflowNodeWhich {
    pub const ALL: &'static [Self] = &[Self::Start, Self::Review, Self::Merge];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Review => "review",
            Self::Merge => "merge",
        }
    }
}
super::word!(WorkflowNodeWhich);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WorkflowOutput {
    #[default]
    #[serde(rename = "text")]
    Text,
    #[serde(rename = "verdict")]
    Verdict,
}

impl WorkflowOutput {
    pub const ALL: &'static [Self] = &[Self::Text, Self::Verdict];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Verdict => "verdict",
        }
    }
}
super::word!(WorkflowOutput);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<WorkflowGraph>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowRun {
    pub id: String,
    pub workflow_id: String,
    #[serde(default)]
    pub workflow_name: Option<String>,
    pub task_id: String,
    pub source: WorkflowRunSource,
    pub state: WorkflowRunState,
    #[serde(default)]
    pub head: Option<String>,
    pub graph: WorkflowGraph,
    pub nodes: BTreeMap<String, WorkflowNodeRun>,
    pub rounds: BTreeMap<String, i64>,
    #[serde(default)]
    pub detail: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WorkflowRunSource {
    #[default]
    #[serde(rename = "status")]
    Status,
    #[serde(rename = "finished")]
    Finished,
    #[serde(rename = "merged")]
    Merged,
    #[serde(rename = "manual")]
    Manual,
}

impl WorkflowRunSource {
    pub const ALL: &'static [Self] = &[Self::Status, Self::Finished, Self::Merged, Self::Manual];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Finished => "finished",
            Self::Merged => "merged",
            Self::Manual => "manual",
        }
    }
}
super::word!(WorkflowRunSource);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WorkflowRunState {
    #[default]
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "done")]
    Done,
    #[serde(rename = "stopped")]
    Stopped,
}

impl WorkflowRunState {
    pub const ALL: &'static [Self] = &[Self::Running, Self::Done, Self::Stopped];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Stopped => "stopped",
        }
    }
}
super::word!(WorkflowRunState);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowView {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub graph: Value,
    pub configs: Vec<WorkflowViewConfig>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowViewConfig {
    pub node: String,
    pub id: String,
    pub name: String,
    pub agent: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowsCreatePayload {
    pub workflow: NewWorkflow,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowsRunPayload {
    pub id: String,
    pub task_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowsUpdatePayload {
    pub id: String,
    pub patch: WorkflowPatch,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WorktreeState {
    #[default]
    #[serde(rename = "none")]
    None,
    #[serde(rename = "setting_up")]
    SettingUp,
    #[serde(rename = "ready")]
    Ready,
    #[serde(rename = "tearing_down")]
    TearingDown,
    #[serde(rename = "error")]
    Error,
}

impl WorktreeState {
    pub const ALL: &'static [Self] = &[Self::None, Self::SettingUp, Self::Ready, Self::TearingDown, Self::Error];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::SettingUp => "setting_up",
            Self::Ready => "ready",
            Self::TearingDown => "tearing_down",
            Self::Error => "error",
        }
    }
}
super::word!(WorktreeState);

//! The facts the prompt builders read, as one plain value (agents/prompts/context.ts): `Prompts` (in the agents' crate,
//! later) gathers it from the services, so the builders are tested without them.

use serde::Deserialize;

use crate::texts::code_task::{Github, SetBrief, StackLevel, StartFrom, Target};
use crate::texts::common::StartLink;
use crate::texts::documents::DocumentFile;

/// What kind of thread a task row is (the contracts' `ThreadKind`): only its `_tag` is read by the prompts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "_tag")]
pub enum ThreadKind {
    Code,
    Document,
    Scratch,
    Group,
    Assistant,
    Routine,
    PensRoot,
    Pen,
    Stack,
    Learning,
    Review,
    Summary,
    WorkflowStep,
}

impl ThreadKind {
    /// The letter before its number in a task in no project (threadKind.ts `facts`).
    pub fn letter(self) -> &'static str {
        match self {
            ThreadKind::Code | ThreadKind::Document | ThreadKind::Stack => "T",
            ThreadKind::Scratch | ThreadKind::PensRoot | ThreadKind::Pen | ThreadKind::Learning => {
                "S"
            }
            ThreadKind::Group => "G",
            ThreadKind::Assistant | ThreadKind::Routine => "A",
            ThreadKind::Review | ThreadKind::Summary | ThreadKind::WorkflowStep => "T",
        }
    }

    /// A thread under a task (a reviewer, a summarizer, a workflow's step).
    pub fn is_under_task(self) -> bool {
        matches!(
            self,
            ThreadKind::Review | ThreadKind::Summary | ThreadKind::WorkflowStep
        )
    }
}

/// What goes before a task's number in its key: its project's key, else the letter for its kind (`keyLetter`).
pub fn key_letter(kind: ThreadKind, project_key: Option<&str>) -> String {
    project_key.unwrap_or(kind.letter()).to_string()
}

/// A task in another tracker that a task is for (the contracts' `ExternalLink`).
pub type ExternalLink = StartLink;

/// The thread, as its agent is told of it.
#[derive(Clone, Debug, Deserialize)]
pub struct PromptTask {
    pub id: String,
    /// `task` or `review`.
    pub kind: String,
    pub number: i64,
    pub title: String,
    pub description: String,
    pub work_dir: Option<String>,
    pub parent_id: Option<String>,
    pub group_name: Option<String>,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub base_branch: Option<String>,
    pub start_from: Option<StartFrom>,
    pub merges_into: Option<String>,
    pub github_stack: Option<i64>,
    pub external_links: Vec<ExternalLink>,
    pub session_id: Option<String>,
}

/// The thread's project.
#[derive(Clone, Debug, Deserialize)]
pub struct PromptProject {
    pub id: String,
    pub name: String,
    pub key: String,
    pub repo_path: String,
    pub base_branch: Option<String>,
    pub pull_requests: bool,
    pub start_prompt: Option<String>,
}

/// A thread under a task: the task, with its worktree when that is ready.
#[derive(Clone, Debug, Deserialize)]
pub struct PromptParent {
    pub number: i64,
    pub title: String,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub worktree_ready: bool,
}

/// A group task's group's projects, or (HE-138) those a learning thread reads besides its own.
#[derive(Clone, Debug, Deserialize)]
pub struct PromptGroupProject {
    pub id: String,
    pub name: String,
    pub key: String,
    pub repo_path: String,
}

/// The run's own profile.
#[derive(Clone, Debug, Deserialize)]
pub struct PromptProfile {
    pub id: String,
    pub name: String,
}

/// A profile on the host, and whose agents it lets in.
#[derive(Clone, Debug, Deserialize)]
pub struct PromptProfileAccess {
    pub id: String,
    pub name: String,
    pub agent_access: Vec<String>,
}

/// Whether `profile` lets the agents of the profile named `name` in.
pub fn grants(profile: &PromptProfileAccess, name: &str) -> bool {
    profile.name == name || profile.agent_access.iter().any(|n| n == "*" || n == name)
}

/// The facts the prompt builders read.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptContext {
    pub task: PromptTask,
    pub project: Option<PromptProject>,
    pub parent: Option<PromptParent>,
    /// A group task's group's projects (not archived).
    pub group: Vec<PromptGroupProject>,
    /// The documents its labels ask for, by label, in the task's own folder.
    pub docs: Vec<DocumentFile>,
    /// The task it merges into, while that one is not done.
    pub target: Option<Target>,
    /// It runs on Codex (or an ACP agent) rather than Claude Code.
    pub codex: bool,
    /// HE-69: it runs on an ACP agent (`codex` too).
    #[serde(default)]
    pub acp: Option<bool>,
    /// It is in plan mode, which a Codex run is told.
    pub plan: bool,
    pub profile: PromptProfile,
    pub profiles: Vec<PromptProfileAccess>,
    /// The GitHub account its gh tools act as.
    pub github_account: Option<String>,
    /// For a pen's own thread, its pen as it is now (`pen_brief`); "" for any other.
    pub pen: String,
    /// HE-105: for a stack's own thread, its stack as it is now (`stack_brief`); "" for any other.
    pub stack_brief: String,
    /// HE-105: for a task that's a level of a stack, its place in it.
    pub stack_level: Option<StackLevel>,
    /// HE-134: the `learning-builder`'s model, for a learning thread on Claude Code whose subject has one.
    #[serde(default)]
    pub builder: Option<String>,
    /// HE-138: for a learning thread, the other projects its subject reads (not archived), in the order given.
    #[serde(default)]
    pub learning_projects: Vec<PromptGroupProject>,
    /// HE-118: for a task of a set across repositories, the set as it is now.
    #[serde(default)]
    pub set: Option<SetBrief>,
    /// Where a task with its own branch opens its pull request, if its repository is on GitHub.
    pub github: Option<Github>,
    /// It has the board's gh server.
    pub gh_tools: bool,
    /// The project's workflow opens the pull request once the work is done.
    pub board_pr: bool,
    /// The workflow's In progress text, in place of the start prompt.
    pub workflow_start: Option<String>,
    /// It has the board's docs server.
    pub docs_tools: bool,
    /// It has the desktop server: the host's name.
    pub desktop_host: Option<String>,
    /// It has the `spaces` server: the host's name.
    pub spaces_host: Option<String>,
    /// It has the `browser` server.
    pub browser_tools: bool,
    /// The `a2ui` experiment is on.
    pub a2ui: bool,
    /// Its temp folder, its `$TMPDIR`.
    pub tmp: Option<String>,
    /// For the assistant and its routines, its memory as its files say now, last.
    pub memory: String,
}

/// What goes before a thread's number in the key its prompts give it: its project's key, else `G` for a task of a
/// group, else the letter for its kind (context.ts `keyPrefix`).
pub fn key_prefix(
    kind: ThreadKind,
    group_name: Option<&str>,
    project: Option<&PromptProject>,
) -> String {
    if project.is_none() && group_name.is_some() {
        "G".to_string()
    } else {
        key_letter(kind, project.map(|p| p.key.as_str()))
    }
}

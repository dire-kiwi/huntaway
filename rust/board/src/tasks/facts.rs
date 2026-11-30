//! What the task rules (`decide.rs`, `checks.rs`) are given besides the rows they change: the types of
//! apps/server/src/tasks/decide.ts, checks.ts and MergeFacts.ts that cross from the service (`service.rs`, which reads
//! them under the task's lock) to the pure functions.

use std::future::Future;
use std::pin::Pin;

use huntaway_protocol::contracts::{Task, TaskPatch};

use super::columns::TaskColumns;

/// A project, as a task's rules read it (checks.ts `ProjectFacts`, with TaskRepo.ts `ProjectRef`'s configs).
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectFacts {
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub key: String,
    pub former_keys: Vec<String>,
    pub archived: bool,
    pub base_branch: Option<String>,
    pub use_worktrees: bool,
    pub is_git: bool,
    /// The project's preview of each pull request, with `{pr}` for its number.
    pub pr_preview_url: Option<String>,
    /// Its own configs, which override its profile's when not empty (`ProjectRef.claude_config_ids`); the rules don't
    /// read it.
    pub claude_config_ids: Option<Vec<String>>,
}

/// Whether the task's pull request has the approving review its project or profile asks for before a merge.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PrApproval {
    #[default]
    NotRequired,
    Required {
        /// The pull request it was read for.
        url: Option<String>,
        approved: bool,
        error: Option<String>,
    },
}

/// What git and GitHub say of a task, for one change (MergeFacts.ts `GitFacts`). `Default` is `NO_GIT_FACTS`: until
/// the merge area reads them (R5), every change is decided with these.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitFacts {
    pub git_work: bool,
    pub worktree_folder_exists: bool,
    pub start_commit: Option<String>,
    pub pr_approval: PrApproval,
}

/// The merge area's reader of the facts (MergeFacts.ts `GitFactsReader`, registered as `Merges.registered` does): what
/// git and GitHub say of `task` for `patch`. Only asked when `needs_git_facts` says the change needs them.
pub trait MergeFactsReader: Send + Sync {
    fn read<'a>(
        &'a self,
        task: &'a Task,
        patch: &'a TaskPatch,
    ) -> Pin<Box<dyn Future<Output = GitFacts> + Send + 'a>>;
}

/// What `decide_update` needs from beyond the task's row (decide.ts `UpdateFacts`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateFacts {
    /// Its project; None for a task in none.
    pub project: Option<ProjectFacts>,
    /// A run of the task's is going.
    pub running: bool,
    /// The configs it may run with: its project's, else its profile's.
    pub configs: Vec<String>,
    /// The tasks the change may name or link to: its project's, and any the patch names by id.
    pub tasks: Vec<Task>,
    /// Git finds changes of its own to merge.
    pub git_work: bool,
    /// Its worktree's folder exists.
    pub worktree_folder_exists: bool,
    /// The commit its branch started from.
    pub start_commit: Option<String>,
    pub pr_approval: PrApproval,
    /// A position after every task in its project's Ready for merge column.
    pub end_of_merge_queue: f64,
    /// The pen the change puts the task in (`Some(None)`: none); None when it asks for neither `pen` nor `pen_id`.
    pub pen: Option<Option<String>>,
    /// HE-118: the key of the set's lead whose run is working in this task's worktree.
    pub lead_holds: Option<String>,
}

impl UpdateFacts {
    /// `{ ...facts, ...git }`.
    pub fn with_git(mut self, git: GitFacts) -> UpdateFacts {
        self.git_work = git.git_work;
        self.worktree_folder_exists = git.worktree_folder_exists;
        self.start_commit = git.start_commit;
        self.pr_approval = git.pr_approval;
        self
    }
}

/// What `decide_update` decided (decide.ts `Decision`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Decision {
    pub columns: TaskColumns,
    /// What the board tells the task's thread about the change.
    pub notes: Vec<String>,
}

/// Which numbers a new task's comes from: its project's counter, or the next of its family in its profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberFamily {
    Project,
    Group,
    Scratch,
    Assistant,
}

/// Where a new task goes, as the request and the rows found for it say (decide.ts `Place`).
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    Project(ProjectFacts),
    Scratch {
        profile_id: String,
    },
    /// `projects`: how many of the profile's projects that aren't archived are in the group.
    Group {
        profile_id: String,
        group: String,
        projects: i64,
    },
}

/// What `decide_create` needs (decide.ts `CreateFacts`).
#[derive(Debug, Clone, PartialEq)]
pub struct CreateFacts {
    pub place: Place,
    /// The configs it may run with: its project's, else its profile's.
    pub configs: Vec<String>,
    /// Its project's tasks, for dependencies and what it merges into or starts from.
    pub tasks: Vec<Task>,
}

/// A task to insert: its number and position are the store's to give (decide.ts `NewRow`). `columns.title` is set.
#[derive(Debug, Clone, PartialEq)]
pub struct NewRow {
    pub family: NumberFamily,
    pub profile_id: String,
    pub project_id: Option<String>,
    pub columns: TaskColumns,
    /// Described but not titled: it has a placeholder title, and a generated one is due.
    pub generate_title: bool,
}

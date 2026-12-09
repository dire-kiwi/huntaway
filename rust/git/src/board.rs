//! What the git area reads of the board and asks of the areas around it.
//!
//! Reads go straight to the store's rows ([`Reads`], over the server's [`Db`]): `TaskRepo.get`, `projectTasks`,
//! `reviewThreads`, `heldBy`, `worktreesInFlux`, `ProjectRepo.get`, `ProfileRepo.get`, their `running`.
//!
//! Writes and the rest are a [`Board`], which the composition root implements over the services that own them:
//! `Tasks.change` (the task's checks, its event), `Threads.notice`, and what other areas do around a worktree
//! (`Projects.recordFingerprint`, `Relocation.hold`, `Leftovers.stopTask`, `Checkpoints.forget`, `Projects.delete`,
//! `Profiles.delete`). Those but `change` and `notice` do nothing by default, for the tests that need none of them.

use std::sync::Arc;

use huntaway_platform::changes::Actor;
use huntaway_platform::db::Db;
use huntaway_store::rows::json::{Context, Rewind, StartFrom, TaskKind, WorktreeState};
use huntaway_store::rows::profile::{self, ProfileRow};
use huntaway_store::rows::project::{self, ProjectRow};
use huntaway_store::rows::task::{self, TaskRow};

use crate::github_access::BoxFut;

/// A thread notice's level, as `Threads.notice` takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Warning => "warning",
            Level::Error => "error",
        }
    }
}

/// The task columns the git area writes (`TaskColumns`): each `Some` is set.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TaskColumns {
    pub worktree_state: Option<WorktreeState>,
    pub worktree_error: Option<Option<String>>,
    pub worktree_path: Option<Option<String>>,
    pub branch: Option<Option<String>>,
    pub base_branch: Option<Option<String>>,
    pub start_from: Option<Option<StartFrom>>,
    /// Checkpoints' (R5.2): a rewind's conversation rollback, or a new conversation.
    pub session_id: Option<Option<String>>,
    pub rewind: Option<Option<Rewind>>,
    pub context: Option<Option<Context>>,
}

/// A stored value as the wire has it: the same JSON.
fn wire<A: serde::Serialize, B: serde::de::DeserializeOwned>(a: &A) -> serde_json::Result<B> {
    serde_json::from_value(serde_json::to_value(a)?)
}

impl TaskColumns {
    /// The columns as `Areas::tasks_change` takes them.
    pub fn of_board(&self) -> serde_json::Result<huntaway_board::tasks::columns::TaskColumns> {
        Ok(huntaway_board::tasks::columns::TaskColumns {
            worktree_state: self.worktree_state.as_ref().map(wire).transpose()?,
            worktree_error: self.worktree_error.clone(),
            worktree_path: self.worktree_path.clone(),
            branch: self.branch.clone(),
            base_branch: self.base_branch.clone(),
            start_from: self.start_from.as_ref().map(wire).transpose()?,
            session_id: self.session_id.clone(),
            rewind: self.rewind.as_ref().map(wire).transpose()?,
            context: self.context.as_ref().map(wire).transpose()?,
            ..Default::default()
        })
    }

    /// The columns set on `row`.
    pub fn apply(&self, row: &mut TaskRow) {
        if let Some(v) = self.worktree_state {
            row.worktree_state = v;
        }
        if let Some(v) = &self.worktree_error {
            row.worktree_error = v.clone();
        }
        if let Some(v) = &self.worktree_path {
            row.worktree_path = v.clone();
        }
        if let Some(v) = &self.branch {
            row.branch = v.clone();
        }
        if let Some(v) = &self.base_branch {
            row.base_branch = v.clone();
        }
        if let Some(v) = &self.start_from {
            row.start_from = v.clone();
        }
        if let Some(v) = &self.session_id {
            row.session_id = v.clone();
        }
        if let Some(v) = &self.rewind {
            row.rewind = v.clone();
        }
        if let Some(v) = &self.context {
            row.context = v.clone();
        }
    }
}

/// The task isn't there (`TaskNotFound`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("task {id} not found")]
pub struct TaskNotFound {
    pub id: String,
}

/// Why a project or profile wasn't deleted: it isn't there, or (`Conflict` `agent_running`) its agents run.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DeleteRefused {
    #[error("{0} not found")]
    NotFound(String),
    #[error("{detail}")]
    Conflict { reason: String, detail: String },
}

/// What a teardown runs before a worktree goes (`Worktrees.beforeTeardown`: the task's terminals ended).
pub type TeardownHook = Arc<dyn Fn(String) -> BoxFut<'static, ()> + Send + Sync>;

/// What the git area asks of the board and the areas beside it. See the module's documentation.
pub trait Board: Send + Sync {
    /// `Tasks.change(task, () => columns, by)`, under the task's lock, which the caller doesn't hold: the task as it is
    /// after the write.
    fn change<'a>(
        &'a self,
        task: &'a str,
        columns: TaskColumns,
        by: Actor,
    ) -> BoxFut<'a, Result<TaskRow, TaskNotFound>>;

    /// `Threads.notice`: a notice in the task's thread. Failures are the board's to log.
    fn notice(&self, task: &str, level: Level, text: &str, detail: Option<&str>);

    /// `Projects.recordFingerprint` (6.11): the project's folder may have become a repository since the board last
    /// looked, or have its first commits.
    fn record_fingerprint<'a>(&'a self, _project: &'a str) -> BoxFut<'a, ()> {
        Box::pin(async {})
    }

    /// `Relocation.hold` (6.11): what holds the project's folder where it is while a worktree is set up, once a move
    /// under way is done. Dropped when the setup is done.
    fn hold_project<'a>(&'a self, _project: &'a str) -> BoxFut<'a, Box<dyn Send>> {
        Box::pin(async { Box::new(()) as Box<dyn Send> })
    }

    /// `Leftovers.stopTask`: stop what the task's agents left running from worktree `wt` (test servers), before it
    /// goes. An error is noted in the thread.
    fn stop_leftovers<'a>(
        &'a self,
        _task: &'a TaskRow,
        _wt: &'a str,
    ) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    /// `Checkpoints.forget` (4.3, R5.2): drop the task's checkpoints from `repo`. The composition root calls
    /// [`crate::checkpoints::Checkpoints::forget`].
    fn forget_checkpoints<'a>(&'a self, _task: &'a str, _repo: &'a str) -> BoxFut<'a, ()> {
        Box::pin(async {})
    }

    /// `Projects.delete`, once its worktrees are gone.
    fn delete_project(&self, id: &str) -> Result<(), DeleteRefused>;

    /// `Profiles.delete`, once its projects' worktrees are gone.
    fn delete_profile(&self, id: &str) -> Result<(), DeleteRefused>;
}

/// The board's rows the git area reads.
#[derive(Clone)]
pub struct Reads {
    pub db: Arc<Db>,
}

/// A read that failed: logged, and taken as nothing there (the TypeScript's would be a defect).
fn logged<T>(what: &str, r: huntaway_store::Result<T>, fallback: T) -> T {
    r.unwrap_or_else(|e| {
        tracing::error!(module = "git", "reading {what}: {e}");
        fallback
    })
}

impl Reads {
    pub fn new(db: Arc<Db>) -> Reads {
        Reads { db }
    }

    pub fn task(&self, id: &str) -> Option<TaskRow> {
        logged("a task", self.db.read(|c| task::get(c, id)), None)
    }

    pub fn project(&self, id: &str) -> Option<ProjectRow> {
        logged("a project", self.db.read(|c| project::get(c, id)), None)
    }

    pub fn profile(&self, id: &str) -> Option<ProfileRow> {
        logged("a profile", self.db.read(|c| profile::get(c, id)), None)
    }

    /// The project a task is in, if it has one.
    pub fn project_of(&self, task: &TaskRow) -> Option<ProjectRow> {
        task.project_id.as_deref().and_then(|p| self.project(p))
    }

    /// A project's tasks (not its review threads), in board order.
    pub fn project_tasks(&self, project: &str) -> Vec<TaskRow> {
        logged(
            "a project's tasks",
            self.db
                .read(|c| task::of_project(c, project, TaskKind::Task)),
            Vec::new(),
        )
    }

    /// A profile's projects.
    pub fn projects(&self, profile: &str) -> Vec<ProjectRow> {
        logged(
            "a profile's projects",
            self.db.read(|c| project::list(c, profile)),
            Vec::new(),
        )
    }

    pub fn review_threads(&self, id: &str) -> Vec<TaskRow> {
        logged(
            "review threads",
            self.db.read(|c| task::review_threads(c, id)),
            Vec::new(),
        )
    }

    pub fn held_by(&self, id: &str) -> Option<TaskRow> {
        logged("a set's lead", self.db.read(|c| task::held_by(c, id)), None)
    }

    pub fn worktrees_in_flux(&self) -> Vec<TaskRow> {
        logged(
            "worktrees in flux",
            self.db.read(task::worktrees_in_flux),
            Vec::new(),
        )
    }

    pub fn running_in_project(&self, id: &str) -> i64 {
        logged(
            "running agents",
            self.db.read(|c| task::running(c, Some(id), None)),
            0,
        )
    }

    pub fn running_in_profile(&self, id: &str) -> i64 {
        logged(
            "running agents",
            self.db.read(|c| task::running(c, None, Some(id))),
            0,
        )
    }

    /// The task's key (`X-3`), from its project's key.
    pub fn key(&self, t: &TaskRow) -> String {
        let p = self.project_of(t);
        task::key(t, p.as_ref().map(|p| p.key.as_str()))
    }
}

/// Whether a task counts as merged for the tasks that depend on it or merge into it (tasks/checks.ts `isMerged`).
pub fn is_merged(t: &TaskRow) -> bool {
    use huntaway_store::rows::json::{Resolution, Status};
    t.status == Status::Done && matches!(t.resolution, None | Some(Resolution::Done))
}

/// A scratch task (tasks/checks.ts `isScratch`).
pub fn is_scratch(t: &TaskRow) -> bool {
    use huntaway_store::rows::json::TaskType;
    t.kind == TaskKind::Task && t.task_type == Some(TaskType::Scratch)
}

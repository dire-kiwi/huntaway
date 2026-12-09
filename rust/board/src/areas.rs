//! What the board's services share, built once in the composition root (`huntaway-server`'s `Server::new`): the
//! database, the locks, the reactor's queue, the data folder, the home folder `~` stands for, and processes. Each area
//! adds its methods in an `impl Areas` block of its own module (`tasks::service`, `projects`, `pens`, `attachments`),
//! so adding an area is adding its module.

use std::path::PathBuf;
use std::sync::Arc;

use huntaway_platform::changes::{Change, Changes};
use huntaway_platform::db::Db;
use huntaway_platform::keyed_lock::KeyedLock;
use huntaway_platform::proc::Proc;
use huntaway_store::datadir::DataDir;

pub struct Areas {
    pub db: Arc<Db>,
    pub locks: Arc<KeyedLock>,
    /// What a change offers the reactor after its commit.
    pub changes: Arc<Changes<Change>>,
    pub data: DataDir,
    /// The home folder `~` in a path the user gives stands for.
    pub home: PathBuf,
    pub proc: Proc,
    /// `--no-agents`: no Claude Code or Codex here.
    pub no_agents: bool,
    /// R5.5: the merge area's reader of the git and GitHub facts a task's change needs (`MergeFacts.register`).
    pub merge_facts: std::sync::RwLock<Option<Arc<dyn crate::tasks::facts::MergeFactsReader>>>,
    /// R7.4: the workflows area's reader of what a task's prompts, run's end and merge need of its workflows
    /// (`WorkflowFacts.register`).
    workflow_facts: std::sync::RwLock<Option<Arc<dyn crate::workflow_facts::WorkflowFactsReader>>>,
    /// `TaskDeletion` (the composition root's, over the runs and git areas): what [`Areas::delete_task`] goes through.
    task_deletion: std::sync::RwLock<Option<Arc<dyn TaskDeletion>>>,
}

/// `TaskDeletion.delete` (apps/server/src/runs/TaskDeletion.ts): a task deleted all the way, its agent and its reviewers'
/// stopped and their queues dropped, its worktree torn down forced (its branch deleted with `delete_branch`) and the
/// tasks stacked on it kept going where it went, then [`Areas::tasks_delete`]. The composition root implements it over
/// the runs and git areas, which the board doesn't reach.
pub trait TaskDeletion: Send + Sync {
    fn delete<'a>(
        &'a self,
        id: &'a str,
        delete_branch: bool,
        by: &'a huntaway_platform::changes::Actor,
    ) -> futures_util::future::BoxFuture<'a, Result<(), crate::Fail>>;
}

impl Areas {
    pub fn new(db: Arc<Db>, data: DataDir, home: PathBuf, no_agents: bool) -> Areas {
        Areas {
            db,
            locks: Arc::new(KeyedLock::new()),
            changes: Arc::new(Changes::new()),
            data,
            home,
            proc: Proc::new(),
            no_agents,
            merge_facts: std::sync::RwLock::new(None),
            workflow_facts: std::sync::RwLock::new(None),
            task_deletion: std::sync::RwLock::new(None),
        }
    }

    /// The composition root's `TaskDeletion`, from now on.
    pub fn register_task_deletion(&self, deletion: Arc<dyn TaskDeletion>) {
        *self
            .task_deletion
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(deletion);
    }

    /// `TaskDeletion.delete`: what the user's `tasks.delete`, an agent's approved `delete_task`, a suggestion, a
    /// learning subject, a routine's pruning and the reactor's stack threads all reach. Without one registered (the
    /// board on its own, in tests), only [`Areas::tasks_delete`]: there are no runs to stop or worktrees to remove.
    pub async fn delete_task(
        &self,
        id: &str,
        delete_branch: bool,
        by: &huntaway_platform::changes::Actor,
    ) -> Result<(), crate::Fail> {
        let deletion = self
            .task_deletion
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        match deletion {
            Some(d) => d.delete(id, delete_branch, by).await,
            None => self.tasks_delete(id, delete_branch, by).await,
        }
    }

    /// The merge area's reader of a change's git facts, from now on (`MergeFacts.register`).
    pub fn register_merge_facts(&self, reader: Arc<dyn crate::tasks::facts::MergeFactsReader>) {
        *self.merge_facts.write().unwrap_or_else(|e| e.into_inner()) = Some(reader);
    }

    /// The workflows area's reader of a task's workflows, from now on (`WorkflowFacts.register`).
    pub fn register_workflow_facts(
        &self,
        reader: Arc<dyn crate::workflow_facts::WorkflowFactsReader>,
    ) {
        *self
            .workflow_facts
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(reader);
    }

    /// The workflows area's reader, once it registered one: None is a project with no workflow.
    pub fn workflow_facts(&self) -> Option<Arc<dyn crate::workflow_facts::WorkflowFactsReader>> {
        self.workflow_facts
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Over a database in memory and a data folder in `root`, for tests.
    pub fn test(root: impl Into<PathBuf>) -> Areas {
        let events = Arc::new(huntaway_platform::events::Events::new());
        let root = root.into();
        Areas::new(Arc::new(Db::memory(events)), DataDir::at(&root), root, true)
    }
}

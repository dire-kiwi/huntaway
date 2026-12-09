//! The git area as the composition root builds it (`Main.ts`'s `Git`, `TaskBase`, `Worktrees`, `ChangesTab`,
//! `FilesTab` and `Checkpoints` layers): `huntaway-git`'s services over the server's database, and [`ServerBoard`], the
//! [`huntaway_git::board::Board`] they write through.
//!
//! What the board does for the git area:
//!
//! - `change` is `Tasks.change` ([`huntaway_board::Areas::tasks_change`]): under the task's lock, the columns written
//!   and the `task` event published in one transaction, then the change offered to the reactor.
//! - `notice` is `Threads.notice`, a notice in the task's thread.
//! - `delete_project`, `delete_profile` refuse: `Projects.delete` is async (`Areas::projects_delete`), so the server's
//!   `projects.delete` and `profiles.delete` call `Worktrees::clear_project`/`clear_profile` and then the areas'
//!   deletions themselves.
//! - `hold_project` and `record_fingerprint` are R7.14's `Relocation` and `Projects`; `stop_leftovers` is `Leftovers`'
//!   (`huntaway-runs`), over the task's temp folder and worktree; `forget_checkpoints` is the checkpoints'.
//! - GitHub is gh's (R5.3, [`GitHub`]); the worktree lock is the area's own `KeyedLock` until the server has one for
//!   every area.

use std::sync::{Arc, OnceLock, Weak};

use huntaway_board::Fail;
use huntaway_git::board::{Board, DeleteRefused, Level, Reads, TaskColumns, TaskNotFound};
use huntaway_git::changes_tab::ChangesTab;
use huntaway_git::checkpoints::Checkpoints;
use huntaway_git::files_tab::FilesTab;
use huntaway_git::github::access::GitHubAccessLive;
use huntaway_git::github::gh::{Gh, GhConfig};
use huntaway_git::github::merged_watcher::MergedWatcher;
use huntaway_git::github::pr_watch::PrWatch;
use huntaway_git::github::pull_requests::PullRequests;
use huntaway_git::github::repos::GithubRepos;
use huntaway_git::github::stacks::{GhStacks, GitHubAccessStacked};
use huntaway_git::github_access::BoxFut;
use huntaway_git::relocation::Relocation;
use huntaway_git::restack::Restack;
use huntaway_git::status_scripts::StatusScripts;
use huntaway_git::{Git, TaskBase, Worktrees};
use huntaway_platform::changes::Actor;
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::keyed_lock::KeyedLock;
use huntaway_runs::leftovers::{LeftoverScope, Leftovers};
use huntaway_runs::task_tmp::TaskTmp;
use huntaway_store::rows::task::{self, TaskRow};

/// The board the git area writes through. See the module's documentation.
pub struct ServerBoard {
    areas: Arc<huntaway_board::Areas>,
    threads: Arc<huntaway_threads::threads::Threads>,
    checkpoints: OnceLock<Weak<Checkpoints>>,
    /// R7.14: what holds a project's folder during a setup, and records its fingerprint.
    relocation: OnceLock<Weak<Relocation>>,
    /// The tasks' temp folders: what a task left running from its worktree or its folder is stopped before the
    /// worktree goes (`Leftovers.stopTask`).
    task_tmp: OnceLock<Arc<TaskTmp>>,
}

impl ServerBoard {
    pub fn new(
        areas: Arc<huntaway_board::Areas>,
        threads: Arc<huntaway_threads::threads::Threads>,
    ) -> ServerBoard {
        ServerBoard {
            threads,
            areas,
            checkpoints: OnceLock::new(),
            relocation: OnceLock::new(),
            task_tmp: OnceLock::new(),
        }
    }
}

impl Board for ServerBoard {
    fn change<'a>(
        &'a self,
        id: &'a str,
        columns: TaskColumns,
        by: Actor,
    ) -> BoxFut<'a, Result<TaskRow, TaskNotFound>> {
        Box::pin(async move {
            let not_found = || TaskNotFound { id: id.to_owned() };
            let columns = columns.of_board().map_err(|e| {
                tracing::error!(module = "tasks", "task={id} its columns: {e}");
                not_found()
            })?;
            if let Err(e) = self.areas.tasks_change(id, |_| Some(columns), &by).await {
                if let Fail::Defect(e) = e {
                    tracing::error!(module = "tasks", "task={id} writing its columns: {e}");
                }
                return Err(not_found());
            }
            self.areas
                .db
                .read(|c| task::get(c, id))
                .ok()
                .flatten()
                .ok_or_else(not_found)
        })
    }

    fn notice(&self, task: &str, level: Level, text: &str, detail: Option<&str>) {
        use huntaway_protocol::thread::NoticeLevel;
        let level = match level.as_str() {
            "warning" => NoticeLevel::Warning,
            "error" => NoticeLevel::Error,
            _ => NoticeLevel::Info,
        };
        // A task gone meanwhile is left be.
        if let Err(e) = self.threads.notice(task, level, text, detail) {
            tracing::debug!(module = "threads", "task={task} a notice: {e}");
        }
    }

    fn record_fingerprint<'a>(&'a self, project: &'a str) -> BoxFut<'a, ()> {
        Box::pin(async move {
            self.areas.projects_record_fingerprint(project).await;
        })
    }

    fn hold_project<'a>(&'a self, project: &'a str) -> BoxFut<'a, Box<dyn Send>> {
        Box::pin(async move {
            match self.relocation.get().and_then(Weak::upgrade) {
                Some(r) => Box::new(r.hold(project).await) as Box<dyn Send>,
                None => Box::new(()) as Box<dyn Send>,
            }
        })
    }

    fn stop_leftovers<'a>(
        &'a self,
        task: &'a TaskRow,
        wt: &'a str,
    ) -> BoxFut<'a, Result<(), String>> {
        Box::pin(async move {
            let Some(tmp) = self.task_tmp.get() else {
                return Ok(());
            };
            let owner = match (task.kind, &task.parent_id) {
                (huntaway_store::rows::json::TaskKind::Review, Some(p)) => p.as_str(),
                _ => task.id.as_str(),
            };
            let scope = LeftoverScope {
                tmp: vec![tmp.dir(owner)],
                worktrees: vec![wt.to_owned()],
                data_dir: tmp.data_dir().to_owned(),
                tmp_root: Some(tmp.root.clone()),
            };
            Leftovers::new()
                .stop_task(&scope, &format!("task {}", task.id), None)
                .await;
            Ok(())
        })
    }

    fn forget_checkpoints<'a>(&'a self, task: &'a str, repo: &'a str) -> BoxFut<'a, ()> {
        Box::pin(async move {
            if let Some(c) = self.checkpoints.get().and_then(Weak::upgrade) {
                c.forget(task, repo).await;
            }
        })
    }

    // Not reached: the server deletes through `Worktrees::clear_project` and `Areas::projects_delete`.
    fn delete_project(&self, id: &str) -> Result<(), DeleteRefused> {
        Err(DeleteRefused::Conflict {
            reason: "in_use".into(),
            detail: format!("project {id} is deleted with projects.delete"),
        })
    }

    // Not reached: the server deletes through `Worktrees::clear_profile` and `Profiles::delete`.
    fn delete_profile(&self, id: &str) -> Result<(), DeleteRefused> {
        Err(DeleteRefused::Conflict {
            reason: "in_use".into(),
            detail: format!("profile {id} is deleted with profiles.delete"),
        })
    }
}

/// Why `Worktrees::clear_project` or `clear_profile` refused, as the RPC's error: `NotFound` for the `kind` `id`, or
/// its `Conflict`.
pub fn refused(e: DeleteRefused, kind: &str, id: &str) -> huntaway_protocol::errors::RpcError {
    use huntaway_protocol::contracts::ConflictReason;
    use huntaway_protocol::errors::RpcError;
    match e {
        DeleteRefused::NotFound(_) => RpcError::not_found(kind, id),
        DeleteRefused::Conflict { reason, detail } => RpcError::Conflict {
            reason: ConflictReason::ALL
                .into_iter()
                .find(|r| r.as_str() == reason)
                .unwrap_or(ConflictReason::AgentRunning),
            detail,
        },
    }
}

/// The github area's services (`GithubLive`, `PullRequests`, `PrWatch`, `MergedWatcher`).
pub struct GitHub {
    pub gh: Arc<Gh>,
    pub prs: Arc<PrWatch>,
    pub pull_requests: Arc<PullRequests>,
    pub merged: Arc<MergedWatcher>,
    pub repos: Arc<GithubRepos>,
    /// 4.8: GitHub's stacked pull requests (R5.5).
    pub stacks: Arc<GhStacks>,
}

/// The git area's services.
pub struct GitArea {
    /// The github area's (R5.3).
    pub github: GitHub,
    pub board: Arc<ServerBoard>,
    pub base: Arc<TaskBase>,
    pub worktrees: Arc<Worktrees>,
    pub changes: ChangesTab,
    pub files: FilesTab,
    pub checkpoints: Arc<Checkpoints>,
    /// R7.14: tasks made from one prompt (`tasks.fanout`, `tasks.pickFanout`).
    pub fanout: Arc<huntaway_git::fanout::Fanout>,
    /// R7.14: changing a project's folder (`projects.update` with a new `repo_path`).
    pub relocation: Arc<Relocation>,
    /// 4.8: stack levels restacked once the level below merged (R5.5).
    pub restack: Arc<Restack>,
    /// 4.1: a project's scripts on its tasks' column moves (the reactor's).
    pub status_scripts: Arc<StatusScripts>,
    /// The tasks' temp folders, removed once done or deleted (`TaskTmp`; the reactor's and the sweeper's).
    pub task_tmp: Arc<TaskTmp>,
}

impl GitArea {
    pub fn new(
        config: &ServerConfig,
        db: Arc<Db>,
        threads: Arc<huntaway_threads::threads::Threads>,
        areas: Arc<huntaway_board::Areas>,
    ) -> GitArea {
        let home = config.home.to_string_lossy().into_owned();
        let db_for_tmp = db.clone();
        let board = Arc::new(ServerBoard::new(areas.clone(), threads));
        let git = Git::new(config.agent_env());
        // R5.3: GitHub through gh, as each task's account (`GithubLive`).
        let gh = Arc::new(Gh::new(GhConfig::of(config), git.clone()));
        let base = Arc::new(TaskBase::new(
            git.clone(),
            Arc::new(GitHubAccessLive { gh: gh.clone() }),
            Reads::new(db.clone()),
            board.clone(),
            home.clone(),
            config
                .ssh_config
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
        ));
        let worktrees = Worktrees::new(base.clone(), KeyedLock::new());
        let prs = Arc::new(PrWatch::new(gh.clone(), base.clone()));
        // 4.8: GitHub's stacks, and the restack, which reaches them through the stacked access (`GitHubAccessStacked`).
        let stacks = GhStacks::new(gh.clone(), base.clone(), areas.clone());
        let restack = Restack::new(
            base.clone(),
            worktrees.clone(),
            areas.clone(),
            Arc::new(GitHubAccessStacked {
                live: GitHubAccessLive { gh: gh.clone() },
                stacks: stacks.clone(),
            }),
        );
        let github = GitHub {
            pull_requests: Arc::new(PullRequests::new(gh.clone(), base.clone(), areas.clone())),
            // Whether its agent runs: the task's `running` column until `main.rs` gives it the runs area's.
            merged: Arc::new(MergedWatcher::new(
                prs.clone(),
                worktrees.clone(),
                areas.clone(),
                Arc::new({
                    let reads = Reads::new(db.clone());
                    move |id: &str| reads.task(id).is_some_and(|t| t.running)
                }),
            )),
            repos: Arc::new(GithubRepos::with_projects(
                gh.clone(),
                git.clone(),
                areas.clone(),
                &home,
            )),
            stacks,
            prs,
            gh,
        };
        let status_scripts = StatusScripts::new(
            base.reads.clone(),
            board.clone(),
            home.clone(),
            git.agent_env().clone(),
        );
        let checkpoints = Checkpoints::new(
            git,
            db,
            board.clone(),
            home,
            config.data_dir.to_string_lossy().into_owned(),
        );
        let _ = board.checkpoints.set(Arc::downgrade(&checkpoints));
        // R7.14: the CLAUDE_CONFIG_DIR agents inherit (unless the server's own, which they don't).
        let claude_config_dir = std::env::var("CLAUDE_CONFIG_DIR").ok().filter(|_| {
            !config
                .agent_env()
                .iter()
                .any(|(k, _)| k == "CLAUDE_CONFIG_DIR")
        });
        let relocation = Relocation::new(
            base.git.clone(),
            areas.clone(),
            &base.home,
            claude_config_dir,
        );
        let _ = board.relocation.set(Arc::downgrade(&relocation));
        let task_tmp = Arc::new(TaskTmp::new(
            db_for_tmp,
            &config.tmp_dir,
            config.task_tmp_root.as_deref(),
            &config.data_dir,
        ));
        let _ = board.task_tmp.set(task_tmp.clone());
        let fanout = Arc::new(huntaway_git::fanout::Fanout::new(
            github.gh.clone(),
            base.clone(),
            worktrees.clone(),
            areas,
        ));
        GitArea {
            task_tmp,
            relocation,
            fanout,
            github,
            changes: ChangesTab::new(base.clone()),
            files: FilesTab::new(base.clone()),
            board,
            base,
            worktrees,
            checkpoints,
            restack,
            status_scripts,
        }
    }
}

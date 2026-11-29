//! The git area as the composition root builds it (`Main.ts`'s `Git`, `TaskBase`, `Worktrees`, `ChangesTab`,
//! `FilesTab` and `Checkpoints` layers): `huntaway-git`'s services over the server's database, and [`ServerBoard`], the
//! [`huntaway_git::board::Board`] they write through.
//!
//! The board is minimal where the areas it stands for aren't ported yet:
//!
//! - `change` writes the task's columns and publishes its `task` event, as `Tasks.change` does, without `Tasks`'
//!   checks, derived columns or the reactor's offer (TODO R2.3: `Tasks.change` in `huntaway-board`).
//! - `notice` is `Threads.notice`, a notice in the task's thread.
//! - `delete_project`, `delete_profile` refuse (TODO R2.1, R2.2: `Profiles.delete`, `Projects.delete`).
//! - `hold_project` and `record_fingerprint` are R7.14's `Relocation` and `Projects`; `stop_leftovers` does nothing, as
//!   `huntaway-git`'s default (TODO R2.3's `Leftovers`); `forget_checkpoints` is the checkpoints'.
//! - GitHub is gh's (R5.3, [`GitHub`]); the worktree lock is the area's own `KeyedLock` until the server has one for
//!   every area.

use std::sync::{Arc, OnceLock, Weak};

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
use huntaway_git::{Git, TaskBase, Worktrees};
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::keyed_lock::KeyedLock;
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::task::{self, TaskRow};

/// The board the git area writes through. See the module's documentation.
pub struct ServerBoard {
    db: Arc<Db>,
    threads: Arc<huntaway_threads::threads::Threads>,
    reads: crate::board::Board,
    checkpoints: OnceLock<Weak<Checkpoints>>,
    /// R7.14: what holds a project's folder during a setup, and records its fingerprint.
    relocation: OnceLock<Weak<Relocation>>,
    areas: OnceLock<Weak<huntaway_board::Areas>>,
}

impl ServerBoard {
    pub fn new(
        db: Arc<Db>,
        home: std::path::PathBuf,
        threads: Arc<huntaway_threads::threads::Threads>,
    ) -> ServerBoard {
        ServerBoard {
            threads,
            reads: crate::board::Board::new(db.clone(), Some(home)),
            db,
            checkpoints: OnceLock::new(),
            relocation: OnceLock::new(),
            areas: OnceLock::new(),
        }
    }
}

impl Board for ServerBoard {
    fn change(&self, id: &str, columns: &TaskColumns) -> Result<TaskRow, TaskNotFound> {
        let not_found = || TaskNotFound { id: id.to_owned() };
        let row = self
            .db
            .tx(|tx| -> huntaway_store::Result<Option<TaskRow>> {
                let Some(mut row) = task::get(tx, id)? else {
                    return Ok(None);
                };
                columns.apply(&mut row);
                row.updated_at = now_timestamp();
                task::update(tx, &row)?;
                Ok(Some(row))
            })
            .map_err(|e| {
                tracing::error!(module = "tasks", "task={id} writing its columns: {e}");
                not_found()
            })?
            .ok_or_else(not_found)?;
        match self.reads.tasks_get(id) {
            Ok(wire) => match serde_json::to_value(wire) {
                Ok(v) => self.db.events().emit("task", [("task".to_owned(), v)]),
                Err(e) => tracing::error!(module = "tasks", "task={id} encoding its event: {e}"),
            },
            Err(e) => tracing::error!(
                module = "tasks",
                "task={id} reading it for its event: {e:?}"
            ),
        }
        Ok(row)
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
            if let Some(areas) = self.areas.get().and_then(Weak::upgrade) {
                areas.projects_record_fingerprint(project).await;
            }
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

    fn forget_checkpoints<'a>(&'a self, task: &'a str, repo: &'a str) -> BoxFut<'a, ()> {
        Box::pin(async move {
            if let Some(c) = self.checkpoints.get().and_then(Weak::upgrade) {
                c.forget(task, repo).await;
            }
        })
    }

    fn delete_project(&self, id: &str) -> Result<(), DeleteRefused> {
        // TODO R2.2: `Projects.delete`.
        Err(DeleteRefused::Conflict {
            reason: "in_use".into(),
            detail: format!("deleting project {id} isn't on the Rust host yet"),
        })
    }

    fn delete_profile(&self, id: &str) -> Result<(), DeleteRefused> {
        // TODO R2.1: `Profiles.delete`.
        Err(DeleteRefused::Conflict {
            reason: "in_use".into(),
            detail: format!("deleting profile {id} isn't on the Rust host yet"),
        })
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
}

impl GitArea {
    pub fn new(
        config: &ServerConfig,
        db: Arc<Db>,
        threads: Arc<huntaway_threads::threads::Threads>,
        areas: Arc<huntaway_board::Areas>,
    ) -> GitArea {
        let home = config.home.to_string_lossy().into_owned();
        let board = Arc::new(ServerBoard::new(db.clone(), config.home.clone(), threads));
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
        let _ = board.areas.set(Arc::downgrade(&areas));
        let fanout = Arc::new(huntaway_git::fanout::Fanout::new(
            github.gh.clone(),
            base.clone(),
            worktrees.clone(),
            areas,
        ));
        GitArea {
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
        }
    }
}

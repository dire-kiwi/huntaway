//! A task's worktree (apps/server/src/git/Worktrees.ts; docs/plan/06-server.md, Git; inventory 04, sections 2.2,
//! 2.4–2.6): setting it up, tearing it down and removing it once merged, one at a time per task under its worktree lock
//! (`LockKey::Worktree`, not the task's: a setup script may run 30 minutes, and each write meanwhile takes the task's
//! briefly through `Board::change`). The order is project, worktree, task, run.

use std::path::Path;
use std::sync::{Arc, Mutex};

use huntaway_platform::changes::Actor;
use huntaway_platform::keyed_lock::{KeyedLock, LockKey};
use huntaway_store::rows::json::{StartFrom, Status, TaskKind, WorktreeState};
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::task::TaskRow;

use crate::board::{Board, DeleteRefused, Reads, TaskColumns, TaskNotFound, TeardownHook};
use crate::git::{Git, real};
use crate::github_access::{BoxFut, GitHubAccess};
use crate::paths::{expand_home, truncate};
use crate::task_base::TaskBase;
use crate::wire::MergedWorktreeResult;
use crate::worktree::changes::start_ref;
use crate::worktree::failed::{WorktreeFailed, fail};
use crate::worktree::files::{Bring, bring_in, report_event};
use crate::worktree::folder::folder_name;
use crate::worktree::remove::{no_strays, removable_by_hand, uncommitted};
use crate::worktree::scripts::{SCRIPT_LIMIT, run_script, script_env};
use crate::worktree::start::{Picked, set_merge_base};
use crate::worktree::upstream::{NoteLevel, Start};

/// Why a worktree operation didn't happen.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorktreeError {
    #[error(transparent)]
    Failed(#[from] WorktreeFailed),
    #[error(transparent)]
    TaskNotFound(#[from] TaskNotFound),
    /// Asked by hand (`idle`), while an agent works in the worktree: its task's own, or a reviewer's.
    #[error(
        "an agent is working in the worktree (the task's, a reviewer's or its set's lead's); wait for it to finish or stop it"
    )]
    AgentInWorktree,
}

/// What `remove_if_merged` did with a done task's worktree: removed (its work is merged into `into`), or kept and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
    Removed { into: String },
    Kept { why: String },
}

fn kept(why: impl Into<String>) -> Removal {
    Removal::Kept { why: why.into() }
}

fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

fn is_dir(path: &str) -> bool {
    Path::new(path).is_dir()
}

pub struct Worktrees {
    pub git: Git,
    pub gh: Arc<dyn GitHubAccess>,
    pub base: Arc<TaskBase>,
    pub reads: Reads,
    pub board: Arc<dyn Board>,
    pub locks: KeyedLock,
    /// The home `~` in a project's folders stands for.
    pub home: String,
    /// 6.1: what areas below this one end in a worktree before it goes (`before_teardown`).
    teardown_hooks: Mutex<Vec<TeardownHook>>,
}

impl Worktrees {
    pub fn new(base: Arc<TaskBase>, locks: KeyedLock) -> Arc<Worktrees> {
        Arc::new(Worktrees {
            git: base.git.clone(),
            gh: base.gh.clone(),
            reads: base.reads.clone(),
            board: base.board.clone(),
            home: base.home.clone(),
            base,
            locks,
            teardown_hooks: Mutex::new(Vec::new()),
        })
    }

    fn home(&self, path: &str) -> String {
        expand_home(path, &self.home)
    }

    fn note(&self, task: &str, level: NoteLevel, text: &str, detail: Option<&str>) {
        self.board.notice(task, level.level(), text, detail);
    }

    async fn write(&self, task: &str, columns: TaskColumns) -> Result<TaskRow, TaskNotFound> {
        self.board.change(task, columns, Actor::Board).await
    }

    /// 6.1: what runs in a worktree that is about to go, before its teardown script (`Terminals` ends the task's
    /// terminals, which would be left in a deleted folder).
    pub fn before_teardown(&self, hook: TeardownHook) {
        self.teardown_hooks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(hook);
    }

    /// Hold the task's worktree lock around `work`: what 4.8's restack takes too.
    pub async fn with_lock<F: std::future::Future>(&self, task: &str, work: F) -> F::Output {
        self.locks
            .with_lock(LockKey::Worktree(task.to_owned()), work)
            .await
    }

    fn load(&self, id: &str) -> Result<(TaskRow, ProjectRow), WorktreeError> {
        let task = self
            .reads
            .task(id)
            .ok_or_else(|| TaskNotFound { id: id.to_owned() })?;
        let Some(project_id) = &task.project_id else {
            return Err(WorktreeFailed::new("task has no project").into());
        };
        let Some(project) = self.reads.project(project_id) else {
            return Err(WorktreeFailed::new("project not found").into());
        };
        Ok((task, project))
    }

    /// Whether an agent works in the task's worktree: its own, one of its reviewers', whose threads run there too, or
    /// (for a set's task, HE-118) its lead's, whose run was given it.
    pub fn agent_in_worktree(&self, id: &str) -> bool {
        let task = self.reads.task(id);
        if task.as_ref().is_some_and(|t| t.running) {
            return true;
        }
        if self.reads.review_threads(id).iter().any(|r| r.running) {
            return true;
        }
        task.is_some_and(|t| t.lead_id.is_some()) && self.reads.held_by(id).is_some()
    }

    // ---- setup ----

    /// Record that a task's worktree couldn't be set up, returning the error.
    async fn setup_failed(&self, id: &str, e: WorktreeFailed) -> WorktreeFailed {
        let columns = TaskColumns {
            worktree_state: Some(WorktreeState::Error),
            worktree_error: Some(Some(e.reason.clone())),
            ..Default::default()
        };
        if self.write(id, columns).await.is_err() {
            tracing::warn!(
                module = "git",
                "task {id}: couldn't record the failed worktree setup: it's gone"
            );
        }
        self.note(
            id,
            NoteLevel::Error,
            "Worktree setup failed",
            Some(&e.reason),
        );
        e
    }

    /// `setup`, for a task whose worktree the setups of `inside` (outermost first) need first: a task's for one
    /// stacked on it. One of those can't need its own (it would wait for its own lock), which the start checks should
    /// prevent.
    fn setup_within(
        self: &Arc<Self>,
        id: String,
        inside: Vec<String>,
    ) -> BoxFut<'static, Result<TaskRow, WorktreeError>> {
        let this = self.clone();
        Box::pin(async move {
            if inside.contains(&id) {
                return Err(WorktreeFailed::new(
                    "its worktree can't be set up: the tasks it starts from start from it",
                )
                .into());
            }
            // 6.11: not from the repository folder the project is moving from, and the folder stays put until the
            // worktree is stored.
            let project = this.reads.task(&id).and_then(|t| t.project_id);
            let _hold = match &project {
                Some(p) => Some(this.board.hold_project(p).await),
                None => None,
            };
            let _lock = this.locks.lock(LockKey::Worktree(id.clone())).await;
            let mut inner = inside;
            inner.push(id.clone());
            this.setup_locked(&id, inner).await
        })
    }

    /// `setup` while holding the task's worktree lock: whatever another setup did before is seen here.
    async fn setup_locked(
        self: &Arc<Self>,
        id: &str,
        inside: Vec<String>,
    ) -> Result<TaskRow, WorktreeError> {
        let g = &self.git;
        let (task, project) = self.load(id)?;
        if task.worktree_state == WorktreeState::Ready
            && let Some(p) = &task.worktree_path
            && exists(p)
        {
            return Ok(task);
        }
        let dir = self.home(&project.repo_path);
        if !g.is_repo(&dir).await {
            return Err(WorktreeFailed::new(format!(
                "{} is not a git repository",
                project.repo_path
            ))
            .into());
        }
        // 6.11: it may have become one since the board last looked, or have its first commits.
        self.board.record_fingerprint(&project.id).await;
        let root = self.home(&project.worktrees_root);
        let _ = g.run(&dir, &["worktree", "prune"]).await;
        let key = project.key.to_lowercase();
        // HE-117: a set's task is made on the set's branch, picked free in all its repositories when the set was made.
        let planned: Option<String> = task
            .branch
            .clone()
            .or_else(|| task.set_branch.clone().filter(|s| !s.is_empty()));
        let mut name = folder_name(
            &project.key,
            &project.former_keys,
            planned.as_deref(),
            &task.title,
            task.number,
            task.set_branch.as_deref(),
        );
        // A task with no branch yet whose name is taken by a branch with no worktree here isn't given it: that's
        // another task's (a project deleted with its branches kept, then added again with its numbers starting over,
        // or another profile's project with the same key), with its commits. Its own from a setup cut short has its
        // worktree.
        if planned.is_none() {
            let first = name.clone();
            let mut n = 2;
            while has_branch(g, &dir, &format!("ia/{key}-{name}")).await?
                && !exists(&format!("{root}/{name}"))
            {
                name = format!("{first}-{n}");
                n += 1;
            }
        }
        let branch = planned.unwrap_or_else(|| format!("ia/{key}-{name}"));
        let wt = format!("{root}/{name}");
        let branch_exists = has_branch(g, &dir, &branch).await?;
        self.write(
            id,
            TaskColumns {
                worktree_state: Some(WorktreeState::SettingUp),
                worktree_error: Some(None),
                ..Default::default()
            },
        )
        .await?;
        // What it was asked to start from counts until its branch exists: that's where it started. Its base branch is
        // saved with the branch (see below), but one made before that was (a setup cut short) is worked out again.
        let fresh = !branch_exists && !exists(&wt);
        let mut picked: Option<Picked> = None;
        if let Some(sf) = &task.start_from
            && (fresh || (task.branch.is_none() && task.base_branch.is_none()))
        {
            let this = self.clone();
            let within = inside.clone();
            let set_up = move |other: TaskRow| -> BoxFut<'static, Result<TaskRow, WorktreeFailed>> {
                let run = this.setup_within(other.id, within.clone());
                Box::pin(async move {
                    run.await.map_err(|e| match e {
                        WorktreeError::Failed(f) => f,
                        WorktreeError::TaskNotFound(_) => {
                            WorktreeFailed::new("the task this one starts from was deleted")
                        }
                        WorktreeError::AgentInWorktree => WorktreeFailed::new(e.to_string()),
                    })
                })
            };
            match self.base.pick_start(&task, &project, sf, &set_up).await {
                Ok(p) => picked = Some(p),
                Err(e) => return Err(self.setup_failed(id, e).await.into()),
            }
        }
        match self
            .make(
                &task,
                &project,
                &dir,
                &root,
                &wt,
                &branch,
                branch_exists,
                picked.as_ref(),
            )
            .await
        {
            Ok(base_branch) => Ok(self
                .write(
                    id,
                    TaskColumns {
                        worktree_state: Some(WorktreeState::Ready),
                        worktree_path: Some(Some(wt)),
                        branch: Some(Some(branch)),
                        base_branch: Some(Some(base_branch)),
                        ..Default::default()
                    },
                )
                .await?),
            Err(WorktreeError::Failed(e)) => Err(self.setup_failed(id, e).await.into()),
            Err(e) => Err(e),
        }
    }

    /// The worktree made, its files brought in and its setup script run: its base branch.
    #[allow(clippy::too_many_arguments)]
    async fn make(
        &self,
        task: &TaskRow,
        project: &ProjectRow,
        dir: &str,
        root: &str,
        wt: &str,
        branch: &str,
        branch_exists: bool,
        picked: Option<&Picked>,
    ) -> Result<String, WorktreeError> {
        let g = &self.git;
        let id = task.id.as_str();
        let given = picked
            .and_then(|p| p.base.clone())
            .or_else(|| task.base_branch.clone());
        let base_branch = match &given {
            Some(b) => b.clone(),
            None => match project.base_branch.as_deref() {
                Some(b) if !b.is_empty() => b.to_owned(),
                _ => g.current_branch(dir).await.unwrap_or_else(|| "HEAD".into()),
            },
        };
        std::fs::create_dir_all(root)
            .map_err(|e| WorktreeFailed::new(format!("creating {root}: {e}")))?;
        let mut from = base_branch.clone();
        // A folder there already is the task's worktree from before (a setup that didn't finish, say); anything else
        // is in the way, not something to take over and later remove. That includes another task's worktree of the
        // repository: one of another project on it with the same number and title, when their worktrees share a
        // folder.
        if exists(wt) {
            if !g.is_worktree_of(dir, wt).await {
                return Err(WorktreeFailed::new(format!(
                    "{wt} is in the way: it isn't a worktree of {dir}"
                ))
                .into());
            }
            let at = g.checked_out_in(dir, &format!("refs/heads/{branch}")).await;
            let ours = at.is_some_and(|a| real(&a) == real(wt))
                || task
                    .worktree_path
                    .as_deref()
                    .is_some_and(|p| real(p) == real(wt));
            if !ours {
                return Err(WorktreeFailed::new(format!(
                    "{wt} is in the way: it's a worktree of {dir} on another branch than {branch}"
                ))
                .into());
            }
        } else if branch_exists {
            g.ok(dir, &["worktree", "add", wt, branch])
                .await
                .map_err(WorktreeFailed::from)?;
        } else {
            for (level, text) in picked.map(|p| p.notes.as_slice()).unwrap_or_default() {
                self.note(id, *level, text, None);
            }
            let start = match picked.and_then(|p| p.commit.clone()) {
                Some((rev, from)) => Start {
                    rev,
                    from,
                    notes: vec![],
                },
                None => {
                    let account = self.base.account(task);
                    self.base
                        .start_point(dir, &base_branch, account.as_deref())
                        .await
                }
            };
            for (level, text, detail) in &start.notes {
                self.note(id, *level, text, detail.as_deref());
            }
            // Not tracking the branch it starts from (git would for a remote-tracking one).
            g.ok(
                dir,
                &[
                    "worktree",
                    "add",
                    "--no-track",
                    "-b",
                    branch,
                    wt,
                    &start.rev,
                ],
            )
            .await
            .map_err(WorktreeFailed::from)?;
            from = start.from;
            if task.start_from.is_some() {
                g.ok(
                    dir,
                    &[
                        "update-ref",
                        &start_ref(id),
                        &format!("refs/heads/{branch}"),
                    ],
                )
                .await
                .map_err(WorktreeFailed::from)?;
            }
        }
        // Saved as soon as git has them, so a setup script that fails (or a restart meanwhile) doesn't lose where the
        // branch started: setting up again keeps it, and so do the task's checks, which only let what it starts from
        // change before there's a branch.
        self.write(
            id,
            TaskColumns {
                worktree_path: Some(Some(wt.to_owned())),
                branch: Some(Some(branch.to_owned())),
                base_branch: Some(Some(base_branch.clone())),
                ..Default::default()
            },
        )
        .await?;
        self.note(
            id,
            NoteLevel::Info,
            &format!("Worktree ready at {wt} on branch {branch} (from {from})"),
            None,
        );
        // Its pull request goes to another task's branch (see `task_base`): `gh pr create` reads it from there.
        if !branch_exists && given.is_some() {
            set_merge_base(
                g,
                dir,
                branch,
                Some(&base_branch),
                project.base_branch.as_deref(),
            )
            .await;
        }
        // Before the setup script, which can rely on them. Nothing already there is overwritten, so a setup that
        // didn't finish can do it again.
        let bring = Bring {
            repo_path: dir,
            worktrees_root: root,
            copy_files: &project.copy_files,
            link_folders: &project.link_folders,
        };
        match bring_in(g, &bring, wt).await {
            Err(e) => self.note(
                id,
                NoteLevel::Warn,
                "Couldn't copy or link the project's files into the worktree",
                Some(&e.reason),
            ),
            Ok(report) => {
                if let Some((warn, text, detail)) = report_event(&report) {
                    let level = if warn {
                        NoteLevel::Warn
                    } else {
                        NoteLevel::Info
                    };
                    self.note(id, level, &text, Some(&detail));
                }
            }
        }
        if !project.setup_script.trim().is_empty() {
            self.note(id, NoteLevel::Info, "Running setup script…", None);
            let env = script_env(project, &task.id, task.number, wt, branch);
            let log =
                run_script(g.agent_env(), &project.setup_script, wt, &env, SCRIPT_LIMIT).await?;
            self.note(
                id,
                NoteLevel::Info,
                "Setup script finished",
                Some(&truncate(&log, 20000)),
            );
        }
        Ok(base_branch)
    }

    /// Set up the task's worktree (nothing if it's ready and there): branch it from where it starts, copy and link the
    /// project's ignored files, run its setup script. One at a time per task; it carries on to its end if the caller
    /// goes (a stopped launch), as the old one did: one cut short half way would leave git's worktree half made. A
    /// failure is recorded on the task (`worktree_state` `error`) and in its thread. `idle`: asked by hand, refused
    /// while an agent works in the worktree.
    pub async fn setup(self: &Arc<Self>, id: &str, idle: bool) -> Result<TaskRow, WorktreeError> {
        // Reviewers work in the worktree too.
        if idle && self.agent_in_worktree(id) {
            return Err(WorktreeError::AgentInWorktree);
        }
        let run = self.setup_within(id.to_owned(), Vec::new());
        match tokio::spawn(run).await {
            Ok(r) => r,
            Err(e) => Err(WorktreeFailed::new(format!("the worktree setup stopped: {e}")).into()),
        }
    }

    // ---- teardown ----

    /// `teardown` while holding the task's worktree lock.
    async fn teardown_locked(
        &self,
        id: &str,
        force: bool,
        delete_branch: bool,
    ) -> Result<TaskRow, WorktreeError> {
        let g = &self.git;
        let (task, project) = self.load(id)?;
        let dir = self.home(&project.repo_path);
        let Some(wt) = task.worktree_path.clone() else {
            return Err(WorktreeFailed::new("task has no worktree").into());
        };
        let branch = task.branch.clone().unwrap_or_default();
        // The tasks stacked on it keep where they took its branch up to before it's gone.
        self.base.keep_starts(id).await;
        let wt_ref = wt.as_str();
        let check_uncommitted = move || async move {
            uncommitted(g, wt_ref, false)
                .await
                .map_err(|e| e.within("checking the worktree for uncommitted changes"))
        };
        if exists(&wt) {
            if !force {
                let status = check_uncommitted().await?;
                if !status.is_empty() {
                    return Err(WorktreeFailed::new(format!(
                        "worktree has uncommitted changes:\n{}",
                        truncate(status.trim(), 2000)
                    ))
                    .into());
                }
                no_strays(g, &wt).await?;
            }
            self.write(
                id,
                TaskColumns {
                    worktree_state: Some(WorktreeState::TearingDown),
                    ..Default::default()
                },
            )
            .await?;
            // 6.1: its terminals are killed here (`Terminals.killAll`, registered), as they'd be left in a deleted
            // folder.
            let hooks = self
                .teardown_hooks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            for hook in hooks {
                hook(id.to_owned()).await;
            }
            // And the test servers its agents started from it, which would run on with their build gone.
            if let Err(e) = self.board.stop_leftovers(&task, &wt).await {
                self.note(
                    id,
                    NoteLevel::Warn,
                    "Couldn't stop what the task left running",
                    Some(&e),
                );
            }
            let keep = async |e: WorktreeFailed| -> WorktreeError {
                let _ = self
                    .write(
                        id,
                        TaskColumns {
                            worktree_state: Some(WorktreeState::Ready),
                            ..Default::default()
                        },
                    )
                    .await;
                e.into()
            };
            if !project.teardown_script.trim().is_empty() {
                let env = script_env(&project, &task.id, task.number, &wt, &branch);
                match run_script(
                    g.agent_env(),
                    &project.teardown_script,
                    &wt,
                    &env,
                    SCRIPT_LIMIT,
                )
                .await
                {
                    Ok(log) => self.note(
                        id,
                        NoteLevel::Info,
                        "Teardown script finished",
                        Some(&truncate(&log, 20000)),
                    ),
                    Err(e) if force => self.note(
                        id,
                        NoteLevel::Warn,
                        "Teardown script failed (continuing)",
                        Some(&e.reason),
                    ),
                    Err(e) => return Err(keep(e).await),
                }
            }
            if force {
                let o = g
                    .run(&dir, &["worktree", "remove", "--force", &wt])
                    .await
                    .map_err(WorktreeFailed::from)?;
                if !o.ok && exists(&wt) {
                    if removable_by_hand(g, &self.home(&project.worktrees_root), &dir, &wt).await {
                        let _ = std::fs::remove_dir_all(&wt);
                    } else {
                        let text = format!(
                            "Left {wt} in place: git won't remove it as a worktree ({}) and it isn't in the project's worktrees folder",
                            o.stderr.trim()
                        );
                        self.note(id, NoteLevel::Warn, &text, None);
                    }
                }
            } else {
                // What the teardown script left would be lost too, so it's checked again, and git's own check (without
                // --force) has the last word.
                let removed = async {
                    let left = check_uncommitted().await?;
                    if !left.is_empty() {
                        return fail(format!(
                            "the teardown script left uncommitted changes:\n{}",
                            truncate(&left, 2000)
                        ));
                    }
                    no_strays(g, &wt).await?;
                    let o = g.run(&dir, &["worktree", "remove", &wt]).await?;
                    if !o.ok && exists(&wt) {
                        return fail(format!("git worktree remove failed: {}", o.stderr.trim()));
                    }
                    Ok(())
                };
                if let Err(e) = removed.await {
                    return Err(keep(e).await);
                }
            }
        }
        let _ = g.run(&dir, &["worktree", "prune"]).await;
        // Its checkpoints are of files that are gone now, and the next run takes a new baseline. Not before: a
        // teardown that keeps the worktree keeps them too.
        self.board.forget_checkpoints(id, &dir).await;
        let mut columns = TaskColumns {
            worktree_state: Some(WorktreeState::None),
            worktree_path: Some(None),
            worktree_error: Some(None),
            ..Default::default()
        };
        if delete_branch && !branch.is_empty() {
            match g.run(&dir, &["branch", "-D", &branch]).await {
                Ok(o) if o.ok => {
                    columns.branch = Some(None);
                    self.note(
                        id,
                        NoteLevel::Info,
                        &format!("Deleted branch {branch}"),
                        None,
                    );
                }
                o => {
                    let stderr = o
                        .map(|o| o.stderr)
                        .unwrap_or_else(|_| "git could not run".into());
                    self.note(
                        id,
                        NoteLevel::Warn,
                        &format!("Could not delete branch {branch}"),
                        Some(&stderr),
                    );
                }
            }
        }
        self.note(id, NoteLevel::Info, "Worktree removed", None);
        Ok(self.write(id, columns).await?)
    }

    /// Run the teardown script and remove the worktree, keeping the branch unless `delete_branch`. Refuses, unless
    /// `force`, when anything in it isn't committed or its HEAD has commits on no branch, and again after the script;
    /// git's own check has the last word. Forced, a folder git won't remove goes by hand only inside the project's
    /// worktrees folder. `idle`: asked by hand, refused while an agent works in the worktree.
    pub async fn teardown(
        &self,
        id: &str,
        idle: bool,
        force: bool,
        delete_branch: bool,
    ) -> Result<TaskRow, WorktreeError> {
        if idle && self.agent_in_worktree(id) {
            return Err(WorktreeError::AgentInWorktree);
        }
        self.with_lock(id, self.teardown_locked(id, force, delete_branch))
            .await
    }

    // ---- removing merged worktrees ----

    /// Where `head` (the HEAD of a task's worktree `wt`) has been merged: `into`, its upstream (fetched first with
    /// `fetch`), or the base of `branch`'s merged pull request (squashed or rebased) whose head it is, read as
    /// `account` (not at all when gh can't be asked, rather than as another account).
    #[allow(clippy::too_many_arguments)]
    async fn merged_into(
        &self,
        dir: &str,
        wt: &str,
        into: &str,
        branch: Option<&str>,
        head: &str,
        fetch: bool,
        account: Option<&str>,
    ) -> Option<String> {
        let g = &self.git;
        if g.is_ancestor(dir, head, &format!("refs/heads/{into}"))
            .await
        {
            return Some(into.to_owned());
        }
        if let Some(up) = self.base.upstream(dir, into).await {
            if fetch {
                let _ = self.base.fetch(dir, &up, account).await;
            }
            if g.is_ancestor(dir, head, &up.tracking).await {
                return Some(up.name());
            }
        }
        let branch = branch?;
        let pr = self
            .gh
            .pull_request(wt, account, branch, None)
            .await
            .ok()
            .flatten()?;
        (pr.state == "MERGED" && pr.head_ref_oid == head)
            .then(|| format!("{} ({})", pr.base_ref_name, pr.url))
    }

    async fn remove_if_merged_locked(
        &self,
        id: &str,
        fetch: bool,
    ) -> Result<Removal, WorktreeError> {
        let (task, project) = self.load(id)?;
        if task.kind != TaskKind::Task || task.status != Status::Done {
            return Ok(kept("it isn't done"));
        }
        let wt = match (&task.worktree_path, task.worktree_state) {
            (Some(wt), WorktreeState::Ready) if is_dir(wt) => wt.clone(),
            _ => return Ok(kept("it has no worktree")),
        };
        if task.running || self.agent_in_worktree(id) {
            return Ok(kept("an agent is working in it"));
        }
        let dir = self.home(&project.repo_path);
        let Some(into) = self.base.task_base(&task, Some(&project)) else {
            return Ok(kept("it has no base branch to be merged into"));
        };
        let status = uncommitted(&self.git, &wt, false).await?;
        if !status.is_empty() {
            let n = status.split('\n').count();
            return Ok(kept(format!(
                "it has {n} uncommitted or untracked file{}",
                if n == 1 { "" } else { "s" }
            )));
        }
        let head = self
            .git
            .ok(&wt, &["rev-parse", "--verify", "HEAD"])
            .await
            .map_err(WorktreeFailed::from)?
            .trim()
            .to_owned();
        let account = self.base.account(&task);
        let account = account.as_deref();
        let mut found = self
            .merged_into(
                &dir,
                &wt,
                &into,
                task.branch.as_deref(),
                &head,
                fetch,
                account,
            )
            .await;
        // One stacked on another task's branch may have gone into the project's base branch with it, or after it (its
        // pull request retargeted there); its own pull request was asked about already.
        let stacked = matches!(
            task.start_from,
            Some(StartFrom::Task { .. } | StartFrom::PullRequest { .. })
        );
        if found.is_none()
            && stacked
            && let Some(main) = project.base_branch.as_deref()
            && !main.is_empty()
            && main != into
        {
            found = self
                .merged_into(&dir, &wt, main, None, &head, fetch, account)
                .await;
        }
        let Some(found) = found else {
            return Ok(kept(format!("its work isn't merged into {into}")));
        };
        // Started meanwhile (fetching takes a while)?
        if self.agent_in_worktree(id) {
            return Ok(kept("an agent is working in it"));
        }
        let what = match &task.branch {
            Some(b) => format!("The task and branch {b} are"),
            None => "The task is".to_owned(),
        };
        self.note(
            id,
            NoteLevel::Info,
            &format!(
                "Removing the worktree: its work is merged into {found} and nothing in it is uncommitted. {what} kept; the worktree is set up again if the agent runs again."
            ),
            None,
        );
        // Not forced, so teardown checks again just before removing it.
        self.teardown_locked(id, false, false).await?;
        Ok(Removal::Removed { into: found })
    }

    /// Remove a done task's worktree if its work is merged (its HEAD is in its base branch, here or upstream, or is the
    /// head of its merged pull request) and nothing in it would be lost. The task and its branch are kept. With
    /// `fetch`, the base branch's upstream is fetched first.
    pub async fn remove_if_merged(&self, id: &str, fetch: bool) -> Result<Removal, WorktreeError> {
        self.with_lock(id, self.remove_if_merged_locked(id, fetch))
            .await
    }

    /// `remove_if_merged` for each of the project's done tasks with a worktree, by number, each base fetched once
    /// first. None when the project isn't there.
    pub async fn remove_merged(&self, project_id: &str) -> Option<Vec<MergedWorktreeResult>> {
        let project = self.reads.project(project_id)?;
        let dir = self.home(&project.repo_path);
        let mut done: Vec<TaskRow> = self
            .reads
            .project_tasks(project_id)
            .into_iter()
            .filter(|t| {
                t.kind == TaskKind::Task
                    && t.status == Status::Done
                    && t.worktree_state == WorktreeState::Ready
            })
            .collect();
        done.sort_by_key(|t| t.number);
        let mut bases: Vec<String> = done
            .iter()
            .filter_map(|t| self.base.task_base(t, Some(&project)))
            .collect();
        bases.sort();
        bases.dedup();
        let own = project
            .github_account
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let account = if !own.is_empty() {
            Some(own)
        } else {
            self.reads
                .profile(&project.profile_id)
                .and_then(|p| p.github_account)
                .map(|a| a.trim().to_owned())
        };
        let account = account.filter(|a| !a.is_empty());
        for b in &bases {
            if let Err(e) = self.base.fetch_base(&dir, b, account.as_deref()).await {
                tracing::warn!(
                    module = "git",
                    "project {project_id}: couldn't fetch {b}'s upstream: {}",
                    e.reason
                );
            }
        }
        let mut results = Vec::new();
        for t in done {
            let (removed, detail) = match self.remove_if_merged(&t.id, false).await {
                Err(WorktreeError::TaskNotFound(_)) => (false, "the task was deleted".to_owned()),
                Err(e) => (false, e.to_string()),
                Ok(Removal::Removed { into }) => (true, format!("merged into {into}")),
                Ok(Removal::Kept { why }) => (false, why),
            };
            results.push(MergedWorktreeResult {
                task_id: t.id,
                number: t.number,
                title: t.title,
                removed,
                detail,
            });
        }
        Some(results)
    }

    // ---- deletion and recovery ----

    /// Before a task is deleted (its runs stopped): its worktree, as it is once a setup under way is done, is torn
    /// down forced (its branch deleted with `delete_branch`), the tasks stacked on it keep going where it went, and
    /// its start ref goes. Failures are logged: the deletion goes on.
    pub async fn for_deletion(&self, task: &TaskRow, delete_branch: bool) {
        // Read again once a setup under way is done: it may have made the worktree since.
        self.with_lock(&task.id, async {
            let now = self.reads.task(&task.id);
            if now.is_none_or(|t| t.worktree_path.is_none()) {
                return;
            }
            if let Err(e) = self.teardown_locked(&task.id, true, delete_branch).await {
                let why = match e {
                    WorktreeError::Failed(f) => f.reason,
                    _ => "the task is gone".to_owned(),
                };
                tracing::warn!(module = "git", "teardown during delete failed: {why}");
            }
        })
        .await;
        let now = self.reads.task(&task.id).unwrap_or_else(|| task.clone());
        // The tasks stacked on it keep going where it went.
        self.base.unstack(&now).await;
        if now.start_from.is_some()
            && let Some(project) = self.reads.project_of(&now)
        {
            self.base
                .forget_start(&self.home(&project.repo_path), &now.id)
                .await;
        }
    }

    /// Before `project` goes: its tasks' worktrees, forced, each once a setup under way is done; branches kept.
    async fn remove_project_worktrees(&self, project: &ProjectRow) {
        let dir = self.home(&project.repo_path);
        let mut removed = false;
        for t in self.reads.project_tasks(&project.id) {
            if t.start_from.is_some() {
                self.base.forget_start(&dir, &t.id).await;
            }
            // Read again once a setup under way is done: it may have made the worktree since, which would be left
            // behind with no project to show it.
            let wt = self
                .with_lock(&t.id, async {
                    self.reads.task(&t.id).and_then(|now| now.worktree_path)
                })
                .await;
            let Some(wt) = wt else { continue };
            removed = true;
            self.board.forget_checkpoints(&t.id, &dir).await;
            let _ = self
                .git
                .run(&dir, &["worktree", "remove", "--force", &wt])
                .await;
        }
        if removed {
            let _ = self.git.run(&dir, &["worktree", "prune"]).await;
        }
    }

    /// What goes before a project is deleted (refused while one of its agents runs): its tasks' worktrees, forced, each
    /// once a setup under way is done, their branches kept so no committed work is lost, and their start refs.
    pub async fn clear_project(&self, project_id: &str) -> Result<(), DeleteRefused> {
        let Some(project) = self.reads.project(project_id) else {
            return Err(DeleteRefused::NotFound(format!("project {project_id}")));
        };
        refuse_while_running(self.reads.running_in_project(project_id), |n| {
            format!(
                "{n} of the project's agents {} running; stop them first",
                if n == 1 { "is" } else { "are" }
            )
        })?;
        self.remove_project_worktrees(&project).await;
        Ok(())
    }

    /// What goes before a profile is deleted (refused while one of its agents runs): its projects' worktrees, as
    /// `clear_project`'s.
    pub async fn clear_profile(&self, profile_id: &str) -> Result<(), DeleteRefused> {
        // Refused before anything is removed, as `Profiles.delete` would refuse after.
        refuse_while_running(self.reads.running_in_profile(profile_id), |n| {
            format!(
                "{n} of the profile's agents {} running; stop them first",
                if n == 1 { "is" } else { "are" }
            )
        })?;
        for project in self.reads.projects(profile_id) {
            self.remove_project_worktrees(&project).await;
        }
        Ok(())
    }

    /// Delete a project (`Worktrees.deleteProject`): `clear_project`, then `Board::delete_project`. The server's
    /// `projects.delete` calls `clear_project` and then the board's own `projects_delete`, which is async.
    pub async fn delete_project(&self, project_id: &str) -> Result<(), DeleteRefused> {
        self.clear_project(project_id).await?;
        self.board.delete_project(project_id)
    }

    /// Delete a profile (`Worktrees.deleteProfile`): `clear_profile`, then `Board::delete_profile`.
    pub async fn delete_profile(&self, profile_id: &str) -> Result<(), DeleteRefused> {
        self.clear_profile(profile_id).await?;
        self.board.delete_profile(profile_id)
    }

    /// At startup: a worktree left `setting_up` by a server that stopped is marked failed (set up again by the next
    /// run or the button), one left `tearing_down` is `ready` if its folder is still there, else gone.
    pub async fn recover(&self) {
        for t in self.reads.worktrees_in_flux() {
            let columns = match t.worktree_state {
                WorktreeState::SettingUp => TaskColumns {
                    worktree_state: Some(WorktreeState::Error),
                    worktree_error: Some(Some(
                        "the server stopped while the worktree was being set up".into(),
                    )),
                    ..Default::default()
                },
                WorktreeState::TearingDown if t.worktree_path.as_deref().is_some_and(exists) => {
                    TaskColumns {
                        worktree_state: Some(WorktreeState::Ready),
                        ..Default::default()
                    }
                }
                WorktreeState::TearingDown => TaskColumns {
                    worktree_state: Some(WorktreeState::None),
                    worktree_path: Some(None),
                    worktree_error: Some(None),
                    ..Default::default()
                },
                _ => continue,
            };
            let _ = self.write(&t.id, columns).await;
        }
    }
}

/// `refuseWhileRunning` (profiles/checks.ts): `Conflict` `agent_running` while `running` agents run.
fn refuse_while_running(running: i64, detail: impl Fn(i64) -> String) -> Result<(), DeleteRefused> {
    if running > 0 {
        return Err(DeleteRefused::Conflict {
            reason: "agent_running".into(),
            detail: detail(running),
        });
    }
    Ok(())
}

/// Whether `dir`'s repository has branch `b`.
async fn has_branch(g: &Git, dir: &str, b: &str) -> Result<bool, WorktreeFailed> {
    g.run(
        dir,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{b}"),
        ],
    )
    .await
    .map(|o| o.ok)
    .map_err(WorktreeFailed::from)
}

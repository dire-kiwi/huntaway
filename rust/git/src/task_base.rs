//! Where a task's branch starts and what its own work is (apps/server/src/git/TaskBase.ts; docs/plan/06-server.md, Git;
//! inventory 04, sections 2.3 and 2.7): upstreams, start points, `start_from`, stacks, start refs, diffs. The bodies
//! are in [`crate::worktree`].

use std::path::Path;
use std::sync::{Arc, Mutex};

use huntaway_platform::changes::Actor;
use huntaway_store::rows::json::{StartFrom, TaskKind, WorktreeState};
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::task::TaskRow;

use crate::board::{Board, Level, Reads, TaskColumns, TaskNotFound, is_merged, is_scratch};
use crate::git::Git;
use crate::github_access::{BoxFut, GitHubAccess};
use crate::paths::{expand_home, lines};
use crate::wire::{Branch, DiffResult, MergeWork, Presence};
use crate::worktree::changes::{
    ChangesBase, WorkScope, branch_diff, changes_base, dir_diff, forget_start, keep_start,
    start_ref, work_scope,
};
use crate::worktree::failed::WorktreeFailed;
use crate::worktree::remote::{Github, github, push_remote, push_repo};
use crate::worktree::remove::uncommitted;
use crate::worktree::stacks::{stacked_base, task_base};
use crate::worktree::start::{PickDeps, Picked, SetUp, branches, pick_start, set_merge_base};
use crate::worktree::upstream::{
    Start, Upstream, compare_ref, fetch_base, fetch_upstream, start_point, upstream,
};

/// Trimmed, or None when blank.
fn non_blank(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Where a task's changes are, with the task and its project as they were read.
#[derive(Debug, Clone)]
pub struct ChangesDir {
    /// Its worktree once it's ready, else its project's repository.
    pub dir: String,
    pub task: TaskRow,
    pub project: ProjectRow,
}

/// For a test: runs as a diff starts reading a folder's changes, once.
pub type OnDiffRead = Box<dyn FnOnce() -> BoxFut<'static, ()> + Send>;

pub struct TaskBase {
    pub git: Git,
    pub gh: Arc<dyn GitHubAccess>,
    pub reads: Reads,
    pub board: Arc<dyn Board>,
    /// The home `~` in a project's folder stands for.
    pub home: String,
    /// The SSH config `ssh -G` reads to resolve a host alias (tests give `/dev/null`); None: the user's.
    pub ssh_config: Option<String>,
    on_diff_read: Mutex<Option<OnDiffRead>>,
}

impl TaskBase {
    pub fn new(
        git: Git,
        gh: Arc<dyn GitHubAccess>,
        reads: Reads,
        board: Arc<dyn Board>,
        home: impl Into<String>,
        ssh_config: Option<String>,
    ) -> TaskBase {
        TaskBase {
            git,
            gh,
            reads,
            board,
            home: home.into(),
            ssh_config,
            on_diff_read: Mutex::new(None),
        }
    }

    /// For a test: `hook` runs once, as the next diff starts reading a folder's changes.
    pub fn on_diff_read(&self, hook: OnDiffRead) {
        *self.on_diff_read.lock().unwrap_or_else(|e| e.into_inner()) = Some(hook);
    }

    /// The project's repository, `~` expanded.
    pub fn repo_of(&self, project: &ProjectRow) -> String {
        expand_home(&project.repo_path, &self.home)
    }

    fn ssh(&self) -> Option<&str> {
        self.ssh_config.as_deref()
    }

    /// The GitHub account a task's fetches and gh calls go as: its project's, else its profile's.
    pub fn account(&self, task: &TaskRow) -> Option<String> {
        let project = self.reads.project_of(task);
        if let Some(own) = non_blank(project.as_ref().and_then(|p| p.github_account.as_deref())) {
            return Some(own);
        }
        non_blank(
            self.reads
                .profile(&task.profile_id)
                .and_then(|p| p.github_account)
                .as_deref(),
        )
    }

    /// The branch base branch `base` follows in `repo` (its upstream, or the same name on `origin`), if any.
    pub async fn upstream(&self, repo: &str, base: &str) -> Option<Upstream> {
        upstream(&self.git, repo, base).await
    }

    /// Fetch an upstream (not one in the repository itself), as `account`, within a minute.
    pub async fn fetch(
        &self,
        repo: &str,
        up: &Upstream,
        account: Option<&str>,
    ) -> Result<(), WorktreeFailed> {
        fetch_upstream(&self.git, &*self.gh, repo, up, account).await
    }

    /// Fetch base branch `base`'s upstream: its name (`origin/main`), or None when it has none.
    pub async fn fetch_base(
        &self,
        repo: &str,
        base: &str,
        account: Option<&str>,
    ) -> Result<Option<String>, WorktreeFailed> {
        fetch_base(&self.git, &*self.gh, repo, base, account).await
    }

    /// Where a new branch from `base` starts: the newer of it and its upstream (fetched first), fast-forwarding it when
    /// it can.
    pub async fn start_point(&self, repo: &str, base: &str, account: Option<&str>) -> Start {
        start_point(&self.git, &*self.gh, repo, base, account).await
    }

    /// What a task branched from `base` is compared with, without fetching: `base` or its upstream as last fetched.
    pub async fn compare_ref(&self, repo: &str, base: &str) -> String {
        compare_ref(&self.git, repo, base).await
    }

    /// Where `task` starts from `sf` (the four kinds), as its worktree is first made. A task it's stacked on that has
    /// no branch yet is set up first with `set_up`.
    pub async fn pick_start(
        &self,
        task: &TaskRow,
        project: &ProjectRow,
        sf: &StartFrom,
        set_up: SetUp<'_>,
    ) -> Result<Picked, WorktreeFailed> {
        let account = self.account(task);
        let board = self.board.clone();
        let id = task.id.clone();
        let note = move |text: &str| board.notice(&id, Level::Info, text, None);
        let deps = PickDeps {
            git: &self.git,
            gh: &*self.gh,
            get: &self.reads,
            ssh_config: self.ssh(),
            account: account.as_deref(),
            note: &note,
            set_up,
        };
        pick_start(&deps, task, project, &self.repo_of(project), sf).await
    }

    /// The repository's branches, newest first, at most 200 (remote-only ones as `origin/x`).
    pub async fn branches(&self, repo: &str) -> Vec<Branch> {
        branches(&self.git, repo).await
    }

    /// Where a task branched from `base` opens its pull request, if that's on GitHub: the remote and `OWNER/REPO`.
    pub async fn github(&self, repo: &str, base: Option<&str>) -> Option<Github> {
        github(&self.git, self.ssh(), repo, base).await
    }

    /// The remote a task branched from `base` pushes to, and its push URL.
    pub async fn push_remote(&self, repo: &str, base: Option<&str>) -> Option<(String, String)> {
        push_remote(&self.git, repo, base).await
    }

    /// The host (an SSH alias resolved) and `OWNER/REPO` a task branched from `base` pushes to, on any host.
    pub async fn push_repo(&self, repo: &str, base: Option<&str>) -> Option<(String, String)> {
        push_repo(&self.git, self.ssh(), repo, base).await
    }

    /// The base branch a task's work goes to (the old `task_base`): the branch of the task it merges into while
    /// that's open, where that went once it's merged, the same for one it's stacked on, else its own base branch or
    /// its project's.
    pub fn task_base(&self, task: &TaskRow, project: Option<&ProjectRow>) -> Option<String> {
        task_base(
            &self.reads,
            task,
            project.and_then(|p| p.base_branch.as_deref()),
        )
    }

    /// The open task whose branch `task_base` has `task` go to, if it goes to another task's branch.
    pub fn stacked_base(&self, task: &TaskRow) -> Option<TaskRow> {
        stacked_base(&self.reads, task)
    }

    /// The branch whose remote decides where `task`'s pull request goes: its base, or past stacked tasks not pushed
    /// yet.
    pub async fn remote_base(&self, task: &TaskRow, project: &ProjectRow) -> Option<String> {
        let dir = self.repo_of(project);
        let mut t = task.clone();
        for _ in 0..16 {
            let base = self.task_base(&t, Some(project));
            let on = self.stacked_base(&t);
            let (Some(base), Some(on)) = (base.clone(), on) else {
                return base;
            };
            let own = self
                .git
                .run(&dir, &["config", &format!("branch.{base}.remote")])
                .await
                .map(|o| !o.stdout.trim().is_empty())
                .unwrap_or(false);
            if own {
                return Some(base);
            }
            t = on;
        }
        None
    }

    /// The tasks of `task`'s project that are stacked on it (`start_from` it).
    fn stacked_on(&self, task: &TaskRow) -> Vec<TaskRow> {
        match &task.project_id {
            None => Vec::new(),
            Some(p) => self
                .reads
                .project_tasks(p)
                .into_iter()
                .filter(|t| matches!(&t.start_from, Some(StartFrom::Task { task_id }) if *task_id == task.id))
                .collect(),
        }
    }

    /// Move the start refs of `task` and of the tasks stacked on it on to as much of the branch each is stacked on as
    /// it has taken in (only forward). Called as a run ends, when a task is done, before a teardown, on restack.
    pub async fn keep_starts(&self, id: &str) {
        let Some(task) = self.reads.task(id) else {
            return;
        };
        let mut all = self.stacked_on(&task);
        all.push(task);
        for t in all {
            let Some(branch) = t.branch.as_deref().filter(|b| !b.is_empty()) else {
                continue;
            };
            if t.start_from.is_none() {
                continue;
            }
            let Some(project) = self.reads.project_of(&t) else {
                continue;
            };
            keep_start(
                &self.git,
                &self.repo_of(&project),
                &t,
                &format!("refs/heads/{branch}"),
            )
            .await;
        }
    }

    /// Before merged task `gone` is deleted: the tasks stacked on it keep going where it went: onto the open task it
    /// was itself stacked on, or from the commit where their own work starts. Nothing for one that isn't merged.
    pub async fn unstack(&self, gone: &TaskRow) {
        if !is_merged(gone) {
            return;
        }
        self.keep_starts(&gone.id).await;
        let stacked = self.stacked_on(gone);
        let heir = self.stacked_base(gone);
        let gone_key = self.reads.key(gone);
        for t in stacked {
            let project = self.reads.project_of(&t);
            let base = self.task_base(&t, project.as_ref());
            let (columns, text) = match &heir {
                Some(heir) => (
                    TaskColumns {
                        start_from: Some(Some(StartFrom::Task {
                            task_id: heir.id.clone(),
                        })),
                        base_branch: Some(if t.branch.is_some() {
                            base.clone()
                        } else {
                            None
                        }),
                        ..Default::default()
                    },
                    format!(
                        "{gone_key}, which this task landed after, was deleted: it's merged into {}, so this task lands after that now",
                        self.reads.key(heir)
                    ),
                ),
                None => {
                    let kept = match (&project, &t.branch) {
                        (Some(p), Some(_)) => {
                            self.git.commit(&self.repo_of(p), &start_ref(&t.id)).await
                        }
                        _ => None,
                    };
                    let from = if t.branch.is_some() {
                        match kept {
                            Some(commit) => Some(StartFrom::Commit { commit }),
                            None => t.start_from.clone(),
                        }
                    } else {
                        None
                    };
                    (
                        TaskColumns {
                            base_branch: Some(base.clone()),
                            start_from: Some(from),
                            ..Default::default()
                        },
                        format!(
                            "{gone_key}, which this task landed after, was deleted: it's merged, so this task goes to {}",
                            base.as_deref().unwrap_or("the base branch")
                        ),
                    )
                }
            };
            if self
                .board
                .change(&t.id, columns, Actor::Board)
                .await
                .is_err()
            {
                tracing::warn!(
                    module = "git",
                    "task {}: keeping where it goes as {gone_key} is deleted: it's gone",
                    t.id
                );
                continue;
            }
            self.board.notice(&t.id, Level::Info, &text, None);
        }
    }

    /// Where a task's changes are: its worktree once it's ready, else its project's repository.
    pub fn changes_dir(&self, id: &str) -> Result<ChangesDir, TaskNotFound> {
        let not_found = || TaskNotFound { id: id.to_owned() };
        let task = self.reads.task(id).ok_or_else(not_found)?;
        let project = self.reads.project_of(&task).ok_or_else(not_found)?;
        let dir = match (&task.worktree_path, task.worktree_state) {
            (Some(p), WorktreeState::Ready) => p.clone(),
            _ => self.repo_of(&project),
        };
        Ok(ChangesDir { dir, task, project })
    }

    /// A task's base branch and where its own work starts in `dir` (known only in its ready worktree).
    pub async fn changes_base(
        &self,
        dir: &str,
        task: &TaskRow,
        project: Option<&ProjectRow>,
    ) -> ChangesBase {
        changes_base(&self.git, &self.reads, dir, task, project).await
    }

    /// What a review or a summary compares a task's work in `dir` with (4.6).
    pub async fn work_scope(
        &self,
        dir: &str,
        task: &TaskRow,
        project: Option<&ProjectRow>,
    ) -> WorkScope {
        work_scope(&self.git, &self.reads, dir, task, project).await
    }

    /// The task's own work against where it starts (`git.taskDiff`). A git that fails reading it is a defect, as in
    /// the TypeScript: `Err` with its message.
    pub async fn diff(&self, id: &str) -> Result<Result<DiffResult, String>, TaskNotFound> {
        let ChangesDir { dir, task, project } = self.changes_dir(id)?;
        // A task with a worktree of its own that isn't there (not set up yet, or removed, even since the task was
        // loaded, as a teardown does while it's read): what its branch has, if anything, rather than the project
        // folder's changes, which aren't its own.
        let repo_dir = self.repo_of(&project);
        let gone = || {
            task.use_worktree
                && (task.worktree_state != WorktreeState::Ready || !Path::new(&dir).exists())
        };
        let from = if gone() { &repo_dir } else { &dir };
        if !self.git.is_repo(from).await {
            return Ok(Ok(DiffResult::unavailable("not a git repository")));
        }
        if gone() {
            return Ok(self.branch_of(&repo_dir, &task, &project).await);
        }
        let hook = self
            .on_diff_read
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(hook) = hook {
            hook().await;
        }
        match dir_diff(&self.git, &self.reads, &dir, &task, Some(&project)).await {
            Ok(d) => Ok(Ok(d)),
            Err(_) if gone() => Ok(self.branch_of(&repo_dir, &task, &project).await),
            Err(e) => Ok(Err(e.to_string())),
        }
    }

    /// What `task`'s branch has, for a task whose worktree isn't there.
    async fn branch_of(
        &self,
        repo_dir: &str,
        task: &TaskRow,
        project: &ProjectRow,
    ) -> Result<DiffResult, String> {
        branch_diff(&self.git, &self.reads, repo_dir, task, Some(project))
            .await
            .map_err(|e| e.to_string())
    }

    /// How many commits `branch` has that base branch `base` and its upstream (as last fetched) don't, in `dir`; None
    /// when neither is there or git fails.
    async fn ahead(&self, dir: &str, branch: &str, base: &str) -> Option<i64> {
        // It may have started from the base branch's upstream, ahead of the local branch (or with no local branch).
        let mut bases = vec![format!("refs/heads/{base}")];
        if let Some(up) = upstream(&self.git, dir, base).await {
            bases.push(up.tracking);
        }
        let head = format!("refs/heads/{branch}");
        let mut args: Vec<String> = vec!["rev-list".into(), "--count".into(), head];
        for b in &bases {
            if self.git.commit(dir, b).await.is_some() {
                args.push(format!("^{b}"));
            }
        }
        if args.len() == 3 {
            return None;
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let o = self.git.run(dir, &args).await.ok()?;
        let n = if o.ok { o.stdout.trim() } else { "" };
        if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        n.parse().ok()
    }

    /// Whether the task has work to merge: commits its base branch (or its upstream) doesn't have, uncommitted changes
    /// where its agent works, or tasks merging into it. When it can't tell, yes, so its agent sorts the merge out.
    pub async fn has_work_to_merge(&self, task: &TaskRow) -> bool {
        let Some(project) = self.reads.project_of(task) else {
            return false;
        };
        let dir = self.repo_of(&project);
        if !self.git.is_repo(&dir).await {
            return false;
        }
        // The tasks merging into it: a task with none of its own commits gathers theirs (HA-295).
        if self.reads.project_tasks(&project.id).iter().any(|t| {
            t.merges_into.as_deref() == Some(task.id.as_str())
                && t.kind == TaskKind::Task
                && !is_scratch(t)
        }) {
            return true;
        }
        let base = self.task_base(task, Some(&project));
        // Whatever the repository's settings hide from git status.
        let dirty = |d: String| async move {
            uncommitted(&self.git, &d, false)
                .await
                .map(|s| !s.is_empty())
                .unwrap_or(true)
        };
        let Some(branch) = &task.branch else {
            // No worktree: the agent worked in the repository's own checkout, on its base branch unless it switched.
            if task.use_worktree && task.worktree_state == WorktreeState::None {
                return false;
            }
            let Some(base) = base else { return true };
            return self.git.current_branch(&dir).await.as_deref() != Some(base.as_str())
                || dirty(dir.clone()).await;
        };
        let Some(base) = base else { return true };
        if self.ahead(&dir, branch, &base).await != Some(0) {
            return true;
        }
        if let (Some(wt), WorktreeState::Ready) = (&task.worktree_path, task.worktree_state) {
            return dirty(wt.clone()).await;
        }
        false
    }

    /// HE-51: what the task has to merge, counted for the board: the commits on its branch that its base branch (or
    /// its upstream) doesn't have, and the files its worktree has uncommitted changes to; a branch or worktree that's
    /// gone says so.
    pub async fn merge_work(&self, task: &TaskRow) -> MergeWork {
        let nothing = MergeWork {
            base: None,
            branch: Presence::None,
            worktree: Presence::None,
            commits: None,
            uncommitted: None,
        };
        let Some(project) = self.reads.project_of(task) else {
            return nothing;
        };
        let dir = self.repo_of(&project);
        if !self.git.is_repo(&dir).await {
            return nothing;
        }
        let base = self.task_base(task, Some(&project));
        // A worktree the board has ready may have been deleted behind its back, its branch kept.
        let wt = match (&task.worktree_path, task.worktree_state) {
            (Some(p), WorktreeState::Ready) => Some(p.as_str()),
            _ => None,
        };
        let worktree = match wt {
            None => Presence::None,
            Some(p) if Path::new(p).exists() => Presence::Ok,
            Some(_) => Presence::Gone,
        };
        let uncommitted_files = match wt {
            // Polled for every task in review: it mustn't take the index lock a git command there may want.
            Some(wt) if worktree == Presence::Ok => uncommitted(&self.git, wt, true)
                .await
                .ok()
                .map(|s| lines(&s).len() as i64),
            _ => None,
        };
        let Some(branch) = &task.branch else {
            return MergeWork {
                base,
                branch: Presence::None,
                worktree,
                commits: None,
                uncommitted: uncommitted_files,
            };
        };
        if self
            .git
            .commit(&dir, &format!("refs/heads/{branch}"))
            .await
            .is_none()
        {
            return MergeWork {
                base,
                branch: Presence::Gone,
                worktree,
                commits: None,
                uncommitted: uncommitted_files,
            };
        }
        let commits = match &base {
            Some(b) => self.ahead(&dir, branch, b).await,
            None => None,
        };
        MergeWork {
            base,
            branch: Presence::Ok,
            worktree,
            commits,
            uncommitted: uncommitted_files,
        }
    }

    /// Drop a deleted task's start ref from `repo`.
    pub async fn forget_start(&self, repo: &str, task: &str) {
        forget_start(&self.git, repo, task).await
    }

    /// 4.8: have `task`'s branch record where its pull request goes now (`branch.<b>.gh-merge-base`, so `gh pr
    /// create` targets it): its `task_base`, unless that's its project's base branch.
    pub async fn follow_base(&self, task: &TaskRow) {
        let (Some(project), Some(branch)) = (self.reads.project_of(task), &task.branch) else {
            return;
        };
        let main = project.base_branch.as_deref().filter(|b| !b.is_empty());
        let base = self.task_base(task, Some(&project));
        set_merge_base(
            &self.git,
            &self.repo_of(&project),
            branch,
            base.as_deref(),
            main,
        )
        .await;
    }
}

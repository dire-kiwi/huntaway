//! Tasks made together from one prompt, each run by another agent: a fan-out (apps/server/src/review/Fanout.ts, 6.11;
//! docs/plan/inventory/04-git-review.md §2.18). The compare view reads what it can't see on the tasks ([`Fanout::facts`]:
//! how long each one's agent ran, what's uncommitted in its worktree, its branch and where it's pushed), and picking one
//! ([`Fanout::pick`]) keeps it and completes the others as not done, stopping their agents and removing their
//! worktrees, and their branches and pull requests if asked. Nothing uncommitted is lost unless `discard_uncommitted`
//! says so: such a worktree is kept.
//!
//! The review area's in the TypeScript; here in `huntaway-git` (what it mostly runs is git and gh), with the runs it
//! stops behind [`FanoutRuns`] (the server gives the runs area's).

use std::sync::Arc;
use std::time::Duration;

use huntaway_board::{Areas, Fail};
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{Resolution, Status, Task, TaskKind, TaskPatch, WorktreeState};
use huntaway_protocol::errors::{ConflictReason, RpcError};
use huntaway_protocol::rpc::fanout::{
    FanoutFacts, PickFanout, PickFanout2Success, PickOutcome, PickOutcomeBranch, PickOutcomePr,
    PickOutcomePushedBranch, PickOutcomeWorktree,
};
use huntaway_store::rows::fanout as rows;
use tokio::sync::Mutex;

use crate::board::Level;
use crate::git::{Git, GitOptions, GitOutput};
use crate::github::gh::{Gh, GhCallOptions};
use crate::github_access::BoxFut;
use crate::worktree::remove::{stray, uncommitted};
use crate::{TaskBase, Worktrees};

/// The most of a worktree's uncommitted changes listed.
const LISTED: usize = 20;

/// How long deleting a pushed branch, or closing a pull request, may take.
const REMOTE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long the agents of a task that wasn't picked have to stop before it's left as it is, and how often it's looked
/// at (`FanoutStopWait`). Tests shorten it.
#[derive(Debug, Clone, Copy)]
pub struct StopWait {
    pub wait: Duration,
    pub every: Duration,
}

impl Default for StopWait {
    fn default() -> StopWait {
        StopWait {
            wait: Duration::from_secs(20),
            every: Duration::from_millis(200),
        }
    }
}

/// The runs a pick stops: the runs area's `Runs` and `Permissions`.
pub trait FanoutRuns: Send + Sync {
    fn is_running(&self, task: &str) -> bool;
    /// `Runs.abort`: its queue dropped and its run stopped at once.
    fn abort<'a>(&'a self, task: &'a str) -> BoxFut<'a, ()>;
    /// `Permissions.expireFor` the thread.
    fn expire_prompts(&self, task: &str);
}

/// No runs (a host whose runs area isn't there): nothing runs, nothing to stop.
pub struct NoRuns;

impl FanoutRuns for NoRuns {
    fn is_running(&self, _: &str) -> bool {
        false
    }
    fn abort<'a>(&'a self, _: &'a str) -> BoxFut<'a, ()> {
        Box::pin(async {})
    }
    fn expire_prompts(&self, _: &str) {}
}

/// Where a branch is pushed: its upstream's remote, its branch there, and its short name (`origin/ia/x-1`).
struct Pushed {
    remote: String,
    remote_ref: String,
    short: String,
}

macro_rules! had_kept {
    ($($t:ty),*) => {$(
        impl HadKept for $t {
            fn of(v: bool) -> $t { if v { <$t>::Kept } else { <$t>::None } }
        }
    )*};
}

trait HadKept {
    fn of(v: bool) -> Self;
}

had_kept!(
    PickOutcomeWorktree,
    PickOutcomeBranch,
    PickOutcomePushedBranch,
    PickOutcomePr
);

/// What a task had, before picking did anything with it: kept, or none.
fn kept<T: HadKept>(v: bool) -> T {
    T::of(v)
}

fn refused(reason: &str) -> Fail {
    Fail::Error(RpcError::invalid("fanout_id", reason))
}

pub struct Fanout {
    git: Git,
    gh: Arc<Gh>,
    base: Arc<TaskBase>,
    worktrees: Arc<Worktrees>,
    areas: Arc<Areas>,
    /// One pick at a time, so two at once (of two of them) can't complete them all as not done.
    picking: Mutex<()>,
    pub stop_wait: StopWait,
}

impl Fanout {
    pub fn new(
        gh: Arc<Gh>,
        base: Arc<TaskBase>,
        worktrees: Arc<Worktrees>,
        areas: Arc<Areas>,
    ) -> Fanout {
        Fanout {
            git: base.git.clone(),
            gh,
            base,
            worktrees,
            areas,
            picking: Mutex::new(()),
            stop_wait: StopWait::default(),
        }
    }

    fn task(&self, id: &str) -> Result<Task, Fail> {
        self.areas.tasks_get_by_id(id)
    }

    fn note(&self, id: &str, level: Level, text: &str) {
        self.base.board.notice(id, level, text, None);
    }

    async fn run(&self, dir: &str, args: &[&str], timeout: Option<Duration>) -> Option<GitOutput> {
        self.git
            .run_with(
                dir,
                args,
                GitOptions {
                    timeout,
                    ..Default::default()
                },
            )
            .await
            .ok()
    }

    /// Its profile's tasks made from the same prompt, it among them. Only its own profile's: a fanout id is only a
    /// label.
    fn siblings(&self, t: &Task) -> Result<Vec<Task>, Fail> {
        let f = match (&t.kind, &t.fanout_id) {
            (TaskKind::Task, Some(f)) => f.clone(),
            _ => return Err(refused("the task wasn't made from one prompt with others")),
        };
        let ids = self
            .areas
            .db
            .read(|c| rows::siblings(c, &t.profile_id, &f))?;
        Ok(ids.iter().filter_map(|id| self.task(id).ok()).collect())
    }

    fn repo_of(&self, t: &Task) -> Option<String> {
        let p = self.base.reads.project(t.project_id.as_deref()?)?;
        Some(huntaway_board::projects::expand_tilde(
            &p.repo_path,
            &self.base.home,
        ))
    }

    /// The task's branch, if the repository has it.
    async fn branch_of(&self, repo: Option<&str>, t: &Task) -> Option<String> {
        let branch = t.branch.as_deref().filter(|b| !b.is_empty())?;
        let repo = repo?;
        let r = format!("refs/heads/{branch}");
        let o = self
            .run(repo, &["rev-parse", "--verify", "--quiet", &r], None)
            .await?;
        o.ok.then(|| branch.to_owned())
    }

    /// Where `branch` is pushed, if the repository has a copy of it under its own name (deleting another would delete
    /// that branch).
    async fn pushed(&self, repo: &str, branch: &str) -> Option<Pushed> {
        let format = "--format=%(upstream:remotename)%00%(upstream:remoteref)%00%(upstream)%00%(upstream:short)";
        let r = format!("refs/heads/{branch}");
        let o = self.run(repo, &["for-each-ref", format, &r], None).await?;
        if o.stdout.is_empty() {
            return None;
        }
        let line = o.stdout.split('\n').next()?;
        let line = line.strip_suffix('\r').unwrap_or(line);
        let fields: Vec<&str> = line.split('\0').collect();
        let [remote, remote_ref, tracking, short] = fields[..] else {
            return None;
        };
        if remote.is_empty() || remote_ref != r || tracking.is_empty() {
            return None;
        }
        let there = self
            .run(repo, &["rev-parse", "--verify", "--quiet", tracking], None)
            .await?;
        there.ok.then(|| Pushed {
            remote: remote.to_owned(),
            remote_ref: remote_ref.to_owned(),
            short: short.to_owned(),
        })
    }

    async fn facts_of(&self, t: &Task) -> Result<FanoutFacts, Fail> {
        let now = huntaway_board::now();
        let (secs, runs) = self.areas.db.read(|c| rows::run_time(c, &t.id, &now))?;
        let repo = self.repo_of(t);
        let branch = self.branch_of(repo.as_deref(), t).await;
        let up = match (&repo, &branch) {
            (Some(r), Some(b)) => self.pushed(r, b).await.map(|p| p.short),
            _ => None,
        };
        let mut changes: Vec<String> = vec![];
        let mut uncommitted_error = None;
        let mut strays = 0;
        if let Some(wt) = &t.worktree_path
            && t.worktree_state == WorktreeState::Ready
            && std::path::Path::new(wt).exists()
        {
            match uncommitted(&self.git, wt, false).await {
                Ok(s) => {
                    changes = s
                        .split('\n')
                        .filter(|l| !l.trim().is_empty())
                        .map(str::to_owned)
                        .collect()
                }
                Err(e) => uncommitted_error = Some(e.reason),
            }
            strays = stray(&self.git, wt).await.unwrap_or(0);
        }
        Ok(FanoutFacts {
            id: t.id.clone(),
            run_secs: secs,
            runs,
            working: self.worktrees.agent_in_worktree(&t.id),
            uncommitted_count: changes.len() as i64,
            uncommitted: changes.into_iter().take(LISTED).collect(),
            uncommitted_error,
            stray_commits: strays as i64,
            branch,
            pushed: up,
        })
    }

    /// The tasks made from the same prompt as `id`, it among them, in the order they were made, with what the
    /// compare view shows.
    pub async fn facts(&self, id: &str) -> Result<Vec<FanoutFacts>, Fail> {
        let all = self.siblings(&self.task(id)?)?;
        let mut out = Vec::with_capacity(all.len());
        // Four at a time, as the TypeScript's `concurrency: 4`.
        for some in all.chunks(4) {
            let reads: Vec<_> = some.iter().map(|t| self.facts_of(t)).collect();
            for f in futures_util::future::join_all(reads).await {
                out.push(f?);
            }
        }
        Ok(out)
    }

    /// The run's end is written to the task (its column, `running`) after the run ends: until then its end could put
    /// it back in a column after it's been completed.
    fn active(&self, runs: &dyn FanoutRuns, t: &str) -> bool {
        runs.is_running(t) || self.base.reads.task(t).is_some_and(|t| t.running)
    }

    /// Whether the task's agents (its own and its reviewers') have stopped, waiting `stop_wait` at most.
    async fn stopped(&self, runs: &dyn FanoutRuns, id: &str) -> bool {
        let busy = || {
            self.active(runs, id)
                || self
                    .base
                    .reads
                    .review_threads(id)
                    .iter()
                    .any(|r| self.active(runs, &r.id))
        };
        let until = tokio::time::Instant::now() + self.stop_wait.wait;
        loop {
            if !busy() {
                return true;
            }
            if tokio::time::Instant::now() + self.stop_wait.every > until {
                return false;
            }
            tokio::time::sleep(self.stop_wait.every).await;
        }
    }

    /// Closes the pull request as the task's GitHub account: None, or what went wrong.
    async fn close_pr(&self, t: &Task, repo: Option<&str>, url: &str) -> Option<String> {
        let account = self
            .base
            .reads
            .task(&t.id)
            .and_then(|row| self.base.account(&row));
        let out = self
            .gh
            .gh(
                &["pr".into(), "close".into(), url.to_owned()],
                &GhCallOptions {
                    cwd: repo.map(str::to_owned),
                    account,
                    timeout: Some(REMOTE_TIMEOUT),
                    ..Default::default()
                },
            )
            .await;
        match out {
            Err(e) => Some(e.message),
            Ok(o) if o.code == Some(0) => None,
            Ok(o) => {
                let mut s = o.stderr.trim();
                while let Some(rest) = s.strip_prefix("gh: ") {
                    s = rest;
                }
                Some(s.to_owned())
            }
        }
    }

    /// Completes task `o0`, which wasn't picked (`picked` was), as not done and cleans up after it as `b` asks.
    async fn retire(
        &self,
        runs: &dyn FanoutRuns,
        o0: &Task,
        picked: &str,
        b: &PickFanout,
    ) -> PickOutcome {
        let mut out = PickOutcome {
            id: o0.id.clone(),
            key: o0.key.clone(),
            stopped: false,
            completed: false,
            worktree: PickOutcomeWorktree::None,
            branch: PickOutcomeBranch::None,
            pushed_branch: PickOutcomePushedBranch::None,
            pr: PickOutcomePr::None,
            notes: vec![],
        };
        let why = format!("{picked}, made from the same prompt, was picked");
        // Its agents first: one at work would carry on in a worktree that's going.
        let mut ids = vec![o0.id.clone()];
        ids.extend(
            self.base
                .reads
                .review_threads(&o0.id)
                .into_iter()
                .map(|r| r.id),
        );
        for id in &ids {
            if runs.is_running(id) {
                out.stopped = true;
            }
            runs.abort(id).await;
            runs.expire_prompts(id);
        }
        if out.stopped {
            self.note(&o0.id, Level::Warning, &format!("Stopped: {why}"));
        }
        let repo = self.repo_of(o0);
        out.worktree = kept(o0.worktree_path.is_some());
        out.branch = kept(o0.branch.is_some());
        out.pr = kept(o0.pr_url.is_some());
        let fresh = if self.stopped(runs, &o0.id).await {
            self.task(&o0.id).ok()
        } else {
            None
        };
        let Some(mut o) = fresh else {
            out.notes
                .push("Its agent didn't stop in time, so it was left as it is".into());
            return out;
        };
        if o.status != Status::Done {
            let patch: TaskPatch = serde_json::from_value(
                serde_json::json!({ "status": "done", "resolution": "not_done" }),
            )
            .expect("a patch");
            match self.areas.tasks_update(&o.id, &patch, &Actor::Board).await {
                Ok(t) => {
                    out.completed = true;
                    self.note(&o.id, Level::Info, &format!("Completed as not done: {why}"));
                    o = t;
                }
                Err(e) => out
                    .notes
                    .push(format!("Couldn't complete it as not done: {}", message(&e))),
            }
        }

        out.pr = kept(o.pr_url.is_some());
        let url = if b.close_prs == Some(true) {
            o.pr_url.clone()
        } else {
            None
        };
        if let Some(url) = url {
            match self.close_pr(&o, repo.as_deref(), &url).await {
                None => {
                    out.pr = PickOutcomePr::Closed;
                    self.note(&o.id, Level::Info, &format!("Closed pull request {url}"));
                }
                Some(failed) => out
                    .notes
                    .push(format!("Couldn't close its pull request {url}: {failed}")),
            }
        }

        let branch = self.branch_of(repo.as_deref(), &o).await;
        let up = match (&repo, &branch) {
            (Some(r), Some(b)) => self.pushed(r, b).await,
            _ => None,
        };
        out.branch = kept(branch.is_some());
        out.pushed_branch = kept(up.is_some());
        out.worktree = kept(o.worktree_path.is_some());
        // The worktree first, keeping the branch: the branch goes once its pushed copy has (or there's none), so that
        // what can't be done now (a pull request kept open, a push that fails) can be done by picking again.
        if let Some(wt) = &o.worktree_path {
            let strays = if std::path::Path::new(wt).exists() {
                stray(&self.git, wt).await
            } else {
                Ok(0)
            };
            match strays {
                Ok(0) => {
                    match self
                        .worktrees
                        .teardown(&o.id, false, b.discard_uncommitted == Some(true), false)
                        .await
                    {
                        Ok(_) => out.worktree = PickOutcomeWorktree::Removed,
                        Err(e) => out.notes.push(format!("Kept its worktree: {e}")),
                    }
                }
                Ok(n) => out.notes.push(format!(
                    "Kept its worktree: it has {n} commit{} on no branch (a detached HEAD), which would be lost",
                    if n == 1 { "" } else { "s" }
                )),
                Err(e) => out.notes.push(format!(
                    "Kept its worktree: couldn't check it for commits on no branch: {}",
                    e.reason
                )),
            }
        }
        let (Some(repo), true, Some(branch)) = (repo, b.delete_branches == Some(true), branch)
        else {
            return out;
        };
        if out.worktree == PickOutcomeWorktree::Kept {
            out.notes
                .push("Kept its branch, as its worktree is kept".into());
            return out;
        }
        if let Some(up) = up {
            if out.pr == PickOutcomePr::Kept {
                // Deleting a pull request's branch closes it.
                out.notes.push(format!(
                    "Kept its branch and the pushed copy {}: its pull request is still open",
                    up.short
                ));
                return out;
            }
            let g = self
                .run(
                    &repo,
                    &["push", &up.remote, "--delete", &up.remote_ref],
                    Some(REMOTE_TIMEOUT),
                )
                .await;
            match g {
                Some(g) if g.ok => {}
                g => {
                    out.notes.push(format!(
                        "Kept its branch, as its pushed copy {} couldn't be deleted: {}",
                        up.short,
                        match g {
                            None => "git push failed or timed out".to_owned(),
                            Some(g) => g.stderr.trim().to_owned(),
                        }
                    ));
                    return out;
                }
            }
            out.pushed_branch = PickOutcomePushedBranch::Deleted;
            self.note(
                &o.id,
                Level::Info,
                &format!("Deleted the pushed branch {}", up.short),
            );
        }
        match self.run(&repo, &["branch", "-D", &branch], None).await {
            Some(g) if g.ok => {
                out.branch = PickOutcomeBranch::Deleted;
                self.note(&o.id, Level::Info, &format!("Deleted branch {branch}"));
                let _ = self
                    .areas
                    .tasks_change(
                        &o.id,
                        |_| {
                            Some(huntaway_board::tasks::columns::TaskColumns {
                                branch: Some(None),
                                ..Default::default()
                            })
                        },
                        &Actor::Board,
                    )
                    .await;
            }
            g => out.notes.push(format!(
                "Couldn't delete its branch {branch}: {}",
                match g {
                    None => "git couldn't run".to_owned(),
                    Some(g) => g.stderr.trim().to_owned(),
                }
            )),
        }
        out
    }

    /// Keeps `id` and completes the others from its prompt as not done, cleaning up after them as `b` asks. One pick
    /// at a time.
    pub async fn pick(
        &self,
        runs: &dyn FanoutRuns,
        id: &str,
        b: &PickFanout,
    ) -> Result<PickFanout2Success, Fail> {
        let _one = self.picking.lock().await;
        let t = self.task(id)?;
        if t.status == Status::Done && t.resolution == Some(Resolution::NotDone) {
            return Err(Fail::Error(RpcError::Conflict {
                reason: ConflictReason::ChangedMeanwhile,
                detail: format!(
                    "{} was completed as not done: move it out of Done to pick it",
                    t.key
                ),
            }));
        }
        let others: Vec<Task> = self
            .siblings(&t)?
            .into_iter()
            .filter(|o| o.id != t.id)
            .collect();
        if others.is_empty() {
            return Err(refused("there are no other tasks from the same prompt"));
        }
        let mut results = vec![];
        for o in &others {
            results.push(self.retire(runs, o, &t.key, b).await);
        }
        let keys: Vec<&str> = results.iter().map(|r| r.key.as_str()).collect();
        self.note(
            &t.id,
            Level::Info,
            &format!("Picked over {}, made from the same prompt", keys.join(", ")),
        );
        Ok(PickFanout2Success {
            task: self.task(id)?,
            results,
        })
    }
}

/// An error's words, as the TypeScript's `message`.
fn message(e: &Fail) -> String {
    match e {
        Fail::Error(e) => match serde_json::to_value(e) {
            Ok(v) => v
                .get("reason")
                .or_else(|| v.get("detail"))
                .and_then(|r| r.as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| e.tag().to_owned()),
            Err(_) => e.tag().to_owned(),
        },
        Fail::Defect(d) => d.clone(),
    }
}

//! Stacked pull requests (apps/server/src/git/Restack.ts; docs/plan/06-server.md, Git; inventory 04, section 2.16;
//! HA-297): once the task a stack level lands after is merged, the board restacks the level onto where that went (its
//! `restack` is `due` meanwhile, which holds its merge), so its pull request shows only its own work and it merges
//! there. Restacks run one at a time per repository, in the order asked (`KeyedLock` `restack:<repo>`), each under the
//! level's worktree lock. Never while an agent or reviewer is in its worktree (checked at the start, after GitHub's wait
//! and after the rebase); never over commits on its remote that aren't here (unless GitHub rebased it); with a lease on
//! the remote head it read; with the repository's hooks off; never pushing its own rebase over GitHub's. What needs the
//! agent is asked of it once (`Change::RestackAsk`, which the reactor sends), then left to the user.

pub mod git;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock, Weak};

use huntaway_board::Areas;
use huntaway_board::tasks::checks::merged;
use huntaway_board::tasks::columns::TaskColumns as Columns;
use huntaway_board::tasks::lanes::{stacked_below, stacked_levels};
use huntaway_board::tasks::repo as task_repo;
use huntaway_platform::changes::{Actor, Change};
use huntaway_platform::keyed_lock::LockKey;
use huntaway_prompts::texts::merge::{RestackFacts, restack as restack_prompt};
use huntaway_protocol::contracts::{Status, Task, TaskKind, TaskRestack};
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::task::TaskRow;
use tokio::sync::watch;

use crate::board::Level;
use crate::github_access::{BoxFut, GitHubAccess, GitHubRestack};
use crate::task_base::TaskBase;
use crate::worktree::changes::start_ref;
use crate::worktree::remove::uncommitted;
use crate::worktree::start::set_merge_base;
use crate::worktrees::Worktrees;
use git::{Conflicted, merge_base, move_branch, push, rebase};

/// What a restack did: done (onto that branch, or nothing to do), later (an agent is in its worktree), or why it
/// couldn't.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Restacked {
    Done { moved: bool },
    Later,
    Conflict(Conflicted),
}

fn done() -> Restacked {
    Restacked::Done { moved: false }
}

fn conflict(c: Conflicted) -> Restacked {
    Restacked::Conflict(c)
}

/// Whether a task's agent (or a reviewer's) runs, as the runs area knows it.
pub type IsRunning = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// For a test: what runs once a level's commits are rebased, before it's checked that no agent started meanwhile.
pub type AfterRebase = Arc<dyn Fn(String) -> BoxFut<'static, ()> + Send + Sync>;

/// The restacks asked for and not over, of one task: how many, and what says when the last is.
struct Pending {
    count: usize,
    over: watch::Sender<bool>,
}

pub struct Restack {
    base: Arc<TaskBase>,
    worktrees: Arc<Worktrees>,
    areas: Arc<Areas>,
    /// GitHub with its stacks (`GitHubAccessStacked`): what a linked level's restack waits for, retargets and links.
    github: Arc<dyn GitHubAccess>,
    pending: Mutex<HashMap<String, Pending>>,
    is_running: RwLock<Option<IsRunning>>,
    after_rebase: RwLock<Option<AfterRebase>>,
    me: Weak<Restack>,
}

impl Restack {
    pub fn new(
        base: Arc<TaskBase>,
        worktrees: Arc<Worktrees>,
        areas: Arc<Areas>,
        github: Arc<dyn GitHubAccess>,
    ) -> Arc<Restack> {
        Arc::new_cyclic(|me| Restack {
            base,
            worktrees,
            areas,
            github,
            pending: Mutex::new(HashMap::new()),
            is_running: RwLock::new(None),
            after_rebase: RwLock::new(None),
            me: me.clone(),
        })
    }

    /// Whether a task's agent runs, from now on as the runs area says (`main.rs`); else its `running` column.
    pub fn set_is_running(&self, f: IsRunning) {
        *self.is_running.write().unwrap_or_else(|e| e.into_inner()) = Some(f);
    }

    /// For a test: `f` runs once each level's commits are rebased (`AfterRebase`).
    pub fn set_after_rebase(&self, f: AfterRebase) {
        *self.after_rebase.write().unwrap_or_else(|e| e.into_inner()) = Some(f);
    }

    // ---- reads and writes ----

    fn task(&self, id: &str) -> Option<Task> {
        self.areas.db.read(|c| task_repo::get(c, id)).ok().flatten()
    }

    fn row(&self, id: &str) -> Option<TaskRow> {
        self.base.reads.task(id)
    }

    fn rows(&self, project: &str) -> Vec<Task> {
        self.areas
            .db
            .read(|c| task_repo::project_tasks(c, project))
            .unwrap_or_default()
    }

    fn project_of(&self, t: &Task) -> Option<ProjectRow> {
        self.base.reads.project(t.project_id.as_deref()?)
    }

    /// An agent (or a reviewer, or a set's lead) is in the task's worktree.
    fn agent_in(&self, id: &str) -> bool {
        if self.worktrees.agent_in_worktree(id) {
            return true;
        }
        let hook = self
            .is_running
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(running) = hook else { return false };
        running(id)
            || self
                .base
                .reads
                .review_threads(id)
                .iter()
                .any(|r| running(&r.id))
    }

    fn say(&self, id: &str, level: Level, text: &str, detail: Option<&str>) {
        let detail = detail.filter(|d| !d.is_empty());
        self.base.board.notice(id, level, text, detail);
    }

    /// `Tasks.change` with `columns`, as the board: the task after, or None (gone, refused).
    async fn write(&self, id: &str, columns: Columns) -> Option<Task> {
        match self
            .areas
            .tasks_change(id, |_| Some(columns), &Actor::Board)
            .await
        {
            Ok(t) => Some(t),
            Err(e) => {
                tracing::debug!(module = "git", "task={id} a restack's write: {e:?}");
                None
            }
        }
    }

    fn task_base_of(&self, t: &Task, project: Option<&ProjectRow>) -> Option<String> {
        let row = self.row(&t.id)?;
        self.base.task_base(&row, project)
    }

    // ---- the restack ----

    /// The restack itself (the old `restack`), with the level's worktree lock held.
    async fn restack_one(&self, id: &str) -> Restacked {
        let Some(t) = self.task(id) else {
            return done();
        };
        if t.restack.is_none() || t.status == Status::Done {
            return done();
        }
        if t.running || self.agent_in(id) {
            return Restacked::Later;
        }
        let Some(project) = self.project_of(&t) else {
            return done();
        };
        let g = &self.base.git;
        let dir = self.base.repo_of(&project);
        let onto = self.task_base_of(&t, Some(&project));
        let (Some(branch), Some(onto)) = (t.branch.clone(), onto) else {
            self.write(
                id,
                Columns {
                    restack: Some(None),
                    ..Default::default()
                },
            )
            .await;
            return done();
        };
        let account = self.row(id).and_then(|r| self.base.account(&r));
        let account = account.as_deref();
        let local = format!("refs/heads/{branch}");
        let Some(head) = g.commit(&dir, &local).await else {
            // Not here (deleted, say): nothing to restack here, and its merge says where it goes.
            self.write(
                id,
                Columns {
                    restack: Some(None),
                    ..Default::default()
                },
            )
            .await;
            return done();
        };
        // Its branch on the remote, under its own name only: an upstream the agent set to another branch isn't
        // force-pushed.
        let tracked = self.base.upstream(&dir, &branch).await;
        let elsewhere = tracked
            .as_ref()
            .is_some_and(|u| u.remote != "." && u.merge != local);
        let up = match &tracked {
            Some(u) if !elsewhere && u.remote != "." => Some(u.clone()),
            _ => None,
        };
        let pushed = match &up {
            Some(u) => g.commit(&dir, &u.tracking).await,
            None => None,
        };
        // In a stack on GitHub with the level below: GitHub rebases it itself, a few seconds after, and the board takes
        // that in.
        let rows = self.rows(&project.id);
        let below = stacked_below(&rows, &t).and_then(|l| l.task).cloned();
        let mut by_github_said = None;
        if let (Some(stack), Some(p), Some(b)) = (t.github_stack, &pushed, &below)
            && (merged(b) || b.github_stack == Some(stack))
        {
            by_github_said = Some(self.github.restacked(id, &dir, p, &onto).await);
            if self.agent_in(id) {
                return Restacked::Later;
            }
        }
        // Where its new base is: fetched, the newer of the branch and its upstream.
        if let Some(base_up) = self.base.upstream(&dir, &onto).await
            && let Err(e) = self.base.fetch(&dir, &base_up, account).await
        {
            self.say(
                id,
                Level::Warning,
                &format!("Couldn't fetch {onto}; restacking onto the copy fetched before"),
                Some(&e.reason),
            );
        }
        let compare = self.base.compare_ref(&dir, &onto).await;
        let Some(tip) = g.commit(&dir, &compare).await else {
            return conflict(Conflicted::new(format!("{onto} isn't in the repository")));
        };
        if elsewhere && let Some(u) = &tracked {
            self.say(
                id,
                Level::Warning,
                &format!(
                    "Not pushing {branch} to {} on {}, which it tracks: that's another branch",
                    u.merge, u.remote
                ),
                None,
            );
        }
        if let Some(u) = &up
            && let Err(e) = self.base.fetch(&dir, u, account).await
        {
            self.say(
                id,
                Level::Warning,
                &format!("Couldn't fetch {branch}"),
                Some(&e.reason),
            );
        }
        let remote_head = match &up {
            Some(u) => g.commit(&dir, &u.tracking).await,
            None => None,
        };
        // GitHub rebased it there (and it was still linked) if it moved from where it was pushed, and nothing here but
        // new commits isn't in that: onto its new base, or onto the base as it was when GitHub did it.
        let by_github = match (t.github_stack, &pushed, &remote_head) {
            (Some(_), Some(p), Some(r))
                if by_github_said != Some(GitHubRestack::Unstacked) && r != p =>
            {
                g.is_ancestor(&dir, p, &head).await
                    && (by_github_said == Some(GitHubRestack::Rebased)
                        || g.is_ancestor(&dir, &tip, r).await)
            }
            _ => false,
        };
        if let (Some(r), Some(u)) = (&remote_head, &up)
            && !by_github
            && !g.is_ancestor(&dir, r, &head).await
        {
            return conflict(Conflicted::new(format!(
                "its branch on {} has commits that aren't in {branch} here",
                u.remote
            )));
        }
        let wt = g.checked_out_in(&dir, &local).await;
        if let Some(wt) = &wt {
            match uncommitted(g, wt, false).await {
                Err(e) => {
                    return conflict(Conflicted::with("its worktree couldn't be read", e.reason));
                }
                Ok(dirty) if !dirty.is_empty() => {
                    return conflict(Conflicted::new("its worktree has uncommitted changes"));
                }
                Ok(_) => {}
            }
        }
        let mut new_head = head.clone();
        let mut count = 0;
        // Where its own work starts, if its branch still has it (its agent may have restacked it already).
        let kept = g.commit(&dir, &start_ref(id)).await;
        let start = match &kept {
            Some(k) if g.is_ancestor(&dir, k, &head).await => Some(k.clone()),
            _ => None,
        };
        // On its new base already, with nothing between that and its own work that the base doesn't have.
        let on_tip = g.is_ancestor(&dir, &tip, &head).await
            && match &start {
                None => true,
                Some(s) => g.is_ancestor(&dir, s, &tip).await,
            };
        if let (true, Some(r), Some(p)) = (by_github, &remote_head, &pushed) {
            // GitHub's rebase, and on top of it what wasn't pushed before.
            new_head = r.clone();
            if *p != head {
                match rebase(g, &dir, p, &head, r).await {
                    Ok(h) => new_head = h,
                    Err(c) => return conflict(c),
                }
            }
        } else if !on_tip {
            if kept.is_none() {
                return conflict(Conflicted::new(
                    "where its own work starts isn't known (it has no start ref)",
                ));
            }
            let Some(start) = &start else {
                return conflict(Conflicted::new(
                    "its branch no longer has the commit where its own work started",
                ));
            };
            let range = format!("{start}..{head}");
            count = match g.run(&dir, &["rev-list", "--count", &range]).await {
                Ok(o) => o.stdout.trim().parse::<i64>().unwrap_or(0),
                Err(_) => 0,
            };
            match rebase(g, &dir, start, &head, &tip).await {
                Ok(h) => new_head = h,
                Err(c) => return conflict(c),
            }
        }
        let hook = self
            .after_rebase
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(hook) = hook {
            hook(id.to_owned()).await;
        }
        // Its agent may have started meanwhile (fetching takes a while), or the branch moved.
        if self.agent_in(id) {
            return Restacked::Later;
        }
        if g.commit(&dir, &local).await.as_deref() != Some(head.as_str()) {
            return conflict(Conflicted::new(format!(
                "its branch {branch} moved while it was being restacked"
            )));
        }
        if new_head != head
            && let Some(why) = move_branch(g, &dir, wt.as_deref(), &local, &new_head, &head).await
        {
            return conflict(Conflicted::with(
                format!("its branch {branch} couldn't be moved"),
                why,
            ));
        }
        if let (Some(u), Some(r)) = (&up, &remote_head)
            && *r != new_head
            && let Some(failed) = push(
                g,
                &*self.github,
                &dir,
                &u.remote,
                &u.merge,
                &new_head,
                r,
                account,
            )
            .await
        {
            // Put back as it was, unless it moved since.
            if new_head != head {
                move_branch(g, &dir, wt.as_deref(), &local, &head, &new_head).await;
            }
            return conflict(Conflicted::with(
                format!("pushing it to {} failed", u.remote),
                failed,
            ));
        }
        // It starts on its new base from now on.
        let from = merge_base(g, &dir, &tip, &new_head)
            .await
            .unwrap_or_else(|| tip.clone());
        let _ = g.run(&dir, &["update-ref", &start_ref(id), &from]).await;
        let u = self
            .write(
                id,
                Columns {
                    restack: Some(None),
                    base_branch: Some(Some(onto.clone())),
                    ..Default::default()
                },
            )
            .await;
        let main = project.base_branch.as_deref().filter(|b| !b.is_empty());
        if let Some(u) = &u {
            let goes = self.task_base_of(u, Some(&project));
            set_merge_base(g, &dir, &branch, goes.as_deref(), main).await;
        }
        // Its pull request goes there too, whatever its base branch was before.
        let mut pr_note = String::new();
        if let Some(u) = &u
            && let Some(url) = &u.pr_url
        {
            let row = self.row(&u.id);
            let to = match &row {
                Some(r) => self.base.remote_base(r, &project).await,
                None => None,
            }
            .unwrap_or_else(|| onto.clone());
            match self.github.retarget(&u.id, &dir, url, &to).await {
                Err(e) => self.say(
                    id,
                    Level::Warning,
                    &format!("Couldn't change its pull request's base to {to}"),
                    Some(&e),
                ),
                Ok(true) => pr_note = format!(", and its pull request targets {to} now"),
                Ok(false) => {}
            }
        }
        let what = if by_github {
            format!(
                "GitHub restacked it onto {onto}, and the board took that in{}",
                if Some(&new_head) != remote_head.as_ref() {
                    " (with the commits that weren't pushed yet on top)"
                } else {
                    ""
                }
            )
        } else if new_head == head {
            format!("It's on {onto} already")
        } else {
            let pushed_to = match (&remote_head, &up) {
                (Some(_), Some(u)) => format!(" and pushed to {}", u.remote),
                _ => String::new(),
            };
            format!(
                "Restacked onto {onto}: {count} commit{} of its own rebased{pushed_to}",
                if count == 1 { "" } else { "s" }
            )
        };
        self.say(id, Level::Info, &format!("{what}{pr_note}"), None);
        // Linked on GitHub where it goes now, if it can be.
        if let Some(u) = &u {
            self.github.link_stacks(&u.id).await;
        }
        Restacked::Done {
            moved: new_head != head,
        }
    }

    /// Restacking `t` needs its agent: the first time, it's asked to (by the reactor, `RestackAsk`); after it's had a
    /// go (its run ended with the restack still to do), the task needs the user's attention.
    async fn conflicted(&self, t: &Task, c: &Conflicted) {
        let project = self.project_of(t);
        let onto = self
            .task_base_of(t, project.as_ref())
            .unwrap_or_else(|| "the base branch".into());
        let again = t.restack == Some(TaskRestack::Conflict);
        self.write(
            &t.id,
            Columns {
                restack: Some(Some(TaskRestack::Conflict)),
                ..Default::default()
            },
        )
        .await;
        let reason = format!("Couldn't restack it onto {onto}: {}", c.conflict);
        self.say(&t.id, Level::Warning, &reason, c.detail.as_deref());
        if again || t.status == Status::Done {
            if t.status != Status::Done {
                self.write(
                    &t.id,
                    Columns {
                        status: Some(Status::NeedsAttention),
                        attention_reason: Some(Some(reason)),
                        merging: Some(false),
                        remerge: Some(t.merging || t.remerge),
                        ..Default::default()
                    },
                )
                .await;
            }
            return;
        }
        let below = project.as_ref().and_then(|p| {
            let rows = self.rows(&p.id);
            stacked_below(&rows, t)
                .and_then(|l| l.task)
                .map(|b| b.key.clone())
        });
        let them = below.unwrap_or_else(|| "The task this one lands after".into());
        let text = restack_prompt(&RestackFacts {
            them,
            onto,
            branch: t.branch.clone().unwrap_or_default(),
            conflict: c.conflict.clone(),
            start_ref: start_ref(&t.id),
            github_stack: t.github_stack.is_some(),
        });
        self.areas.changes.offer(Change::RestackAsk {
            task: t.id.clone(),
            text,
            reason,
        });
    }

    /// What follows a restack of `id` that ended in `r`.
    async fn after(&self, id: &str, r: Restacked) {
        let Some(t) = self.task(id) else { return };
        let moved = match r {
            Restacked::Later => return,
            Restacked::Conflict(c) => {
                self.conflicted(&t, &c).await;
                return;
            }
            Restacked::Done { moved } => moved,
        };
        // The levels stacked on it follow its branch, which has moved, and so do those waiting for it to be restacked
        // first.
        let Some(p) = &t.project_id else { return };
        let rows = self.rows(p);
        let ups: Vec<Task> = stacked_levels(&rows, id).into_iter().cloned().collect();
        for up in ups {
            let due = up.restack == Some(TaskRestack::Due);
            if up.branch.is_none() || (!moved && !due) {
                continue;
            }
            if !due {
                self.write(
                    &up.id,
                    Columns {
                        restack: Some(Some(TaskRestack::Due)),
                        ..Default::default()
                    },
                )
                .await;
            }
            self.schedule(&up.id);
        }
    }

    fn finished(&self, id: &str) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let last = match pending.get_mut(id) {
            None => return,
            Some(p) if p.count <= 1 => true,
            Some(p) => {
                p.count -= 1;
                false
            }
        };
        if last && let Some(p) = pending.remove(id) {
            let _ = p.over.send(true);
        }
    }

    /// Restack task `id` in the background, after the restacks asked for before it in its repository.
    pub fn schedule(&self, id: &str) {
        let Some(t) = self.task(id) else { return };
        let Some(project) = self.project_of(&t) else {
            return;
        };
        let Some(me) = self.me.upgrade() else { return };
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending
                .entry(id.to_owned())
                .or_insert_with(|| Pending {
                    count: 0,
                    over: watch::Sender::new(false),
                })
                .count += 1;
        }
        let repo = self.base.repo_of(&project);
        let id = id.to_owned();
        tokio::spawn(async move {
            let r = me
                .areas
                .locks
                .with_lock(
                    LockKey::Restack(repo),
                    me.worktrees.with_lock(&id, me.restack_one(&id)),
                )
                .await;
            me.after(&id, r).await;
            me.finished(&id);
        });
    }

    /// Task `merged` was merged: the open stack levels on it with a branch are marked `due` and restacked onto where
    /// it went (the old `restack_stacked_on`). Those without a branch yet have nothing to restack: their worktrees
    /// start from there.
    pub async fn reconcile_dependants(&self, merged: &Task) {
        let Some(p) = &merged.project_id else { return };
        let project = self.project_of(merged);
        let rows = self.rows(p);
        let levels: Vec<Task> = stacked_levels(&rows, &merged.id)
            .into_iter()
            .filter(|t| t.branch.is_some())
            .cloned()
            .collect();
        // Their start refs first take in what they took of its branch since they last did, as their own work starts
        // there.
        if !levels.is_empty() {
            self.base.keep_starts(&merged.id).await;
        }
        for t in levels {
            let Some(u) = self
                .write(
                    &t.id,
                    Columns {
                        restack: Some(Some(TaskRestack::Due)),
                        ..Default::default()
                    },
                )
                .await
            else {
                continue;
            };
            let to = self
                .task_base_of(&u, project.as_ref())
                .unwrap_or_else(|| "the base branch".into());
            let how = if t.github_stack.is_some() {
                "GitHub restacks it"
            } else {
                "restacking it"
            };
            self.say(
                &t.id,
                Level::Info,
                &format!(
                    "{}, which this task lands after, was merged: {how} onto {to}",
                    merged.key
                ),
                None,
            );
            self.schedule(&t.id);
        }
    }

    /// A run of `id` (or of one of its review threads) ended: a restack it held off is done now, if no agent is left in
    /// its worktree.
    pub async fn after_run(&self, id: &str) {
        let Some(t) = self.task(id) else { return };
        let level = match (&t.kind, &t.parent_id) {
            (TaskKind::Review, Some(parent)) => self.task(parent),
            _ => Some(t),
        };
        let Some(level) = level else { return };
        if level.restack.is_none() || self.agent_in(&level.id) {
            return;
        }
        self.schedule(&level.id);
    }

    /// Waits for any restack of `id` asked for so far, so its agent doesn't start in the middle of one.
    pub async fn settled(&self, id: &str) {
        let rx = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|p| p.over.subscribe());
        if let Some(mut rx) = rx {
            let _ = rx.wait_for(|over| *over).await;
        }
    }

    /// Restack the levels that were due when the server stopped (Recovery).
    pub async fn resume(&self) {
        let due = self
            .areas
            .db
            .read(huntaway_store::rows::task::restacks_due)
            .unwrap_or_default();
        for id in due {
            self.schedule(&id);
        }
    }
}

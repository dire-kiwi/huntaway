//! Tasks whose pull requests are merged or closed on GitHub rather than through Ready for merge
//! (apps/server/src/merge/MergedWatcher.ts; docs/plan/inventory/04-git-review.md 2.17). Every [`POLL`] the board reads
//! the state of the pull requests of the tasks in In review or Needs attention whose project has `done_when_merged`
//! on, with one GraphQL query per GitHub account and host (and `CHUNK` pull requests), as each task's own account.
//!
//! - Merged: the task moves to Done (resolution `done`), says so in its thread, and its worktree is removed if nothing
//!   in it would be lost.
//! - Closed without being merged: a task in In review moves to Needs attention saying so; one already there only gets
//!   a notice.
//!
//! Each is done once per change of state (`pr_states`), stored only once it's been acted on. Tasks whose agent (or a
//! reviewer) is running or that are merging are left alone.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_board::Areas;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{Resolution, Status, Task};
use huntaway_shared::gh::parse_account;
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::pr_watch as rows;
use huntaway_store::rows::task::TaskRow;

use super::pr_watch::PrWatch;
use super::pr_watch::merged::{CHUNK, states_of, states_query};
use super::pr_watch::target::{Target, target_of_url};
use crate::board::Level;
use crate::worktrees::{Removal, WorktreeError, Worktrees};

/// How often the pull requests are read, and how long after the server starts they're first read.
pub const POLL: Duration = Duration::from_secs(180);
pub const FIRST: Duration = Duration::from_secs(30);

/// Whether a task's agent runs now (`Runs.isRunning`).
pub type IsRunning = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Whether `now` is `t` as it was read for its pull request: open and idle with the same one.
fn unchanged(now: &Task, t: &TaskRow) -> bool {
    matches!(now.status, Status::InReview | Status::NeedsAttention)
        && !now.running
        && !now.merging
        && now.pr_url == t.pr_url
}

pub struct MergedWatcher {
    pub prs: Arc<PrWatch>,
    pub worktrees: Arc<Worktrees>,
    pub areas: Arc<Areas>,
    is_running: Mutex<IsRunning>,
    /// The last error of each account and host, so a read that keeps failing is logged once.
    failing: Mutex<HashMap<String, String>>,
}

impl MergedWatcher {
    pub fn new(
        prs: Arc<PrWatch>,
        worktrees: Arc<Worktrees>,
        areas: Arc<Areas>,
        is_running: IsRunning,
    ) -> MergedWatcher {
        MergedWatcher {
            prs,
            worktrees,
            areas,
            is_running: Mutex::new(is_running),
            failing: Mutex::new(HashMap::new()),
        }
    }

    /// Whether a task's agent runs now: the runs area's, once the composition root has it.
    pub fn set_is_running(&self, f: IsRunning) {
        *self.is_running.lock().unwrap_or_else(|e| e.into_inner()) = f;
    }

    fn running(&self, id: &str) -> bool {
        let f = self
            .is_running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        f(id)
    }

    fn base(&self) -> &crate::task_base::TaskBase {
        &self.prs.base
    }

    /// Whether `t`'s agent or one of its reviewers is running.
    fn busy(&self, t: &TaskRow) -> bool {
        self.running(&t.id)
            || self
                .base()
                .reads
                .review_threads(&t.id)
                .iter()
                .any(|r| r.running || self.running(&r.id))
    }

    /// A change of `t` the board makes if it's as it was read: whether it was made.
    async fn change_if(
        &self,
        t: &TaskRow,
        columns: impl FnOnce(&Task) -> Option<TaskColumns> + Send,
    ) -> bool {
        let applied = Arc::new(Mutex::new(false));
        let set = applied.clone();
        let _ = self
            .areas
            .tasks_change(
                &t.id,
                move |now| {
                    let c = if unchanged(now, t) {
                        columns(now)
                    } else {
                        None
                    };
                    *set.lock().unwrap_or_else(|e| e.into_inner()) = c.is_some();
                    c
                },
                &Actor::Board,
            )
            .await;
        *applied.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn notice(&self, id: &str, level: Level, text: &str, detail: Option<&str>) {
        self.base().board.notice(id, level, text, detail);
    }

    /// `t`'s pull request was merged: move it to Done and remove its worktree. False if it changed meanwhile, or its
    /// agent started.
    async fn merged(&self, t: &TaskRow, target: &Target) -> bool {
        if self.busy(t) {
            return false;
        }
        let done = self
            .change_if(t, |_| {
                Some(TaskColumns {
                    status: Some(Status::Done),
                    resolution: Some(Some(Resolution::Done)),
                    attention_reason: Some(None),
                    waiting: Some(false),
                    ..Default::default()
                })
            })
            .await;
        if !done {
            return false;
        }
        self.notice(
            &t.id,
            Level::Info,
            &format!(
                "PR #{} was merged on GitHub, so the task is done.",
                target.number
            ),
            Some(&target.url()),
        );
        // 6.9: telemetry's `merge`, merged.
        if let Some(tel) = self.prs.db.telemetry() {
            tel.task_event(
                &t.id,
                huntaway_platform::telemetry::row(serde_json::json!({
                    "event": "merge", "outcome": "merged", "attrs": {"pr": target.number},
                })),
            );
        }
        match self.worktrees.remove_if_merged(&t.id, true).await {
            Err(e) => {
                let why = match e {
                    WorktreeError::Failed(f) => f.reason,
                    WorktreeError::TaskNotFound(n) => format!("task {} not found", n.id),
                    other => other.to_string(),
                };
                self.notice(
                    &t.id,
                    Level::Warning,
                    "The worktree couldn't be removed",
                    Some(&why),
                );
            }
            Ok(Removal::Kept { why }) if why != "it has no worktree" => {
                self.notice(
                    &t.id,
                    Level::Info,
                    &format!("The worktree was kept: {why}."),
                    None,
                );
            }
            Ok(_) => {}
        }
        true
    }

    /// `t`'s pull request was closed without being merged: flag it. False if it changed meanwhile.
    async fn closed(&self, t: &TaskRow, target: &Target) -> bool {
        let text = format!(
            "PR #{} was closed on GitHub without being merged",
            target.number
        );
        if t.status == huntaway_store::rows::json::Status::InReview {
            let reason = text.clone();
            let flagged = self
                .change_if(t, move |now| {
                    (now.status == Status::InReview).then(|| TaskColumns {
                        status: Some(Status::NeedsAttention),
                        attention_reason: Some(Some(reason)),
                        ..Default::default()
                    })
                })
                .await;
            if !flagged {
                return false;
            }
        }
        self.notice(
            &t.id,
            Level::Warning,
            &format!("{text}."),
            Some(&target.url()),
        );
        true
    }

    /// Act on `t`'s pull request being in `state`, if it wasn't at the last read; keep the state once acted on.
    async fn changed(&self, t: &TaskRow, target: &Target, state: &str) {
        let url = target.url();
        let db = &self.prs.db;
        let was = db.read(|c| rows::pr_state(c, &t.id, &url)).unwrap_or(None);
        if was.as_deref() == Some(state) {
            return;
        }
        let done = match state {
            "merged" => self.merged(t, target).await,
            "closed" => self.closed(t, target).await,
            _ => true,
        };
        if done {
            let now = now_timestamp();
            if let Err(e) = db.tx(|tx| rows::set_pr_state(tx, &t.id, &url, state, &now)) {
                tracing::error!(
                    module = "merge",
                    "task {}, pr {}: keeping its state: {e}",
                    t.id,
                    target.label()
                );
            }
        }
    }

    /// Read the candidates' pull requests and act on what changed.
    pub async fn check(&self) {
        let ids = self.prs.db.read(rows::with_open_prs).unwrap_or_default();
        // In the order listed (by project and number).
        let found: Vec<TaskRow> = ids
            .iter()
            .filter_map(|id| self.base().reads.task(id))
            .collect();
        // By account and host, then by pull request (tasks can share one).
        type Group = (Option<String>, String, Vec<(Target, Vec<TaskRow>)>);
        let mut groups: Vec<(String, Group)> = Vec::new();
        for t in found {
            if self.busy(&t) {
                continue;
            }
            let Some(target) = target_of_url(t.pr_url.as_deref()) else {
                continue;
            };
            let account = self.base().account(&t);
            // Not as an account on another host.
            if let Some(a) = account.as_deref().and_then(parse_account)
                && a.host != target.host
            {
                continue;
            }
            let key = format!(
                "{}\u{0}{}",
                account.clone().unwrap_or_default(),
                target.host
            );
            let g = match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, g)) => g,
                None => {
                    groups.push((key, (account, target.host.clone(), vec![])));
                    &mut groups.last_mut().expect("just pushed").1
                }
            };
            match g.2.iter_mut().find(|(p, _)| p.url() == target.url()) {
                Some((_, list)) => list.push(t),
                None => g.2.push((target, vec![t])),
            }
        }
        for (key, (account, host, prs)) in groups {
            for chunk in prs.chunks(CHUNK) {
                let targets: Vec<Target> = chunk.iter().map(|(t, _)| t.clone()).collect();
                let q = states_query(&targets);
                let read = match self
                    .prs
                    .graphql(account.as_deref(), &host, &q.query, &q.vars, &q.numbers)
                    .await
                {
                    Err(e) => Err(e.reason),
                    Ok(v) => states_of(&v, chunk.len()),
                };
                let read = match read {
                    Err(e) => {
                        let mut failing = self.failing.lock().unwrap_or_else(|p| p.into_inner());
                        if failing.get(&key) != Some(&e) {
                            tracing::warn!(
                                module = "merge",
                                "reading tasks' pull requests as {} on {host}: {e}",
                                account.as_deref().unwrap_or("gh's active account")
                            );
                            failing.insert(key.clone(), e);
                        }
                        break;
                    }
                    Ok(r) => r,
                };
                self.failing
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&key);
                for (j, (target, list)) in chunk.iter().enumerate() {
                    let Some(r) = read.get(j).cloned().flatten() else {
                        continue;
                    };
                    for t in list {
                        // The board shows how its checks stand.
                        if r.state == "open" {
                            self.prs.record_checks(&t.id, target, &r.head, &r.checks);
                        }
                        self.changed(t, target, &r.state).await;
                    }
                }
            }
        }
    }

    /// The loop: a check [`FIRST`] after the server starts, then [`POLL`] after each ends.
    pub fn spawn(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(FIRST).await;
            loop {
                me.check().await;
                tokio::time::sleep(POLL).await;
            }
        })
    }
}

//! The pull requests of tasks waiting in In review (apps/server/src/review/InReview.ts `sweep` and its watcher;
//! docs/plan/inventory/03-mcp.md 2.9; huntaway's mcp/pr_watch/in_review.rs). Fix broken checks, the other half of
//! InReview.ts, is `huntaway_git::github::fix_checks` with the server's `tasks.fixChecks`.
//!
//! While a task is in In review with a pull request, in a project that watches them (`watch_pull_requests`), the board
//! reads its pull request every [`REVIEW_POLL`], as a wait does (the same query, as the same GitHub account, with the
//! same record of what its agent has been told). News that the project wakes agents for, from a read while the agent is
//! idle, goes to the agent in one message, which starts its turn: the task goes back to In progress and, when the agent
//! finishes, to In review again. Nothing is read while the agent works or waits, the user has a message queued for it,
//! or the task is being reviewed. Only comments from people who can push to the repository wake the agent, and not
//! bots' nor its own account's; their text goes in untrusted-data tags. Comments alone wake it `COMMENT_WAKES` times in
//! a row at most. A merged or closed pull request isn't read again.
//!
//! Time is the service's clock in milliseconds ([`InReview::set_clock`]; the system's by default), so tests sweep "as
//! though n reads' time had gone by" without pausing tokio's clock, which would time gh's calls out at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use huntaway_board::Areas;
use huntaway_board::tasks::repo;
use huntaway_git::github::pr_watch::in_review::{COMMENT_WAKES, Wake, decide_wake, idle, woke};
use huntaway_git::github::pr_watch::pr::{CheckState, Pr};
use huntaway_git::github::pr_watch::target::target_of_url;
use huntaway_git::github::pr_watch::{GIVE_UP, PrWatch, Reader, backoff, read_row, write_row};
use huntaway_platform::db::Tx;
use huntaway_prompts::texts::pull_requests::{NewsFacts, comments_paused, wake_message};
use huntaway_protocol::contracts::{Status, Task, WatchPullRequests};
use huntaway_protocol::thread::NoticeLevel;
use huntaway_runs::queue::Outgoing;
use huntaway_runs::service::{Runs, RunsError};
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::pr_watch as watch_rows;
use huntaway_store::rows::task as task_rows;
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::Threads;
use tokio::task::{JoinHandle, JoinSet};

/// How often the pull request of a task in review is read, from when the board first sees the task there.
pub const REVIEW_POLL: Duration = Duration::from_secs(120);
/// How often the board looks for tasks in review whose pull request is due a read.
pub const REVIEW_TICK: Duration = Duration::from_secs(15);
/// How many pull requests are read at once.
const CONCURRENCY: usize = 4;

const POLL_MILLIS: i64 = REVIEW_POLL.as_millis() as i64;
/// A year: "not again" for a pull request that won't be read.
const NEVER: i64 = 365 * 24 * 3600 * 1000;

/// A boxed future, for the test hook.
pub type BoxFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;
/// For tests (`AfterLogs`): runs once a wake's logs are fetched, before the watcher checks the news still wakes the
/// agent (HA-53: the task may leave review, or its failures be sent by hand, while the logs come).
pub type AfterLogs = Arc<dyn Fn() -> BoxFuture + Send + Sync>;
/// The time now in milliseconds.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// A task in review whose pull request is watched.
#[derive(Debug, Clone)]
struct Watched {
    /// Its pull request, as the task has it.
    url: String,
    /// Made at its first read.
    reader: Option<Reader>,
    /// When it's next read (ms).
    next: i64,
    /// Reads (or wakes) that failed in a row.
    failures: u32,
}

pub struct InReview {
    areas: Arc<Areas>,
    prs: Arc<PrWatch>,
    runs: Arc<Runs>,
    threads: Arc<Threads>,
    readers: Arc<ThreadReaders>,
    watched: Mutex<HashMap<String, Watched>>,
    clock: Mutex<Clock>,
    after_logs: Mutex<Option<AfterLogs>>,
    me: Weak<InReview>,
}

fn system_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl InReview {
    pub fn new(
        areas: Arc<Areas>,
        prs: Arc<PrWatch>,
        runs: Arc<Runs>,
        threads: Arc<Threads>,
        readers: Arc<ThreadReaders>,
    ) -> Arc<InReview> {
        Arc::new_cyclic(|me| InReview {
            areas,
            prs,
            runs,
            threads,
            readers,
            watched: Mutex::new(HashMap::new()),
            clock: Mutex::new(Arc::new(system_millis)),
            after_logs: Mutex::new(None),
            me: me.clone(),
        })
    }

    /// For tests: the clock the sweeps read (milliseconds).
    pub fn set_clock(&self, clock: Clock) {
        *self.clock.lock().unwrap_or_else(|e| e.into_inner()) = clock;
    }

    /// For tests (`AfterLogs`): what runs once a wake's logs are read; None for nothing.
    pub fn set_after_logs(&self, hook: Option<AfterLogs>) {
        *self.after_logs.lock().unwrap_or_else(|e| e.into_inner()) = hook;
    }

    fn now(&self) -> i64 {
        let clock = self.clock.lock().unwrap_or_else(|e| e.into_inner()).clone();
        clock()
    }

    fn notice(&self, task: &str, level: NoticeLevel, text: &str, detail: Option<&str>) {
        if let Err(e) = self.threads.notice(task, level, text, detail) {
            tracing::debug!(module = "review", "task={task} a notice: {e}");
        }
    }

    /// The watcher: a sweep every [`REVIEW_TICK`], the first straight away. It runs until the handle is aborted.
    pub fn spawn(self: &Arc<Self>) -> JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                me.sweep().await;
                tokio::time::sleep(REVIEW_TICK).await;
            }
        })
    }

    /// One look at the tasks in review: read the pull requests that are due, and wake the agents they have news for.
    pub async fn sweep(&self) {
        // No agent could be woken.
        if self.areas.no_agents {
            return;
        }
        let listed = match self.areas.db.read(watch_rows::in_review) {
            Ok(l) => l,
            Err(e) => {
                tracing::error!(module = "review", "watching pull requests in review: {e}");
                return;
            }
        };
        let ids: Vec<String> = listed.iter().map(|(id, _)| id.clone()).collect();
        let found: HashMap<String, Task> = match self.areas.db.read(|c| repo::get_many(c, &ids)) {
            Ok(ts) => ts.into_iter().map(|t| (t.id.clone(), t)).collect(),
            Err(e) => {
                tracing::error!(module = "review", "watching pull requests in review: {e:?}");
                return;
            }
        };
        let now = self.now();
        let before = self
            .watched
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut kept: HashMap<String, Watched> = HashMap::new();
        let mut due: Vec<(Task, WatchPullRequests, Watched)> = vec![];
        for (id, mode) in &listed {
            let Some(task) = found.get(id) else { continue };
            let Ok(mode) = serde_json::from_value::<WatchPullRequests>(mode.clone().into()) else {
                continue;
            };
            let url = task.pr_url.clone().unwrap_or_default();
            // Those that moved on, or whose pull request changed, start over if they're back.
            let w = match before.get(id) {
                Some(was) if was.url == url => was.clone(),
                _ => Watched {
                    url,
                    reader: None,
                    next: now + POLL_MILLIS,
                    failures: 0,
                },
            };
            kept.insert(id.clone(), w.clone());
            if w.next > now || !idle(task) || self.runs.is_running(id) {
                continue;
            }
            due.push((task.clone(), mode, w));
        }
        let Some(me) = self.me.upgrade() else { return };
        let mut set = JoinSet::new();
        let mut checked = vec![];
        for (task, mode, w) in due {
            if set.len() >= CONCURRENCY
                && let Some(Ok(done)) = set.join_next().await
            {
                checked.push(done);
            }
            let me = me.clone();
            set.spawn(async move {
                let after = me.check(&task, mode, &w, now).await;
                (task.id, after)
            });
        }
        while let Some(done) = set.join_next().await {
            match done {
                Ok(done) => checked.push(done),
                Err(e) => {
                    tracing::error!(module = "review", "watching a pull request in review: {e}")
                }
            }
        }
        for (id, after) in checked {
            kept.insert(id, after);
        }
        *self.watched.lock().unwrap_or_else(|e| e.into_inner()) = kept;
    }

    /// A read (or wake) of `task`'s pull request failed with `e`: tried again later and later, and said in its thread
    /// once it has failed `GIVE_UP` times in a row.
    fn failed(&self, task: &Task, w: &Watched, now: i64, e: &str) -> Watched {
        let failures = w.failures + 1;
        tracing::warn!(
            module = "review",
            "task={} pr={} failures={failures}: watching a pull request in review: {e}",
            task.id,
            w.url
        );
        if failures as usize == GIVE_UP {
            let why = format!(
                "Watching its pull request while the task is in review failed {GIVE_UP} times in a row; still trying"
            );
            self.notice(&task.id, NoticeLevel::Warning, &why, Some(e));
        }
        Watched {
            failures,
            next: now + backoff(failures, REVIEW_POLL).as_millis() as i64,
            ..w.clone()
        }
    }

    /// Read the pull request of `task` (in review, in a project that watches them `mode`) and wake its agent if there's
    /// news for it.
    async fn check(&self, task: &Task, mode: WatchPullRequests, w: &Watched, now: i64) -> Watched {
        let mut next = now + POLL_MILLIS;
        let reader = match &w.reader {
            Some(r) => r.clone(),
            None => {
                let row = self.areas.db.read(|c| task_rows::get(c, &task.id));
                let Ok(Some(row)) = row else {
                    return Watched { next, ..w.clone() };
                };
                match self.prs.reader_for(&row, &w.url) {
                    Ok(r) => r,
                    Err(e) => {
                        // Not a pull request it can read: it isn't watched until it changes.
                        tracing::info!(
                            module = "review",
                            "task={} pr={}: not watching a pull request in review: {}",
                            task.id,
                            w.url,
                            e.reason
                        );
                        return Watched {
                            next: now + NEVER,
                            ..w.clone()
                        };
                    }
                }
            }
        };
        let pr = match self.prs.read(&reader).await {
            Ok(pr) => pr,
            Err(e) => return self.failed(task, w, now, &e.reason),
        };
        let key = reader.target.key();
        if pr.state != "open" {
            next = now + NEVER;
        } else {
            self.prs
                .record_checks(&task.id, &reader.target, &pr.head, &pr.checks);
        }
        let done = Watched {
            url: w.url.clone(),
            reader: Some(reader.clone()),
            next,
            failures: 0,
        };
        let Some(wake) = self.news_to_wake(&task.id, mode, &key, &pr) else {
            return done;
        };
        // The ends of the failed jobs' logs go with them, so the agent can start on the fix.
        let has = |e: &str| {
            wake.news
                .get("events")
                .and_then(|v| v.as_array())
                .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(e)))
        };
        let logs = if has("checks_failed") {
            let failed: Vec<_> = pr
                .checks
                .iter()
                .filter(|c| c.state == CheckState::Failed)
                .cloned()
                .collect();
            self.prs.failed_logs(&reader, &failed).await
        } else {
            vec![]
        };
        let hook = self
            .after_logs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(hook) = hook {
            hook().await;
        }
        // Fetching them takes a while: the news waits for the next read if the task moved on meanwhile.
        if !self.still_wakes(&task.id, &key, &wake.call) {
            return done;
        }
        let news: NewsFacts = match serde_json::from_value(wake.news.clone()) {
            Ok(n) => n,
            Err(e) => {
                tracing::error!(
                    module = "review",
                    "task={}: a pull request's news doesn't read: {e}",
                    task.id
                );
                return done;
            }
        };
        let sent = self
            .runs
            .send(&task.id, Outgoing::board(wake_message(&news, &logs)))
            .await;
        // Started meanwhile, say: the news waits for the next read.
        if let Err(e) = sent {
            let why = match &e {
                RunsError::Refused(r) => r.detail.clone(),
                RunsError::Board(_) => format!("task {} not found", task.id),
            };
            return Watched {
                reader: Some(reader),
                ..self.failed(task, w, now, &format!("couldn't wake the agent: {why}"))
            };
        }
        let at = now_timestamp();
        let comments_only = wake.comments_only;
        self.prs.told(&task.id, &key, &wake.call, |row| {
            woke(row, comments_only, &at)
        });
        done
    }

    /// What's news in `pr` (the pull request `key`) to wake the agent of `id` with, unless the task moved on or its agent
    /// started meanwhile: checked in the transaction that writes the row, so a wait can't start in between. What isn't
    /// news is stored as seen now, as for a wait.
    fn news_to_wake(&self, id: &str, mode: WatchPullRequests, key: &str, pr: &Pr) -> Option<Wake> {
        let before = self.prs.row(id, key);
        let user_wrote = match &before {
            Some(b) if b.comment_wakes > 0 => match &b.woke_at {
                Some(at) => self.readers.user_wrote_since(id, at).unwrap_or(false),
                None => false,
            },
            _ => false,
        };
        let call = format!("in_review:{}", uuid::Uuid::new_v4());
        let now = now_timestamp();
        let decided = self
            .areas
            .db
            .tx(|tx: &mut Tx<'_>| -> Result<_, huntaway_board::Fail> {
                let Some(t) = repo::get(tx, id)? else {
                    return Ok(None);
                };
                if t.status != Status::InReview || !idle(&t) {
                    return Ok(None);
                }
                let row = read_row(tx, id, key);
                let d = decide_wake(row.as_ref(), pr, mode, user_wrote, &call, &now);
                write_row(tx, id, key, &d.row, &now)?;
                Ok(Some(d))
            });
        let decided = match decided {
            Ok(d) => d?,
            Err(e) => {
                tracing::error!(
                    module = "review",
                    "task={id}: keeping what its agent was told: {e:?}"
                );
                return None;
            }
        };
        if decided.paused {
            self.notice(id, NoticeLevel::Info, &comments_paused(COMMENT_WAKES), None);
        }
        decided.wake
    }

    /// Whether the news kept as `call` still wakes the agent of `id`: the task is still in review on the pull request
    /// `key`, its agent is idle, and neither a wait nor Fix broken checks told it that news meanwhile.
    fn still_wakes(&self, id: &str, key: &str, call: &str) -> bool {
        if self.runs.is_running(id) {
            return false;
        }
        let Ok(Some(t)) = self.areas.db.read(|c| repo::get(c, id)) else {
            return false;
        };
        let on = target_of_url(t.pr_url.as_deref());
        if t.status != Status::InReview || !idle(&t) || on.is_none_or(|on| on.key() != key) {
            return false;
        }
        self.prs
            .row(id, key)
            .and_then(|r| r.pending)
            .is_some_and(|p| p.call_id == call && p.superseded != Some(true))
    }
}

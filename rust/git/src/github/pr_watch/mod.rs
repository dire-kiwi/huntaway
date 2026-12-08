//! Reading a task's pull request as its GitHub account, and what its agent has been told of it
//! (apps/server/src/github/PrWatch.ts; docs/plan/inventory/03-mcp.md 2.9). The pure parts are the submodules
//! (prWatch/*.ts); [`PrWatch`] is the service.
//!
//! A `wait` on a pull request ends on news about it that the agent hasn't been told yet. The board reads it with one
//! GraphQL query every `PrPoll` (and one more for each page of review threads past the first), as the task's GitHub
//! account, and never as another. A read that fails is tried again later and later ([`backoff`]), and after
//! [`GIVE_UP`] failures in a row the wait ends saying so. What the agent has been told is kept for its task
//! (`pr_watches`); each read of an open pull request also keeps how its checks stand on the task (`pr_checks`).

pub mod failed;
pub mod in_review;
pub mod merged;
pub mod pr;
pub mod seen;
pub mod target;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_platform::db::{Db, Tx};
use huntaway_prompts::texts::pull_requests::LogResult;
use huntaway_shared::gh::{account_name, parse_account};
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::json::AgentWait;
use huntaway_store::rows::pr_watch as rows;
use huntaway_store::rows::task::{self as task_rows, TaskRow};
use serde_json::Value;

use self::failed::{LOGS_MAX, board_checks, log_tail, same_checks, told_failures};
use self::pr::{
    ALWAYS, Check, EVENTS, Pr, THREAD_PAGES, compare, next_threads, obj_or_null, parse_pr, query,
    summary, threads_query, unreadable, with_threads,
};
use self::seen::{Pending, WatchRow, told_of, without_pending};
use self::target::{Target, parse_target, target_of, target_of_url};
use super::gh::{Gh, GhCallOptions, GhResult};
use crate::task_base::TaskBase;
use crate::worktree::remote::is_github_com;

/// The pull request couldn't be read, or isn't one this task's account can read (`PrUnreadable`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct PrUnreadable {
    pub reason: String,
}

fn unreadable_by(reason: impl Into<String>) -> PrUnreadable {
    PrUnreadable {
        reason: reason.into(),
    }
}

/// How often a wait's pull request is read.
pub const POLL: Duration = Duration::from_secs(60);
/// How many failed reads in a row end the wait.
pub const GIVE_UP: usize = 5;
/// How long a gh call for a read may take.
pub const GH_TIMEOUT: Duration = Duration::from_secs(60);

/// How long to wait before reading again after `failures` failed reads in a row, reading every `poll`.
pub fn backoff(failures: u32, poll: Duration) -> Duration {
    let every = poll.as_millis() as u64;
    Duration::from_millis((every * 2u64.pow(failures.min(4))).min(every * 10))
}

/// What a wait's `pull_request` and `pull_request_events` ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrRequest {
    pub target: Target,
    pub events: Vec<String>,
}

/// How a wait keeps its pull request (`storedPr`).
pub fn stored_pr(r: &PrRequest, news: Option<Value>) -> Value {
    let mut o = serde_json::Map::new();
    o.insert("url".into(), r.target.url().into());
    o.insert("repo".into(), r.target.repo().into());
    o.insert("number".into(), r.target.number.into());
    o.insert("events".into(), r.events.clone().into());
    if let Some(n) = news {
        o.insert("news".into(), n);
    }
    Value::Object(o)
}

/// A pull request to read, and the GitHub account to read it as (None: gh's active one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reader {
    pub target: Target,
    pub account: Option<String>,
}

/// Why gh failed, from what it printed.
pub fn gh_error(out: &GhResult) -> String {
    let mut err = super::js::js_trim(&out.stderr);
    while let Some(rest) = err.strip_prefix("gh: ") {
        err = rest;
    }
    format!("gh failed: {err}")
}

/// What `task`'s agent has been told about pull request `key`, read on the caller's connection or transaction.
pub fn read_row(c: &rusqlite::Connection, task: &str, key: &str) -> Option<WatchRow> {
    let text = rows::get(c, task, key).ok().flatten()?;
    match huntaway_protocol::json_text::from_str(&text) {
        Ok(row) => Some(row),
        Err(e) => {
            tracing::warn!(
                module = "github",
                "task={task} pr={key}: its pr_watches row doesn't read: {e}"
            );
            None
        }
    }
}

/// Keep `row` as what `task`'s agent has been told about pull request `key`, on the caller's transaction.
pub fn write_row(
    c: &rusqlite::Connection,
    task: &str,
    key: &str,
    row: &WatchRow,
    now: &str,
) -> huntaway_store::Result<()> {
    let text = serde_json::to_string(row)?;
    rows::put(c, task, key, &text, now)
}

/// `{ type: "task", task }` for the task as it is now, after the commit.
pub fn publish(tx: &mut Tx<'_>, id: &str) {
    match huntaway_board::tasks::repo::get(tx, id) {
        Ok(Some(t)) => match serde_json::to_value(&t) {
            Ok(v) => tx.emit("task", [("task".to_owned(), v)]),
            Err(e) => tracing::error!(module = "github", "task={id} encoding its event: {e}"),
        },
        Ok(None) => {}
        Err(e) => tracing::error!(
            module = "github",
            "task={id} reading it for its event: {e:?}"
        ),
    }
}

/// The task reads and writes [`PrWatch`] makes.
pub struct PrWatch {
    pub gh: Arc<Gh>,
    pub base: Arc<TaskBase>,
    pub db: Arc<Db>,
    poll: Mutex<Duration>,
}

impl PrWatch {
    pub fn new(gh: Arc<Gh>, base: Arc<TaskBase>) -> PrWatch {
        let db = base.reads.db.clone();
        PrWatch {
            gh,
            base,
            db,
            poll: Mutex::new(POLL),
        }
    }

    /// For tests (`PrPoll`): how often a wait's pull request is read.
    pub fn set_poll(&self, every: Duration) {
        *self.poll.lock().unwrap_or_else(|e| e.into_inner()) = every;
    }

    fn every(&self) -> Duration {
        *self.poll.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The host and `OWNER/REPO` of the repository `task`'s branch is pushed to, if it has one.
    async fn task_repo(&self, task: &TaskRow) -> Option<(String, String)> {
        let project = self.base.reads.project_of(task)?;
        let remote = self.base.remote_base(task, &project).await;
        let (host, owner_repo) = self
            .base
            .push_repo(&self.base.repo_of(&project), remote.as_deref())
            .await?;
        let host = if is_github_com(&host) {
            "github.com".to_owned()
        } else {
            host
        };
        Some((host, owner_repo))
    }

    /// The pull request (`pr`: a number or text) that `task`'s agent asked to wait on, and the news that ends the wait
    /// (`asked`: None for all of it; those named are added to `ALWAYS`).
    pub async fn request(
        &self,
        task: &TaskRow,
        pr: &Value,
        asked: Option<&[String]>,
    ) -> Result<PrRequest, PrUnreadable> {
        let events: Vec<String> = match asked {
            None => EVENTS.iter().map(|e| (*e).to_owned()).collect(),
            Some(asked) => {
                let mut evs: Vec<String> = ALWAYS.iter().map(|e| (*e).to_owned()).collect();
                for e in asked {
                    if !EVENTS.contains(&e.as_str()) {
                        return Err(unreadable_by(format!(
                            "pull_request_events takes {} (got \"{e}\")",
                            EVENTS.join(", ")
                        )));
                    }
                    if !evs.contains(e) {
                        evs.push(e.clone());
                    }
                }
                evs
            }
        };
        let given = match pr {
            Value::Number(n) => super::js::number(n),
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let def = self.task_repo(task).await;
        let t = parse_target(&given, def.as_ref().map(|(h, r)| (h.as_str(), r.as_str())))
            .map_err(unreadable_by)?;
        let account = self.base.account(task);
        if let Some(a) = account.as_deref().and_then(parse_account)
            && a.host != t.host
        {
            // Its host came from the task's remote, which may name it in a way that isn't GitHub's.
            if !super::js::js_trim(&given).starts_with("http") {
                return Err(unreadable_by(format!(
                    "this task's repository is pushed to {}, but its GitHub account {} is on {}: give the pull request's URL (https://{}/OWNER/REPO/pull/NUMBER)",
                    t.host,
                    account_name(&a),
                    a.host,
                    a.host
                )));
            }
            return Err(unreadable_by(format!(
                "{} is on {}, but this task's GitHub account {} is on {}, so it can't be read",
                t.label(),
                t.host,
                account_name(&a),
                a.host
            )));
        }
        Ok(PrRequest { target: t, events })
    }

    /// The reader of pull request `url` (a task's `pr_url`) as `task`'s GitHub account, unless that account can't
    /// read it.
    pub fn reader_for(&self, task: &TaskRow, url: &str) -> Result<Reader, PrUnreadable> {
        let target = parse_target(url, None).map_err(unreadable_by)?;
        let account = self.base.account(task);
        if let Some(a) = account.as_deref().and_then(parse_account)
            && a.host != target.host
        {
            return Err(unreadable_by(format!(
                "it's on {}, but the task's GitHub account {} is on {}",
                target.host,
                account_name(&a),
                a.host
            )));
        }
        Ok(Reader { target, account })
    }

    /// The reader of a pull request a wait watches, as its task's GitHub account.
    pub fn reader_of(&self, task: &TaskRow, target: Target) -> Reader {
        Reader {
            target,
            account: self.base.account(task),
        }
    }

    /// A GraphQL query's answer, as `account` on `host`, with string `vars` and number `numbers`.
    pub async fn graphql(
        &self,
        account: Option<&str>,
        host: &str,
        query: &str,
        vars: &[(String, String)],
        numbers: &[(String, i64)],
    ) -> Result<Value, PrUnreadable> {
        let mut args = vec![
            "api".to_owned(),
            "graphql".to_owned(),
            "-f".to_owned(),
            format!("query={query}"),
        ];
        for (k, v) in vars {
            args.push("-f".into());
            args.push(format!("{k}={v}"));
        }
        for (k, n) in numbers {
            args.push("-F".into());
            args.push(format!("{k}={n}"));
        }
        if host != "github.com" {
            args.push("--hostname".into());
            args.push(host.to_owned());
        }
        let out = self
            .gh
            .gh(
                &args,
                &GhCallOptions::as_account(account.map(str::to_owned), GH_TIMEOUT),
            )
            .await
            .map_err(|e| unreadable_by(e.message))?;
        // gh prints GraphQL errors' answer too, and exits with 1.
        if let Ok(v) = huntaway_protocol::json_text::from_str::<Value>(&out.stdout)
            && obj_or_null(Some(&v)).is_some()
        {
            return Ok(v);
        }
        Err(unreadable_by(gh_error(&out)))
    }

    /// One query for the pull request at `reader`, with `after` for a page of its review threads.
    async fn query_for(
        &self,
        reader: &Reader,
        q: &str,
        after: Option<&str>,
    ) -> Result<Value, PrUnreadable> {
        let t = &reader.target;
        let mut vars = vec![
            ("owner".to_owned(), t.owner.clone()),
            ("name".to_owned(), t.name.clone()),
        ];
        if let Some(a) = after {
            vars.push(("after".into(), a.to_owned()));
        }
        self.graphql(
            reader.account.as_deref(),
            &t.host,
            q,
            &vars,
            &[("number".to_owned(), t.number)],
        )
        .await
    }

    /// The pull request as GitHub has it now.
    pub async fn read(&self, reader: &Reader) -> Result<Pr, PrUnreadable> {
        let mut v = self.query_for(reader, &query(), None).await?;
        for _ in 1..THREAD_PAGES {
            let Some(after) = next_threads(&v) else { break };
            let page = self
                .query_for(reader, &threads_query(), Some(&after))
                .await?;
            v = with_threads(&v, &page).map_err(unreadable_by)?;
        }
        parse_pr(&v).map_err(unreadable_by)
    }

    /// Keep how the checks of `id`'s pull request `target` stood at a read (its head commit `head`'s `checks`) on
    /// the task, so the board shows them: unless the task's pull request is another one now, and only if they changed.
    pub fn record_checks(&self, id: &str, target: &Target, head: &str, checks: &[Check]) {
        let now = now_timestamp();
        let done = self.db.tx(|tx| -> huntaway_store::Result<()> {
            let Some(mut task) = task_rows::get(tx, id)? else {
                return Ok(());
            };
            // Unless the task's pull request is another one now.
            let on = target_of_url(task.pr_url.as_deref());
            if on.is_none_or(|on| on.key() != target.key()) {
                return Ok(());
            }
            let fresh = board_checks(&target.url(), head, checks, &now);
            let was: Option<huntaway_protocol::contracts::PrChecks> = task
                .pr_checks
                .as_ref()
                .and_then(|c| serde_json::to_value(c).ok())
                .and_then(|v| serde_json::from_value(v).ok());
            if same_checks(was.as_ref(), Some(&fresh)) {
                return Ok(());
            }
            task.pr_checks = Some(serde_json::from_value(serde_json::to_value(&fresh)?)?);
            task.updated_at = now.clone();
            task_rows::update(tx, &task)?;
            publish(tx, id);
            Ok(())
        });
        if let Err(e) = done {
            tracing::error!(
                module = "github",
                "task={id}: keeping its pull request's checks: {e}"
            );
        }
    }

    /// Read the pull request and see what's news to `id`'s agent since it was last told (`wanted` only). What isn't
    /// news is stored as seen now; news, for the call `call` to report, is stored apart until it does (`delivered`).
    pub async fn poll(
        &self,
        id: &str,
        call: &str,
        wanted: &[String],
        reader: &Reader,
    ) -> Result<Option<Value>, PrUnreadable> {
        let pr = self.read(reader).await?;
        if pr.state == "open" {
            self.record_checks(id, &reader.target, &pr.head, &pr.checks);
        }
        let key = reader.target.key();
        let now = now_timestamp();
        self.db
            .tx(|tx| -> huntaway_store::Result<Option<Value>> {
                let row = read_row(tx, id, &key);
                let found = compare(row.as_ref().map(|r| &r.seen), &pr, wanted, true);
                let kept = without_pending(&row.unwrap_or_default());
                let next = WatchRow {
                    seen: found.quiet,
                    pending: found.news.as_ref().map(|n| Pending {
                        call_id: call.to_owned(),
                        told: n.told.clone(),
                        superseded: None,
                    }),
                    last: Some(summary(&pr)),
                    polled_at: now.clone(),
                    ..kept
                };
                write_row(tx, id, &key, &next, &now)?;
                Ok(found.news.map(|n| n.news))
            })
            .map_err(|e| unreadable_by(format!("database: {e}")))
    }

    /// Keep `news` on the wait `call` (if it's still waiting and has none), which ends it.
    fn record(&self, id: &str, call: &str, news: Value) {
        let now = now_timestamp();
        let done = self.db.tx(|tx| -> huntaway_store::Result<()> {
            let Some(mut task) = task_rows::get(tx, id)? else {
                return Ok(());
            };
            let Some(w) = task.agent_wait.as_mut() else {
                return Ok(());
            };
            if w.call_id != call {
                return Ok(());
            }
            let Some(pr) = w.pull_request.as_mut() else {
                return Ok(());
            };
            if pr.news.is_some() {
                return Ok(());
            }
            pr.news = Some(news);
            task.updated_at = now;
            task_rows::update(tx, &task)?;
            publish(tx, id);
            Ok(())
        });
        if let Err(e) = done {
            tracing::error!(module = "github", "task={id}: keeping a wait's news: {e}");
        }
    }

    /// Read the pull request a stored wait watches (straight away with `read_now`, a wait carried on after a restart;
    /// else after the poll), then every poll, until there's news, which it records on the wait, or it has failed
    /// [`GIVE_UP`] times in a row. Dropping the future stores nothing more.
    pub async fn watch(&self, task: &TaskRow, wait: &AgentWait, read_now: bool) {
        let Some(pr) = &wait.pull_request else { return };
        if pr.news.is_some() {
            return;
        }
        let Some(target) = target_of(&pr.repo, pr.number) else {
            return;
        };
        let reader = self.reader_of(task, target.clone());
        let every = self.every();
        let events: Vec<String> = pr.events.iter().map(|e| e.as_str().to_owned()).collect();
        let mut failures = 0usize;
        let mut next = if read_now { Duration::ZERO } else { every };
        loop {
            tokio::time::sleep(next).await;
            match self.poll(&task.id, &wait.call_id, &events, &reader).await {
                Err(e) => {
                    failures += 1;
                    tracing::warn!(
                        module = "github",
                        "task={} pr={} failures={failures}: reading a pull request: {}",
                        task.id,
                        target.label(),
                        e.reason
                    );
                    if failures >= GIVE_UP {
                        self.record(
                            &task.id,
                            &wait.call_id,
                            unreadable(
                                &target.label(),
                                target.number,
                                &target.url(),
                                GIVE_UP,
                                &e.reason,
                            ),
                        );
                        return;
                    }
                    next = backoff(failures as u32, every);
                }
                Ok(Some(news)) => {
                    self.record(&task.id, &wait.call_id, news);
                    return;
                }
                Ok(None) => {
                    failures = 0;
                    next = every;
                }
            }
        }
    }

    /// The news `call` found about pull request `key` has reached `id`'s agent, if it's still the news kept: `also`
    /// changes the row with it.
    pub fn told(&self, id: &str, key: &str, call: &str, also: impl FnOnce(WatchRow) -> WatchRow) {
        let now = now_timestamp();
        let done = self.db.tx(|tx| -> huntaway_store::Result<()> {
            let Some(row) = read_row(tx, id, key) else {
                return Ok(());
            };
            if let Some(next) = told_of(&row, call, also) {
                write_row(tx, id, key, &next, &now)?;
            }
            Ok(())
        });
        if let Err(e) = done {
            tracing::error!(
                module = "github",
                "task={id}: keeping what its agent was told: {e}"
            );
        }
    }

    /// The news the wait `call` found on its pull request (`repo`, `number`) has reached the agent: it's been told.
    pub fn delivered(&self, id: &str, call: &str, repo: &str, number: i64) {
        if let Some(t) = target_of(repo, number) {
            self.told(id, &t.key(), call, |r| r);
        }
    }

    /// What the last read of the pull request (`repo`, `number`) for `id` found, with when, for a wait that ended
    /// otherwise.
    pub fn last(&self, id: &str, repo: &str, number: i64) -> Value {
        let Some(t) = target_of(repo, number) else {
            return Value::Null;
        };
        let Some(row) = self.row(id, &t.key()) else {
            return Value::Null;
        };
        let mut out = match row.last {
            Some(Value::Object(o)) => o,
            _ => serde_json::Map::new(),
        };
        out.insert("read_at".into(), Value::String(row.polled_at));
        Value::Object(out)
    }

    /// The ends of the logs of `checks`' failed steps, by index, for those that are GitHub Actions jobs (`LOGS_MAX`
    /// at most), read with `gh run view --log-failed` as the reader's account: None for the others.
    pub async fn failed_logs(&self, reader: &Reader, checks: &[Check]) -> Vec<Option<LogResult>> {
        let mut logs: Vec<Option<LogResult>> = Vec::new();
        for c in checks {
            let Some(job) = c.job else {
                logs.push(None);
                continue;
            };
            if logs.iter().filter(|l| l.is_some()).count() >= LOGS_MAX {
                logs.push(None);
                continue;
            }
            let args = vec![
                "run".to_owned(),
                "view".to_owned(),
                "--job".to_owned(),
                job.to_string(),
                "--log-failed".to_owned(),
                "-R".to_owned(),
                reader.target.repo(),
            ];
            let out = self
                .gh
                .gh(
                    &args,
                    &GhCallOptions::as_account(reader.account.clone(), GH_TIMEOUT),
                )
                .await;
            logs.push(Some(match out {
                Err(e) => LogResult::Unreadable { error: e.message },
                Ok(o) if o.code != Some(0) => LogResult::Unreadable {
                    error: gh_error(&o),
                },
                Ok(o) => LogResult::Log {
                    text: log_tail(&o.stdout),
                },
            }));
        }
        logs
    }

    /// `pr`'s failed checks were sent to `id`'s agent by hand: they're not news to it any more.
    pub fn told_failures(&self, id: &str, key: &str, pr: &Pr) {
        let now = now_timestamp();
        let done = self.db.tx(|tx| -> huntaway_store::Result<()> {
            let row = read_row(tx, id, key);
            write_row(tx, id, key, &told_failures(row.as_ref(), pr), &now)
        });
        if let Err(e) = done {
            tracing::error!(
                module = "github",
                "task={id}: keeping what its agent was told: {e}"
            );
        }
    }

    /// What `id`'s agent has been told about pull request `key`, and the read kept with it.
    pub fn row(&self, id: &str, key: &str) -> Option<WatchRow> {
        self.db
            .read(|c| Ok::<_, rusqlite::Error>(read_row(c, id, key)))
            .ok()
            .flatten()
    }

    /// Keep `row` as what `id`'s agent has been told about pull request `key`.
    pub fn put_row(&self, id: &str, key: &str, row: &WatchRow) {
        let now = now_timestamp();
        if let Err(e) = self.db.tx(|tx| write_row(tx, id, key, row, &now)) {
            tracing::error!(
                module = "github",
                "task={id}: keeping what its agent was told: {e}"
            );
        }
    }
}

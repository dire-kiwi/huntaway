//! Reading a task's pull request as its GitHub account, and what its agent has been told of it.
//!
//! What the agent has been told is kept with the task, across its waits and the server's restarts. News counts as told
//! once a call gave it to the agent: until then it is kept apart (`Pending`), and stays news for the next one.

use std::time::Duration;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::accounts::Account;
use super::failed::{board_checks, log_tail, same_checks};
use super::gh::{Call, gh};
use super::pr::{self, ALWAYS, Check, EVENTS, News, Pr, QUERY, Seen, Summary, THREADS, compare, parse_pr, unreadable};
use super::target::{Target, of_url, of_wait, parse_target};
use crate::app::{App, Inner};
use crate::contract::types::{Task, WaitPr};
use crate::error::Res;
use crate::git::base::{account, project_of, remote_base};
use crate::git::remote::{is_github, push_repo};
use crate::git::run::Tried;
use crate::platform::db::Tx;
use crate::platform::json;
use crate::platform::proc::Out;
use crate::platform::row::{Cols, Rows};
use crate::platform::text::secs;
use crate::platform::time;
use crate::prompts::pull_requests::Log;
use crate::tasks::repo::{self, Edit, put};
use crate::warn;

/// How often a wait's pull request is read, and how many failed reads in a row end the wait.
const POLL: Duration = secs(60);
const GIVE_UP: u32 = 5;
/// The most pages of review threads (100 each) a read goes through.
const THREAD_PAGES: usize = 10;
/// The most failed jobs whose logs a message gives.
const LOGS_MAX: usize = 5;

fn is_false(b: &bool) -> bool {
    !b
}
/// What a call found and hasn't given to the agent yet: what it will have been told once it has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub call_id: String,
    pub told: Seen,
    /// The failures in a wake's news were sent by hand before the wake was: it isn't sent then.
    #[serde(default, skip_serializing_if = "is_false")]
    pub superseded: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Watched {
    pub seen: Seen,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
    /// What the last read found, and when.
    pub last: Option<Summary>,
    pub polled_at: String,
    /// How many times in a row comments alone woke the agent while its task was in review, when they last did, and
    /// whether they stopped doing so.
    pub comment_wakes: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub woke_at: Option<String>,
    pub comments_paused: bool,
}

pub fn watched(c: &Connection, task: &str, key: &str) -> Res<Option<Watched>> {
    #[derive(Deserialize)]
    struct Row {
        state: Value,
    }
    let row: Option<Row> = c.row("SELECT state FROM pr_watches WHERE task_id = ?1 AND pr = ?2", [task, key])?;
    Ok(row.and_then(|r| serde_json::from_value(r.state).ok()))
}
pub fn keep(c: &Connection, task: &str, key: &str, row: &Watched) -> Res<()> {
    let cols = Cols::new().set("task_id", task).set("pr", key).json("state", row).set("updated_at", time::now());
    c.run("DELETE FROM pr_watches WHERE task_id = ?1 AND pr = ?2", [task, key])?;
    c.insert("pr_watches", &cols)
}

/// A pull request to read, and the GitHub account to read it as (none: gh's active one).
#[derive(Clone, Debug, PartialEq)]
pub struct Reader {
    pub target: Target,
    pub account: Option<String>,
}

pub fn gh_error(out: &Out) -> String {
    let mut said = out.stderr.trim();
    while let Some(rest) = said.strip_prefix("gh: ") {
        said = rest;
    }
    format!("gh failed: {said}")
}

/// Where the task's branch is pushed: the host and `OWNER/REPO`.
async fn own_repo(app: &Inner, task: &Task) -> Res<Option<(String, String)>> {
    let Some(project) = app.read(|t| project_of(t, task))? else { return Ok(None) };
    let base = remote_base(app, task, &project).await?;
    let found = push_repo(app, &app.config.expand(&project.repo_path), base.as_deref()).await;
    Ok(found.map(|(host, repo)| (if is_github(&host) { "github.com".to_owned() } else { host }, repo)))
}

/// The pull request an agent asked to wait on, and what ends the wait: what it named is added to what always does.
pub async fn request(app: &Inner, task: &Task, given: &str, events: Option<&[String]>) -> Res<Tried<(Target, Vec<&'static str>)>> {
    let mut wanted: Vec<&'static str> = if events.is_some() { ALWAYS.to_vec() } else { EVENTS.to_vec() };
    for e in events.unwrap_or_default() {
        let Some(known) = EVENTS.iter().find(|k| *k == e) else {
            return Ok(Err(format!("pull_request_events takes {} (got \"{e}\")", EVENTS.join(", "))));
        };
        if !wanted.contains(known) {
            wanted.push(known);
        }
    }
    let own = own_repo(app, task).await?;
    let target = match parse_target(given, own.as_ref().map(|(h, r)| (h.as_str(), r.as_str()))) {
        Ok(target) => target,
        Err(why) => return Ok(Err(why)),
    };
    if let Some(a) = account(app, task)?.as_deref().and_then(Account::parse).filter(|a| a.host != target.host) {
        return Ok(Err(if given.trim().starts_with("http") {
            format!("{} is on {}, but this task's GitHub account {} is on {}, so it can't be read", target.label(), target.host, a.name(), a.host)
        } else {
            // Its host came from the task's remote, which may name it in a way that isn't GitHub's.
            format!(
                "this task's repository is pushed to {}, but its GitHub account {} is on {}: give the pull request's URL (https://{}/OWNER/REPO/pull/NUMBER)",
                target.host,
                a.name(),
                a.host,
                a.host
            )
        }));
    }
    Ok(Ok((target, wanted)))
}
/// How a wait keeps its pull request.
pub fn stored(target: &Target, events: &[&str]) -> WaitPr {
    let events = events.iter().filter_map(|e| serde_json::from_value(json!(e)).ok()).collect();
    WaitPr { url: target.url(), repo: target.repo(), number: target.number, events, news: None }
}

/// The reader of a task's pull request, unless its account can't read it.
pub fn reader_for(app: &Inner, task: &Task, url: &str) -> Res<Tried<Reader>> {
    let target = match parse_target(url, None) {
        Ok(target) => target,
        Err(why) => return Ok(Err(why)),
    };
    let account = account(app, task)?;
    if let Some(a) = account.as_deref().and_then(Account::parse).filter(|a| a.host != target.host) {
        return Ok(Err(format!("it's on {}, but the task's GitHub account {} is on {}", target.host, a.name(), a.host)));
    }
    Ok(Ok(Reader { target, account }))
}

/// A GraphQL query's answer, with text and number variables.
pub async fn graphql(app: &Inner, account: Option<&str>, host: &str, query: &str, vars: &[(&str, &str)], numbers: &[(&str, i64)]) -> Tried<Value> {
    let mut args = vec!["api".to_owned(), "graphql".into(), "-f".into(), format!("query={query}")];
    args.extend(vars.iter().flat_map(|(k, v)| ["-f".to_owned(), format!("{k}={v}")]));
    args.extend(numbers.iter().flat_map(|(k, n)| ["-F".to_owned(), format!("{k}={n}")]));
    if host != "github.com" {
        args.extend(["--hostname".to_owned(), host.to_owned()]);
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = gh(app, &args, Call { account, ..Call::default() }).await?;
    // gh prints the answer of a query with errors too, and exits with 1.
    json::from_str(&out.stdout).ok().filter(Value::is_object).ok_or_else(|| gh_error(&out))
}

/// The pull request as GitHub has it now.
pub async fn read(app: &Inner, reader: &Reader) -> Tried<Pr> {
    let t = &reader.target;
    let ask = async |query: &str, after: Option<&str>| {
        let mut vars = vec![("owner", t.owner.as_str()), ("name", &t.name)];
        vars.extend(after.map(|a| ("after", a)));
        graphql(app, reader.account.as_deref(), &t.host, query, &vars, &[("number", t.number)]).await
    };
    let mut v = ask(QUERY, None).await?;
    for _ in 1..THREAD_PAGES {
        let Some(after) = pr::next_threads(&v) else { break };
        pr::add_threads(&mut v, &ask(THREADS, Some(&after)).await?)?;
    }
    parse_pr(&v)
}

/// Keeps how a pull request's checks stand on its task, for the board, when they changed.
pub fn record_checks(t: &Tx<'_>, task: &str, target: &Target, head: &str, checks: &[Check]) -> Res<()> {
    let Some(task) = repo::get(t, task)? else { return Ok(()) };
    if of_url(task.pr_url.as_deref()).is_none_or(|on| on.key() != target.key()) {
        return Ok(());
    }
    let now = time::now();
    let fresh = board_checks(&target.url(), head, checks, &now);
    if task.pr_checks.as_ref().is_some_and(|was| same_checks(was, &fresh)) {
        return Ok(());
    }
    let mut edit = Edit::of(&task);
    put!(edit.pr_checks = Some(fresh));
    repo::told(t, &repo::commit(t, &task.id, &edit, &now)?);
    Ok(())
}

/// Reads the pull request for a wait, and what is news to the agent since it was last told: that is kept for the call
/// until it gives it.
pub async fn poll(app: &Inner, task: &str, call: &str, events: &[&str], reader: &Reader) -> Tried<Option<News>> {
    let pr = read(app, reader).await?;
    let key = reader.target.key();
    app.tx(|t| {
        if pr.state == "open" {
            record_checks(t, task, &reader.target, &pr.head, &pr.checks)?;
        }
        let row = watched(t, task, &key)?;
        let found = compare(row.as_ref().map(|r| &r.seen), &pr, events, true);
        let (news, told) = found.news.unzip();
        let pending = told.map(|told| Pending { call_id: call.to_owned(), told, superseded: false });
        let last = Some(pr::summary(&pr));
        keep(t, task, &key, &Watched { seen: found.quiet, pending, last, polled_at: time::now(), ..row.unwrap_or_default() })?;
        Ok(news)
    })
    .map_err(|e| e.text())
}

/// Keeps news on the wait of a call, which ends it, if it still waits and has none.
fn record(app: &Inner, task: &str, call: &str, news: &News) -> Res<()> {
    app.tx(|t| {
        let Some(task) = repo::get(t, task)? else { return Ok(()) };
        let Some(mut wait) = task.agent_wait.clone().filter(|w| w.call_id == call) else { return Ok(()) };
        let Some(pr) = wait.pull_request.as_mut().filter(|pr| pr.news.is_none()) else { return Ok(()) };
        pr.news = Some(json!(news));
        let mut edit = Edit::of(&task);
        put!(edit.agent_wait = Some(wait));
        repo::told(t, &repo::commit(t, &task.id, &edit, &time::now())?);
        Ok(())
    })
}

/// Reads the pull request a task waits on every minute (at once for a wait carried on after a restart), until there is
/// news or it couldn't be read again and again: the wait gets that.
pub async fn watch(app: &App, task: &Task, read_now: bool) -> Res<()> {
    let Some(wait) = &task.agent_wait else { return Ok(()) };
    let Some(pr) = wait.pull_request.as_ref().filter(|pr| pr.news.is_none()) else { return Ok(()) };
    let Some(target) = of_wait(pr) else { return Ok(()) };
    let reader = Reader { target, account: account(app, task)? };
    let events: Vec<&str> = pr.events.iter().map(|e| e.as_str()).collect();
    let mut failures = 0;
    if !read_now {
        tokio::time::sleep(POLL).await;
    }
    loop {
        let next = match poll(app, &task.id, &wait.call_id, &events, &reader).await {
            Ok(Some(news)) => return record(app, &task.id, &wait.call_id, &news),
            Ok(None) => {
                failures = 0;
                POLL
            }
            Err(why) => {
                failures += 1;
                warn!("github", "reading {} for task {} failed, {failures} in a row: {why}", reader.target.label(), task.id);
                if failures >= GIVE_UP {
                    return record(app, &task.id, &wait.call_id, &unreadable(&reader.target, GIVE_UP, &why));
                }
                POLL * 2u32.pow(failures).min(10)
            }
        };
        tokio::time::sleep(next).await;
    }
}

/// The news a call found has reached the agent, if it is still what is kept for it. Whether it was.
pub fn told(t: &Tx<'_>, task: &str, key: &str, call: &str, also: impl FnOnce(&mut Watched)) -> Res<bool> {
    let Some(mut row) = watched(t, task, key)? else { return Ok(false) };
    let Some(pending) = row.pending.take().filter(|p| p.call_id == call) else { return Ok(false) };
    row.seen = pending.told;
    also(&mut row);
    keep(t, task, key, &row)?;
    Ok(true)
}
/// The same for a wait's.
pub fn delivered(t: &Tx<'_>, task: &str, call: &str, pr: &WaitPr) -> Res<()> {
    match of_wait(pr) {
        Some(target) => told(t, task, &target.key(), call, |_| {}).map(drop),
        None => Ok(()),
    }
}
/// What the last read found, with when, for a wait that ended otherwise.
pub fn last(c: &Connection, task: &str, pr: &WaitPr) -> Res<Value> {
    let Some(target) = of_wait(pr) else { return Ok(Value::Null) };
    let Some(row) = watched(c, task, &target.key())? else { return Ok(Value::Null) };
    let mut found = row.last.map_or_else(|| json!({}), |l| json!(l));
    found["read_at"] = row.polled_at.into();
    Ok(found)
}

/// The ends of failed checks' logs, in their order, of those that are GitHub Actions jobs.
pub async fn failed_logs(app: &Inner, reader: &Reader, checks: &[&Check]) -> Vec<Log> {
    let mut logs: Vec<Log> = vec![];
    for c in checks {
        let read = logs.iter().flatten().count();
        let Some(job) = c.job.filter(|_| read < LOGS_MAX) else {
            logs.push(None);
            continue;
        };
        let (job, repo) = (job.to_string(), reader.target.repo());
        let args = ["run", "view", "--job", &job, "--log-failed", "-R", &repo];
        logs.push(Some(match gh(app, &args, Call { account: reader.account.as_deref(), ..Call::default() }).await {
            Ok(out) if out.ok() => Ok(log_tail(&out.stdout)),
            Ok(out) => Err(gh_error(&out)),
            Err(why) => Err(why),
        }));
    }
    logs
}

/// A pull request's failed checks were sent to the agent by hand: they aren't news to it any more, nor in what was found
/// and not told yet. A wake that is still getting their logs isn't sent with them again.
pub fn told_failures(t: &Tx<'_>, task: &str, key: &str, pr: &Pr) -> Res<()> {
    let row = watched(t, task, key)?;
    let told = |seen: Option<&Seen>| {
        let found = compare(seen, pr, &["checks_failed"], false);
        found.news.map_or(found.quiet, |(_, told)| told)
    };
    let seen = told(row.as_ref().map(|r| &r.seen));
    let mut row = row.unwrap_or_default();
    row.seen = seen;
    if let Some(p) = &mut row.pending {
        p.told = told(Some(&p.told));
        p.superseded |= p.call_id.starts_with("in_review:");
    }
    keep(t, task, key, &row)
}

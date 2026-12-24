//! The pull requests of tasks in review: their failed checks, conflicts and maintainers' comments wake the agent, when
//! the project has that done (`watch_pull_requests`), and the user can have failed checks sent to it.

use std::collections::HashMap;
use std::time::Duration;

use futures_util::{StreamExt, stream};
use rusqlite::Connection;
use serde::Deserialize;

use super::say;
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Res, conflict, invalid};
use crate::github::pr::{CheckState, News, Pr, compare, failed_checks, summary};
use crate::github::target::of_url;
use crate::github::watch::{self, Pending, Reader, Watched, failed_logs, keep, reader_for, record_checks, told, told_failures, watched};
use crate::platform::row::Rows;
use crate::platform::text::{secs, some, uuid};
use crate::platform::time;
use crate::prompts::pull_requests::{comments_paused, fix_checks as fix_checks_text, wake as wake_text};
use crate::runs::{self, queue::Outgoing, run};
use crate::tasks::repo;
use crate::threads::readers;
use crate::{error, info, tasks, warn};

/// How many times in a row news of comments alone wakes an agent. After that they wait for the user to write to it, so
/// a bot or a reply loop can't keep it working.
const COMMENT_WAKES: i64 = 10;
/// After how many failures in a row the thread says so.
const GIVE_UP: u32 = 5;
const TICK: Duration = secs(15);
const POLL: i64 = 120_000;
const NEVER: i64 = 365 * 24 * 3600 * 1000;

const fn wake_events(mode: WatchPullRequests) -> &'static [&'static str] {
    match mode {
        WatchPullRequests::All => &["checks_failed", "conflicts", "comments"],
        WatchPullRequests::Failures => &["checks_failed", "conflicts"],
        WatchPullRequests::Off => &[],
    }
}

/// Whether the task's agent does nothing and has nothing to do, so that news would wake it.
fn idle(t: &Task) -> bool {
    let busy = t.running || t.waiting || t.merging || t.agent_wait.is_some() || !t.steering.is_empty();
    let queued = t.queued_message.as_deref().and_then(some).is_some();
    t.session_id.is_some() && !busy && !queued && t.review.as_ref().is_none_or(|r| r.state != ReviewState::Running)
}

struct Wake {
    news: News,
    call: String,
    comments_only: bool,
}
/// What a read of the pull request does to the record of what the agent knows of it: the record, what wakes the agent,
/// and whether comments stopped doing so with it.
fn decide(row: Option<Watched>, read: &Pr, mode: WatchPullRequests, user_wrote: bool, call: String, now: &str) -> (Watched, Option<Wake>, bool) {
    let first = row.is_none();
    let mut row = row.unwrap_or_default();
    // On a public repository anyone can comment, and a wake starts the agent with no one watching. Others' comments
    // stay news for a wait, which the agent chose to make. A first read counts them as seen with the rest.
    let mut pr = read.clone();
    pr.remarks.retain(|r| first || (!r.bot && r.by_maintainer()));
    let found = compare((!first).then_some(&row.seen), &pr, wake_events(mode), false);
    if row.comment_wakes > 0 && row.woke_at.is_some() && user_wrote {
        (row.comment_wakes, row.comments_paused) = (0, false);
    }
    (row.seen, row.last, row.polled_at) = (found.quiet, Some(summary(read)), now.into());
    // Being merged or closed isn't for the agent to deal with.
    let Some((news, told)) = found.news.filter(|_| pr.state == "open") else { return (row, None, false) };
    let comments_only = news.events == ["comments"];
    if comments_only && row.comment_wakes >= COMMENT_WAKES {
        let paused = !std::mem::replace(&mut row.comments_paused, true);
        return (row, None, paused);
    }
    row.pending = Some(Pending { call_id: call.clone(), told, superseded: false });
    (row, Some(Wake { news, call, comments_only }), false)
}

/// A pull request being watched here, and when it is read next.
#[derive(Clone)]
pub struct Looked {
    url: String,
    reader: Option<Reader>,
    next: i64,
    failures: u32,
}
pub type Seen = HashMap<String, Looked>;

fn news(app: &App, id: &str, mode: WatchPullRequests, key: &str, pr: &Pr) -> Res<Option<Wake>> {
    let (wake, paused) = app.tx(|t| {
        let quiet = |x: &Task| x.status == Status::InReview && idle(x);
        if !repo::get(t, id)?.is_some_and(|x| quiet(&x)) {
            return Ok((None, false));
        }
        let before = watched(t, id, key)?;
        let wrote = match before.as_ref().filter(|b| b.comment_wakes > 0).and_then(|b| b.woke_at.as_deref()) {
            Some(woke) => readers::user_wrote_since(t, id, woke)?,
            None => false,
        };
        let (row, wake, paused) = decide(before, pr, mode, wrote, format!("in_review:{}", uuid()), &time::now());
        keep(t, id, key, &row)?;
        Ok((wake, paused))
    })?;
    if paused {
        say(app, id, "info", &comments_paused(COMMENT_WAKES), None);
    }
    Ok(wake)
}

/// Whether what was found still wakes the agent, once its logs are there.
fn still_wakes(c: &Connection, id: &str, key: &str, call: &str) -> Res<bool> {
    let Some(task) = repo::get(c, id)?.filter(|t| t.status == Status::InReview && idle(t)) else { return Ok(false) };
    if run::has_active(c, id)? || of_url(task.pr_url.as_deref()).is_none_or(|t| t.key() != key) {
        return Ok(false);
    }
    Ok(watched(c, id, key)?.and_then(|r| r.pending).is_some_and(|p| p.call_id == call && !p.superseded))
}

async fn check(app: &App, task: &Task, mode: WatchPullRequests, looked: &Looked, now: i64) -> Res<Looked> {
    let id = task.id.as_str();
    let failed = |why: &str, reader: Option<Reader>| {
        let failures = looked.failures + 1;
        warn!("review", "task {id}: watching {} in review failed, {failures} in a row: {why}", looked.url);
        if failures == GIVE_UP {
            let text = format!("Watching its pull request while the task is in review failed {GIVE_UP} times in a row; still trying");
            say(app, id, "warning", &text, Some(why));
        }
        Looked { reader, failures, next: now + (POLL << failures.min(4)).min(POLL * 10), ..looked.clone() }
    };
    let reader = match looked.reader.clone() {
        Some(reader) => reader,
        None => match reader_for(app, task, &looked.url)? {
            Ok(reader) => reader,
            Err(why) => {
                info!("review", "task {id}: not watching {} in review: {why}", looked.url);
                return Ok(Looked { next: now + NEVER, ..looked.clone() });
            }
        },
    };
    let pr = match watch::read(app, &reader).await {
        Ok(pr) => pr,
        Err(why) => return Ok(failed(&why, looked.reader.clone())),
    };
    let (key, open) = (reader.target.key(), pr.state == "open");
    if open {
        app.tx(|t| record_checks(t, id, &reader.target, &pr.head, &pr.checks))?;
    }
    let done = Looked { reader: Some(reader.clone()), next: now + if open { POLL } else { NEVER }, failures: 0, ..looked.clone() };
    let Some(wake) = news(app, id, mode, &key, &pr)? else { return Ok(done) };
    let broken: Vec<_> = pr.checks.iter().filter(|c| c.is(CheckState::Failed) && wake.news.events.iter().any(|e| e == "checks_failed")).collect();
    let logs = failed_logs(app, &reader, &broken).await;
    if !app.read(|t| still_wakes(t, id, &key, &wake.call))? {
        return Ok(done);
    }
    if let Err(why) = runs::send(app, id, Outgoing::board(wake_text(&wake.news, &logs))).await {
        return Ok(failed(&format!("couldn't wake the agent: {}", why.text()), Some(reader)));
    }
    let woke = |row: &mut Watched| {
        row.woke_at = Some(time::now());
        row.comment_wakes = if wake.comments_only { row.comment_wakes + 1 } else { 0 };
        row.comments_paused &= wake.comments_only;
    };
    app.tx(|t| told(t, id, &key, &wake.call, woke))?;
    Ok(done)
}

/// Reads the pull requests that are due at `now`.
pub async fn sweep(app: &App, seen: &mut Seen, now: i64) -> Res<()> {
    #[derive(Deserialize)]
    struct Row {
        id: String,
        mode: WatchPullRequests,
    }
    let sql = "SELECT t.id AS id, p.watch_pull_requests AS mode FROM tasks t JOIN projects p ON p.id = t.project_id
        WHERE t.kind = 'task' AND t.status = 'in_review' AND COALESCE(t.pr_url, '') != '' AND p.watch_pull_requests != 'off' AND p.archived_at IS NULL
        ORDER BY t.project_id, t.number";
    let (mut before, mut due) = (std::mem::take(seen), vec![]);
    app.read(|t| {
        for Row { id, mode } in t.rows::<Row>(sql, [])? {
            let Some(task) = repo::get(t, &id)? else { continue };
            let url = task.pr_url.clone().unwrap_or_default();
            let new = || Looked { url: url.clone(), reader: None, next: now + POLL, failures: 0 };
            let looked = before.remove(&id).filter(|l| l.url == url).unwrap_or_else(new);
            if looked.next <= now && idle(&task) && !run::has_active(t, &id)? {
                due.push((task, mode, looked.clone()));
            }
            seen.insert(id, looked);
        }
        Ok(())
    })?;
    let each = |(task, mode, looked): (Task, WatchPullRequests, Looked)| async move {
        let after = check(app, &task, mode, &looked, now).await.unwrap_or_else(|e| {
            error!("review", "task {}: watching a pull request in review: {e}", task.id);
            Looked { next: now + POLL, ..looked }
        });
        (task.id, after)
    };
    let checked: Vec<_> = stream::iter(due.into_iter().map(each).collect::<Vec<_>>()).buffer_unordered(4).collect().await;
    seen.extend(checked);
    Ok(())
}

pub async fn watching(app: App) -> Res<()> {
    let mut seen = Seen::new();
    loop {
        if let Err(e) = sweep(&app, &mut seen, time::now_ms()).await {
            error!("review", "watching pull requests in review: {e}");
        }
        tokio::time::sleep(TICK).await;
    }
}

/// Sends the agent the failed checks of its task's pull request, which the user asked for.
pub async fn fix_checks(app: &App, id: &str) -> Res<Task> {
    let task = tasks::get(app, id)?;
    let no = |why: String| invalid("pr_url", why);
    let url = task.pr_url.as_deref().and_then(some).ok_or_else(|| no("this task has no pull request".into()))?;
    let reader = reader_for(app, &task, &url)?.map_err(|e| no(format!("its pull request can't be read: {e}")))?;
    let label = reader.target.label();
    let pr = watch::read(app, &reader).await.map_err(|e| no(format!("{label} couldn't be read: {e}")))?;
    if pr.state != "open" {
        return Err(conflict(ConflictReason::PrNotOpen, format!("{label} is {}", pr.state)));
    }
    app.tx(|t| record_checks(t, id, &reader.target, &pr.head, &pr.checks))?;
    let failed: Vec<_> = pr.checks.iter().filter(|c| c.is(CheckState::Failed)).collect();
    if failed.is_empty() {
        let running = pr.checks.iter().filter(|c| c.is(CheckState::Pending)).count();
        let more = if running > 0 { format!(" ({running} still running)") } else { String::new() };
        return Err(conflict(ConflictReason::NothingFailed, format!("no checks have failed on {label}'s head commit{more}")));
    }
    let logs = failed_logs(app, &reader, &failed).await;
    let text = fix_checks_text(pr.number, &pr.url, &pr.head, &failed_checks(&pr.checks), &logs);
    let sent = runs::send(app, id, Outgoing { source: "board", ..Outgoing::user(text) }).await?;
    app.tx(|t| told_failures(t, id, &reader.target.key(), &pr))?;
    Ok(sent)
}

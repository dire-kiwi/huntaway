//! What the in-review watcher decides (apps/server/src/github/prWatch/inReview.ts; huntaway's mcp/pr_watch/in_review.rs):
//! which news wakes an agent whose task waits in In review, when its agent counts as idle, and what a read of its pull
//! request does to the record of what it has been told. Plain functions; the loop is huntaway-flow's
//! `review::in_review::InReview`.

use huntaway_protocol::contracts::{ReviewState, Task, WatchPullRequests};
use serde_json::Value;

use super::pr::{Pr, by_maintainer, compare, summary};
use super::seen::{Pending, WatchRow};

/// How many times in a row news of comments alone wakes an agent. After that, comments wait (and go with the next news
/// of checks or a conflict) until the user writes to the agent, so a bot or a reply loop can't keep it working.
pub const COMMENT_WAKES: i64 = 10;

/// The news that wakes an agent in a project that watches its pull requests `mode`.
pub fn wake_events(mode: WatchPullRequests) -> &'static [&'static str] {
    match mode {
        WatchPullRequests::All => &["checks_failed", "conflicts", "comments"],
        WatchPullRequests::Failures => &["checks_failed", "conflicts"],
        WatchPullRequests::Off => &[],
    }
}

/// Whether `t`'s agent is idle, so that news would wake it: it has a conversation, and isn't working, waiting or
/// merging, with no message from the user waiting for it and no review in progress.
pub fn idle(t: &Task) -> bool {
    t.session_id.is_some()
        && !t.running
        && !t.waiting
        && !t.merging
        && t.agent_wait.is_none()
        && t.steering.is_empty()
        && super::super::js::js_trim(t.queued_message.as_deref().unwrap_or("")).is_empty()
        && t.review.as_ref().map(|r| r.state) != Some(ReviewState::Running)
}

/// News to wake an agent with, kept as `call`'s until it's sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Wake {
    pub news: Value,
    pub call: String,
    pub comments_only: bool,
}

/// What a read of a task in review's pull request does: the row to store, the wake (if any), and whether comments
/// just paused (the thread says so).
#[derive(Debug, Clone, PartialEq)]
pub struct WakeDecision {
    pub row: WatchRow,
    pub wake: Option<Wake>,
    pub paused: bool,
}

/// What's news in `read` to wake the agent with, in a project that watches pull requests `mode`, given what it was told
/// (`row`, None for the first read). What isn't news is stored as seen now, as for a wait. `user_wrote`: the user wrote
/// to the agent since comments last woke it, which lets them wake it again. `call` names the news kept until it's sent.
pub fn decide_wake(
    row: Option<&WatchRow>,
    read: &Pr,
    mode: WatchPullRequests,
    user_wrote: bool,
    call: &str,
    now: &str,
) -> WakeDecision {
    let first = row.is_none();
    let base = row.cloned().unwrap_or_default();
    // Only people who can push to the repository wake the agent: others' comments, and bots', stay news for a wait. A
    // first read counts them as seen with the rest.
    let pr = if first {
        read.clone()
    } else {
        Pr {
            remarks: read
                .remarks
                .iter()
                .filter(|r| !r.bot && by_maintainer(r))
                .cloned()
                .collect(),
            ..read.clone()
        }
    };
    let found = compare(
        if first { None } else { Some(&base.seen) },
        &pr,
        wake_events(mode),
        false,
    );
    // The user writing to the agent lets comments wake it again.
    let reset = base.comment_wakes > 0 && base.woke_at.is_some() && user_wrote;
    let mut next = WatchRow {
        seen: found.quiet,
        last: Some(summary(&pr)),
        polled_at: now.to_owned(),
        ..base
    };
    if reset {
        next.comment_wakes = 0;
        next.comments_paused = false;
    }
    // Being merged or closed isn't for the agent to deal with.
    let news = if pr.state == "open" { found.news } else { None };
    let Some(news) = news else {
        return WakeDecision {
            row: next,
            wake: None,
            paused: false,
        };
    };
    let events = news.news.get("events").and_then(Value::as_array);
    let comments_only = events.is_some_and(|e| e.len() == 1 && e[0].as_str() == Some("comments"));
    if comments_only && next.comment_wakes >= COMMENT_WAKES {
        // They stay news, for the next wake or a wait.
        let paused = !next.comments_paused;
        next.comments_paused = true;
        return WakeDecision {
            row: next,
            wake: None,
            paused,
        };
    }
    next.pending = Some(Pending {
        call_id: call.to_owned(),
        told: news.told,
        superseded: None,
    });
    WakeDecision {
        row: next,
        wake: Some(Wake {
            news: news.news,
            call: call.to_owned(),
            comments_only,
        }),
        paused: false,
    }
}

/// The row once a wake was sent: its news told, and comment-only wakes counted (any other wake starts the count again).
pub fn woke(row: WatchRow, comments_only: bool, at: &str) -> WatchRow {
    let mut next = row;
    if comments_only {
        next.comment_wakes += 1;
    } else {
        next.comment_wakes = 0;
        next.comments_paused = false;
    }
    next.woke_at = Some(at.to_owned());
    next
}

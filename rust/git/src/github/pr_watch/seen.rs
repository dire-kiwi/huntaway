//! What an agent has been told about each of its task's pull requests (apps/server/src/github/prWatch/seen.ts): a
//! `pr_watches` row's `state`, kept across its waits, the in-review watcher's wakes and server restarts.
//!
//! Written in the schema's field order; the TypeScript writes its keys in the order its spreads built them, so the two
//! hosts' texts of one row can differ in order (never in what they say), and each reads the other's.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::pr::Seen;

/// What a call found and hasn't returned yet: what the agent will have been told once it has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub call_id: String,
    pub told: Seen,
    /// The failures in an in-review wake's news were sent by hand (Fix broken checks) before the wake was. Left out
    /// when false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded: Option<bool>,
}

/// A `pr_watches` row's state.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WatchRow {
    pub seen: Seen,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
    /// What the last read found (`summary`), and when.
    pub last: Option<Value>,
    pub polled_at: String,
    /// How many times in a row news of comments alone woke the agent while its task was in review, when it last
    /// woke it, and whether comments stopped waking it.
    pub comment_wakes: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub woke_at: Option<String>,
    pub comments_paused: bool,
}

/// `row` without its pending news.
pub fn without_pending(row: &WatchRow) -> WatchRow {
    WatchRow {
        pending: None,
        ..row.clone()
    }
}

/// The news that `call` found has reached the agent, if it's still the news kept for it: it's been told, and `also`
/// changes the row with it. None when there's nothing to change.
pub fn told_of(
    row: &WatchRow,
    call: &str,
    also: impl FnOnce(WatchRow) -> WatchRow,
) -> Option<WatchRow> {
    let p = row.pending.as_ref()?;
    if p.call_id != call {
        return None;
    }
    Some(also(WatchRow {
        seen: p.told.clone(),
        ..without_pending(row)
    }))
}

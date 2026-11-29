//! What reviewers reported, kept for statistics (apps/server/src/review/ReviewStats.ts; inventory 04, 2.19): a row in
//! `review_stats` for each `submit_review`, for the task reviewed, with how many serious and minor issues it listed and
//! the effort the work reviewed was done at, so issues can be told by model and effort. A task's `review` only has its
//! latest round. Each row has its round's start, which every reviewer's submission in it shares; a reviewer that
//! submits twice in a run is kept once, with what it submitted last. Telemetry's `review` event (6.9) is sent by
//! `reviews.rs` once the submission's transaction commits.

use rusqlite::Connection;

use super::model::minor_noted;
use super::repo::{StatRow, add_stat};

/// A submission: its row without `minor_noted`, which its summary decides with the minor issues it listed.
#[derive(Debug, Clone, PartialEq)]
pub struct Submission {
    pub task_id: String,
    pub thread_id: String,
    pub round: String,
    pub run_id: String,
    pub verdict: String,
    pub serious: i64,
    pub minor: Option<i64>,
    pub summary: Option<String>,
    pub label: Option<String>,
}

/// Keep a submission made at `at` (its run's earlier one replaced), in the caller's transaction. Its work's effort.
pub fn record(c: &Connection, s: Submission, at: &str) -> huntaway_store::Result<Option<String>> {
    let noted = minor_noted(s.minor, s.summary.as_deref());
    add_stat(
        c,
        &StatRow {
            task_id: s.task_id,
            thread_id: s.thread_id,
            round: s.round,
            run_id: s.run_id,
            verdict: s.verdict,
            serious: s.serious,
            minor: s.minor,
            minor_noted: noted,
            label: s.label,
        },
        at,
    )
}

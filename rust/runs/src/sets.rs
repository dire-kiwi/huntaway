//! A set's lead's runs (apps/server/src/runs/sets.ts; HE-118): which of the set's other tasks a lead's run is given to
//! work in, and what its end does with them. Plain functions over the set's rows; `LaunchFacts` gives the worktrees,
//! `RunEnds` moves the tasks.

use huntaway_board::tasks::columns::{lead_id, set_branch};
use huntaway_protocol::contracts::{Status, Task, TaskKind, WorktreeState};

use crate::finish::FinishDecision;

/// A set's lead: it has the set's branch name and no lead of its own.
pub fn is_lead(t: &Task) -> bool {
    t.kind == TaskKind::Task && lead_id(t).is_none() && set_branch(t).is_some_and(|b| !b.is_empty())
}

/// A task of a set waiting for its lead: in To do, with no run of its own.
pub fn awaits_lead(t: &Task) -> bool {
    t.kind == TaskKind::Task && lead_id(t).is_some() && t.status == Status::Todo && !t.running
}

/// A follower whose worktree a lead's run is given as it starts: one waiting for its lead, with its worktree set up.
pub fn takes_grant(t: &Task) -> bool {
    awaits_lead(t) && t.worktree_state == WorktreeState::Ready && t.worktree_path.is_some()
}

/// The lead's run ended with its work finished: wherever it would have gone to In review before HE-66's hold.
pub fn lead_finished(d: &FinishDecision) -> bool {
    d.columns.status == Some(Status::InReview) || d.review || d.work_done
}

/// What the end of a lead's run does with one of its followers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowerMove {
    /// It has work: to In review.
    Review(String),
    /// It has none: closed as not done.
    Close(String),
}

/// What the end of a set's lead's run, decided as `decision`, does with the set's other tasks (each with whether it
/// has work, `TaskBase::has_work_to_merge`): nothing unless it finished its work; then each waiting for its lead goes
/// to In review with work, or is closed as not done without.
pub fn decide_followers(
    decision: &FinishDecision,
    followers: &[(&Task, bool)],
) -> Vec<FollowerMove> {
    if !lead_finished(decision) {
        return vec![];
    }
    followers
        .iter()
        .filter(|(t, _)| awaits_lead(t))
        .map(|(t, work)| {
            if *work {
                FollowerMove::Review(t.id.clone())
            } else {
                FollowerMove::Close(t.id.clone())
            }
        })
        .collect()
}

/// Why a follower with nothing to merge was closed.
pub const NO_CHANGES: &str = "no changes in this repository";

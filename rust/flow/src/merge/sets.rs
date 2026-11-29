//! Sets across repositories landing together (apps/server/src/merge/sets.ts; HE-119): what the merge queue tells a
//! set's threads, as plain functions. Whether a set's task waits is `huntaway_board::tasks::sets::set_waits_for`, which
//! `decide_lanes` reads.

use huntaway_board::tasks::checks::merged;
use huntaway_protocol::contracts::{Status, Task, TaskMergeApproval};

/// A column's name on the board.
pub fn status_label(s: Status) -> &'static str {
    match s {
        Status::Backlog => "Backlog",
        Status::Todo => "To do",
        Status::InProgress => "In progress",
        Status::NeedsAttention => "Needs attention",
        Status::InReview => "In review",
        Status::ReadyForMerge => "Ready for merge",
        Status::Done => "Done",
    }
}

fn listed(tasks: &[&Task]) -> String {
    tasks
        .iter()
        .map(|t| {
            let what = if t.status == Status::ReadyForMerge {
                "waiting for approval"
            } else {
                status_label(t.status)
            };
            format!("{} ({what})", t.key)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Why a set's task in Ready for merge doesn't merge yet: the tasks of its set it waits for (`set_waits_for`).
pub fn set_wait_text(waits: &[&Task]) -> String {
    format!(
        "Waits for the rest of its set before it merges: {}. Once every open task of the set is in Ready for merge, each merges in its own project's queue",
        listed(waits)
    )
}

/// Whether a change of a set's task is its merge failing: it was in the merge, not waiting on the user, and now needs
/// attention there (not for the user's approval), or it left the merge without being merged (not stepping out to make
/// changes, which rejoins it). Not a merge handed to its project's workflow: its agent merged it and said so
/// (`finish_work`), and it waits in Ready for merge, out of the merge, for the workflow to move it to Done.
pub fn merge_failed(before: &Task, after: &Task) -> bool {
    if !before.merging || before.status == Status::NeedsAttention || merged(after) {
        return false;
    }
    if after.merging {
        return after.status == Status::NeedsAttention
            && after.merge_approval != Some(TaskMergeApproval::Pending);
    }
    !after.remerge && after.status != Status::ReadyForMerge
}

/// What the lead's thread is told when `failed`'s merge failed once `merged`, others of its set, had merged.
pub fn set_merge_failed_text(failed: &Task, merged: &[&Task]) -> String {
    let why = match (&failed.attention_reason, failed.status) {
        (Some(r), Status::NeedsAttention) => r.clone(),
        _ => format!(
            "it left the merge without being merged (it's in {} now)",
            status_label(failed.status)
        ),
    };
    let keys = merged
        .iter()
        .map(|t| t.key.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{} couldn't merge, after {keys} of its set {} merged: {why}. The set's tasks not merged yet wait until it's in Ready for merge again; settle it with {}, or close it as not done",
        failed.key,
        if merged.len() == 1 { "has" } else { "have" },
        failed.key
    )
}

#[cfg(test)]
#[path = "sets_tests.rs"]
mod tests;

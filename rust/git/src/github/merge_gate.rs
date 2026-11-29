//! The merge gate's say on the gh tools' merges (apps/server/src/merge/MergeGate.ts `blocked` and `required`): a merge
//! that waits for the user's approval is refused. The rest of the gate (asking for the approval, its card, the
//! decision) comes with the merge area (R5.5), which will own this too.

use huntaway_store::rows::json::{MergeApproval, TaskKind};
use huntaway_store::rows::task::TaskRow;

use crate::board::Reads;

/// Why a merge is refused while the user's approval is pending (prompts/mergeApproval.ts).
pub const MERGE_AWAITS_APPROVAL: &str = concat!(
    "Merging is disabled: the user hasn't approved this merge yet. Don't merge: summarize what will be merged and end your turn, ",
    "and the board asks the user to approve it. Once they do, you're asked to merge."
);

/// Why a merge is refused in a project whose merges need the user's approval, before it was asked.
pub const MERGE_NEEDS_APPROVAL: &str = concat!(
    "Merging is disabled: merges in this project need the user's approval, and it hasn't been given. The user approves a merge ",
    "after the task is moved to \"Ready for merge\" (with update_task, when you're asked to merge it) and its agent has summarized ",
    "what will be merged."
);

/// Whether `task`'s merges wait for the user's approval: its project's setting, or else its profile's.
pub fn required(reads: &Reads, task: &TaskRow) -> bool {
    if let Some(own) = reads.project_of(task).and_then(|p| p.merge_approval) {
        return own;
    }
    reads
        .profile(&task.profile_id)
        .is_some_and(|p| p.merge_approval)
}

/// Why task `id`'s agent may not merge now, or None when it may (a review thread goes by its task).
pub fn blocked(reads: &Reads, id: &str) -> Option<&'static str> {
    let mut task = reads.task(id)?;
    if task.kind == TaskKind::Review
        && let Some(parent) = &task.parent_id
    {
        task = reads.task(parent)?;
    }
    match task.merge_approval {
        Some(MergeApproval::Approved) => None,
        Some(_) => Some(MERGE_AWAITS_APPROVAL),
        None if !task.merging && required(reads, &task) => Some(MERGE_NEEDS_APPROVAL),
        None => None,
    }
}

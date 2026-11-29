//! Where a task's work goes when it merges into or starts from another task (apps/server/src/git/worktree/stacks.ts:
//! the old `task_base` and `stacked_base`; inventory 04, section 2.16).

use huntaway_store::rows::json::{StartFrom, Status};
use huntaway_store::rows::task::TaskRow;

use crate::board::{Reads, is_merged};

/// How deep stacks go: each step is to a task it merges into or starts from, which can't lead back.
const DEPTH: usize = 16;

/// The task `start_from` names, if it's a task.
fn stacked_on(t: &TaskRow) -> Option<&str> {
    match &t.start_from {
        Some(StartFrom::Task { task_id }) => Some(task_id),
        _ => None,
    }
}

/// The base branch a task's work goes to: the branch of the task it merges into while that's open, and where that
/// went once it's merged; for a task stacked on another (`start_from` a task), where that went once it's merged; else
/// its own base branch, or its project's (`project_base`, the project's `base_branch`).
pub fn task_base(get: &Reads, task: &TaskRow, project_base: Option<&str>) -> Option<String> {
    let own = |t: &TaskRow| {
        let b = t.base_branch.as_deref().or(project_base);
        b.filter(|b| !b.is_empty()).map(str::to_owned)
    };
    let mut t = task.clone();
    for _ in 0..DEPTH {
        // One that merges into another task goes to its branch while that's open, and where it went once it's merged.
        if let Some(into) = &t.merges_into {
            let target = get.task(into);
            if let Some(target) = target {
                if is_merged(&target) {
                    t = target;
                    continue;
                }
                if target.status != Status::Done && target.branch.is_some() {
                    return target.branch;
                }
            }
            // Not made yet (its worktree is set up first), or closed or deleted, which holds the merge until the user
            // says where it goes: compared with where it started meanwhile.
            break;
        }
        let Some(other) = stacked_on(&t) else { break };
        // Its base branch came from that task as its worktree was made (its branch, or where it went), and setting one
        // of its own drops what it starts from, so it goes where that went, even once the board has deleted that
        // task's branch.
        match get.task(other) {
            Some(o) if is_merged(&o) => t = o,
            _ => break,
        }
    }
    own(&t)
}

/// The task whose branch [`task_base`] has `task` go to, when that's a task it merges into or is stacked on (directly,
/// or by way of ones merged since) that isn't merged yet.
pub fn stacked_base(get: &Reads, task: &TaskRow) -> Option<TaskRow> {
    let mut t = task.clone();
    for _ in 0..DEPTH {
        if let Some(into) = &t.merges_into {
            let target = get.task(into)?;
            if is_merged(&target) {
                t = target;
                continue;
            }
            return (target.status != Status::Done && target.branch.is_some()).then_some(target);
        }
        let other = get.task(stacked_on(&t)?)?;
        if is_merged(&other) {
            t = other;
        } else {
            return (other.branch.is_some() && other.branch == t.base_branch).then_some(other);
        }
    }
    None
}

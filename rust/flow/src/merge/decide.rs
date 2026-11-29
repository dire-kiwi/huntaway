//! What the merge queue does next (apps/server/src/merge/decide.ts; docs/plan/06-server.md, Merge; inventory 04,
//! 2.14–2.16): a plain function of a project's task rows. `Merges::reconcile_lane` gathers the rows, calls
//! [`decide_lanes`] under the project's merges lock, and carries the plan out.

use std::collections::{HashMap, HashSet};

use huntaway_board::tasks::checks::merged;
use huntaway_board::tasks::lanes::{
    active_merge, merge_lanes, queued_merges, stack_run_lanes, stack_run_tasks, stack_runs,
    stack_waits, stacked_below,
};
use huntaway_board::tasks::sets::{set_of, set_waits_for};
use huntaway_protocol::contracts::{Status, Task, TaskMergeApproval};

/// A task whose merge needs the user's approval and hasn't been summarised for it yet.
pub fn needs_summary(t: &Task, approval_required: bool) -> bool {
    t.merge_approval.is_none() && approval_required
}

/// Whether `t` is a level of a stack's run with levels whose merges still wait for the user's approval: the run starts
/// once each is approved, so that it doesn't hold its lane while it waits for the user.
pub fn awaits_approvals(rows: &[Task], t: &Task, approval_required: bool) -> bool {
    let Some(run) = &t.stack_run else {
        return false;
    };
    stack_run_tasks(rows, run).iter().any(|x| {
        x.status != Status::Done
            && (x.merge_approval == Some(TaskMergeApproval::Pending)
                || needs_summary(x, approval_required))
    })
}

/// A level that leaves its stack's run; `said`: it's told it no longer merges with its stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaveRun {
    pub id: String,
    pub said: bool,
}

/// The levels that leave their stack's run: a level that left the merge (stepped out, denied, moved, closed: the task's
/// own rules take it out of the run) takes those above it out too, and a run with no level left to merge is over (all
/// its levels leave, quietly).
pub fn settle_stack_runs(rows: &[Task]) -> Vec<LeaveRun> {
    let mut out = vec![];
    for run in stack_runs(rows) {
        let levels = stack_run_tasks(rows, run);
        let by_id: HashMap<&str, &Task> = levels.iter().map(|t| (t.id.as_str(), *t)).collect();
        let open: Vec<&Task> = levels
            .iter()
            .copied()
            .filter(|t| t.status != Status::Done)
            .collect();
        fn in_run(rows: &[Task], by_id: &HashMap<&str, &Task>, t: &Task, depth: usize) -> bool {
            let Some(below) = stacked_below(rows, t) else {
                return true;
            };
            let Some(task) = below.task.filter(|_| depth <= 64) else {
                return false;
            };
            if task.status == Status::Done {
                return merged(task);
            }
            match by_id.get(below.id) {
                Some(b) => in_run(rows, by_id, b, depth + 1),
                None => false,
            }
        }
        let leaving: Vec<&Task> = open
            .iter()
            .copied()
            .filter(|t| !in_run(rows, &by_id, t, 0))
            .collect();
        let over = leaving.len() == open.len();
        for t in if over { &levels } else { &leaving } {
            out.push(LeaveRun {
                id: t.id.clone(),
                said: leaving.iter().any(|l| l.id == t.id),
            });
        }
    }
    out
}

/// What [`decide_lanes`] is given: a project's task rows and what its merges need.
pub struct LaneFacts<'a> {
    /// The project's tasks (`kind=task`), done ones too.
    pub tasks: &'a [Task],
    /// The tasks whose latest run said they're finished (`finish_work`): a merge handed to a workflow holds its lane.
    pub finished: &'a HashSet<String>,
    /// The project is archived: its merges wait until it's unarchived.
    pub archived: bool,
    /// Its merges wait for the user's approval (its `merge_approval`, else its profile's).
    pub approval_required: bool,
    /// HE-119: the tasks of the sets across repositories that the project's tasks are in, whichever project each is
    /// in. A set's task merges only once every open task of its set is in Ready for merge.
    pub sets: &'a [Task],
}

/// What the merge queue does now.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LanePlan {
    /// Levels that leave their stack's run (`settle_stack_runs`), written first.
    pub leave_run: Vec<LeaveRun>,
    /// Tasks whose agents summarise their merge for the user's approval (out of the queue meanwhile), whatever the slot.
    pub summarise: Vec<Task>,
    /// Tasks whose agents are asked to merge now: the first eligible of each lane whose slot is free.
    pub start: Vec<Task>,
}

/// The old `start_next_merge`: each lane with tasks queued whose slot is free gives its first queued task in column
/// order the merge, unless a stack's run under way holds the lane for its own levels, or the task's run still waits
/// for approvals, or the task's set (HE-119) waits for others of its tasks to be in Ready for merge; tasks needing
/// approval are summarised regardless of the slot (a set's too, so the user approves each before any merges), and so
/// are a run's levels waiting for the one below (which aren't queued yet).
pub fn decide_lanes(f: &LaneFacts<'_>) -> LanePlan {
    let leave_run = settle_stack_runs(f.tasks);
    let leaving: HashSet<&str> = leave_run.iter().map(|l| l.id.as_str()).collect();
    let rows: Vec<Task> = f
        .tasks
        .iter()
        .map(|t| {
            if leaving.contains(t.id.as_str()) {
                Task {
                    stack_run: None,
                    ..t.clone()
                }
            } else {
                t.clone()
            }
        })
        .collect();
    let held = stack_run_lanes(&rows);
    let mut summarise: Vec<Task> = vec![];
    let mut start: Vec<Task> = vec![];
    // A run's levels are all summarised for approval before the first merges, those waiting for the one below too.
    for run in stack_runs(&rows) {
        for t in stack_run_tasks(&rows, run) {
            if t.status == Status::ReadyForMerge
                && t.merging
                && !t.running
                && stack_waits(&rows, t)
                && needs_summary(t, f.approval_required)
            {
                summarise.push(t.clone());
            }
        }
    }
    for lane in merge_lanes(&rows, f.archived) {
        let free = active_merge(&rows, lane, f.finished).is_none();
        // A stack's run under way in the lane has it to itself until its last level is merged.
        let run = held.get(lane.unwrap_or(""));
        let mut next: Option<&Task> = None;
        for t in queued_merges(&rows, lane, f.archived) {
            if needs_summary(t, f.approval_required) {
                summarise.push(t.clone());
            } else if free
                && next.is_none()
                && run.is_none_or(|r| t.stack_run.as_deref() == Some(r.as_str()))
                && !awaits_approvals(&rows, t, f.approval_required)
                && set_waits_for(&set_of(f.sets, t), t).is_empty()
            {
                next = Some(t);
            }
        }
        if let Some(t) = next {
            start.push(t.clone());
        }
    }
    LanePlan {
        leave_run,
        summarise,
        start,
    }
}

#[cfg(test)]
#[path = "decide_tests.rs"]
mod tests;

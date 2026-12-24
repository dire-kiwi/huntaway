//! What the merge queue does next, from a project's task rows. Plain functions.

use std::collections::HashSet;

use crate::contract::types::*;
use crate::tasks::lanes::{active_merge, is_merged, merge_lanes, queued_merges, stack_run_lanes, stack_run_tasks, stack_runs, stack_waits, stacked_below};
use crate::tasks::sets::{set_of, waits_for};

const PENDING: Option<AssistantTaskMergeApproval> = Some(AssistantTaskMergeApproval::Pending);

const fn needs_summary(t: &Task, approval: bool) -> bool {
    t.merge_approval.is_none() && approval
}
/// Whether the merge of one of the levels it merges with as one still waits for the user's approval: the run starts once
/// each is approved, so that it doesn't hold its lane while it waits for the user.
fn awaits_approvals(rows: &[Task], t: &Task, approval: bool) -> bool {
    let waits = |x: &&Task| x.status != Status::Done && (x.merge_approval == PENDING || needs_summary(x, approval));
    t.stack_run.as_deref().is_some_and(|run| stack_run_tasks(rows, run).iter().any(waits))
}

/// The levels that leave their stack's run, and whether each is told: one that left the merge takes those above it out
/// too, and a run with no level left to merge is over.
fn leaving(rows: &[Task]) -> Vec<(String, bool)> {
    fn holds(rows: &[Task], levels: &[&Task], t: &Task, depth: usize) -> bool {
        let Some(below) = stacked_below(rows, t) else { return true };
        match below.task {
            Some(b) if b.status == Status::Done => is_merged(b),
            Some(b) if depth < 64 && levels.iter().any(|x| x.id == b.id) => holds(rows, levels, b, depth + 1),
            _ => false,
        }
    }
    let mut out = vec![];
    for run in stack_runs(rows) {
        let levels = stack_run_tasks(rows, run);
        let open = levels.iter().filter(|t| t.status != Status::Done);
        let gone: Vec<&str> = open.clone().filter(|t| !holds(rows, &levels, t, 0)).map(|t| t.id.as_str()).collect();
        let over = gone.len() == open.count();
        out.extend(levels.iter().map(|t| (t.id.clone(), gone.contains(&t.id.as_str()))).filter(|(_, told)| over || *told));
    }
    out
}

pub struct Facts<'a> {
    /// The project's tasks, done ones too.
    pub tasks: &'a [Task],
    /// Those whose last run said they're finished: a merge handed to a workflow holds its lane.
    pub finished: &'a HashSet<String>,
    pub archived: bool,
    /// Whether its merges wait for the user's approval.
    pub approval: bool,
    /// The tasks of the sets its tasks are in, whichever project each is in.
    pub sets: &'a [Task],
}
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Levels that leave their stack's run, first of all, and whether each is told.
    pub leave_run: Vec<(String, bool)>,
    /// Those whose agents summarise their merge for the user, whether or not their lane is free.
    pub summarise: Vec<String>,
    /// Those whose agents are asked to merge now.
    pub start: Vec<String>,
}

/// Gives each free lane to its first task that can merge. A stack's run under way has its lane to itself until its last
/// level is merged, and a set's task waits until every open task of its set is in Ready for merge.
pub fn lanes(f: &Facts<'_>) -> Plan {
    let leave_run = leaving(f.tasks);
    let mut rows = f.tasks.to_vec();
    for t in rows.iter_mut().filter(|t| leave_run.iter().any(|(id, _)| *id == t.id)) {
        t.stack_run = None;
    }
    let rows = &rows[..];
    let (mut summarise, mut start) = (vec![], vec![]);
    // A run's levels are all approved before the first merges, those that wait for the one below too.
    for run in stack_runs(rows) {
        let waits = |t: &&Task| t.status == Status::ReadyForMerge && t.merging && !t.running && stack_waits(rows, t) && needs_summary(t, f.approval);
        summarise.extend(stack_run_tasks(rows, run).into_iter().filter(waits).map(|t| t.id.clone()));
    }
    let held = stack_run_lanes(rows);
    for lane in merge_lanes(rows, f.archived) {
        let lane = lane.as_deref();
        let run = held.get(lane.unwrap_or_default());
        let (waiting, ready): (Vec<&Task>, Vec<&Task>) = queued_merges(rows, lane, f.archived).into_iter().partition(|t| needs_summary(t, f.approval));
        summarise.extend(waiting.iter().map(|t| t.id.clone()));
        if active_merge(rows, lane, f.finished).is_some() {
            continue;
        }
        let can =
            |t: &&Task| (run.is_none() || t.stack_run.as_ref() == run) && !awaits_approvals(rows, t, f.approval) && waits_for(&set_of(f.sets, t), t).is_empty();
        start.extend(ready.into_iter().find(can).map(|t| t.id.clone()));
    }
    Plan { leave_run, summarise, start }
}

pub const fn column(status: Status) -> &'static str {
    match status {
        Status::Backlog => "Backlog",
        Status::Todo => "To do",
        Status::InProgress => "In progress",
        Status::NeedsAttention => "Needs attention",
        Status::InReview => "In review",
        Status::ReadyForMerge => "Ready for merge",
        Status::Done => "Done",
    }
}
pub fn set_waits(waits: &[&Task]) -> String {
    let at = |t: &Task| if t.status == Status::ReadyForMerge { "waiting for approval" } else { column(t.status) };
    let listed: Vec<String> = waits.iter().map(|t| format!("{} ({})", t.key, at(t))).collect();
    format!(
        "Waits for the rest of its set before it merges: {}. Once every open task of the set is in Ready for merge, each merges in its own project's queue",
        listed.join(", ")
    )
}

/// Whether a change is a task's merge failing: it needs attention in it (not for its approval), or left it without being
/// merged. Not stepping out to change something, nor a merge handed to its project's workflow.
pub fn merge_failed(before: &Task, after: &Task) -> bool {
    if !before.merging || before.status == Status::NeedsAttention || is_merged(after) {
        return false;
    }
    if after.merging {
        after.status == Status::NeedsAttention && after.merge_approval != PENDING
    } else {
        !after.remerge && after.status != Status::ReadyForMerge
    }
}
pub fn set_merge_failed(failed: &Task, merged: &[&Task]) -> String {
    let why = failed.attention_reason.clone().filter(|_| failed.status == Status::NeedsAttention);
    let why = why.unwrap_or_else(|| format!("it left the merge without being merged (it's in {} now)", column(failed.status)));
    let (keys, have) = (merged.iter().map(|t| t.key.as_str()).collect::<Vec<_>>().join(", "), if merged.len() == 1 { "has" } else { "have" });
    let key = &failed.key;
    format!(
        "{key} couldn't merge, after {keys} of its set {have} merged: {why}. The set's tasks not merged yet wait until it's in Ready for merge again; settle it with {key}, or close it as not done"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::lanes::tests::task;

    fn queued(id: &str, position: f64) -> Task {
        Task { status: Status::ReadyForMerge, merging: true, position, ..task(id) }
    }
    fn on(t: Task, below: &str) -> Task {
        Task { start_from: Some(StartFrom::Task { task_id: below.into() }), ..t }
    }
    fn plan(tasks: &[Task], approval: bool, sets: &[Task]) -> Plan {
        lanes(&Facts { tasks, finished: &HashSet::new(), archived: false, approval, sets })
    }

    #[test]
    fn a_free_lane_goes_to_the_first_in_its_queue() {
        let (a, b) = (queued("a", 2.0), queued("b", 1.0));
        assert_eq!(plan(&[a.clone(), b.clone()], false, &[]).start, ["b"]);
        assert_eq!(plan(&[a.clone(), Task { running: true, ..b.clone() }], false, &[]).start, [""; 0]);
        let stuck = Task { status: Status::NeedsAttention, ..b.clone() };
        assert_eq!(plan(&[a.clone(), stuck.clone()], false, &[]).start, [""; 0]);
        // One that merges into another task has a lane of its own.
        let into = Task { merges_into: Some("t".into()), ..a.clone() };
        assert_eq!(plan(&[into, stuck, Task { branch: Some("x".into()), ..task("t") }], false, &[]).start, ["a"]);

        let asks = plan(&[a.clone(), b.clone()], true, &[]);
        assert_eq!((asks.summarise, asks.start), (vec!["b".to_owned(), "a".into()], vec![]));
        let approved = Task { merge_approval: Some(AssistantTaskMergeApproval::Approved), ..a };
        assert_eq!(plan(&[approved, b], true, &[]).start, ["a"]);
    }

    #[test]
    fn a_set_merges_once_all_of_it_is_ready() {
        let lead = queued("a", 1.0);
        let other = Task { lead_id: Some("a".into()), status: Status::InReview, project_id: Some("other".into()), ..task("b") };
        assert_eq!(plan(std::slice::from_ref(&lead), false, &[lead.clone(), other.clone()]).start, [""; 0]);
        let ready = Task { status: Status::ReadyForMerge, merging: true, ..other.clone() };
        assert_eq!(plan(std::slice::from_ref(&lead), false, &[lead.clone(), ready.clone()]).start, ["a"]);
        assert!(set_waits(&[&other]).starts_with("Waits for the rest of its set before it merges: T-b (In review). "));

        let failed = Task { status: Status::NeedsAttention, attention_reason: Some("Checks fail".into()), ..ready.clone() };
        assert!(merge_failed(&ready, &failed) && !merge_failed(&failed, &ready));
        assert!(!merge_failed(&ready, &Task { status: Status::InProgress, merging: false, remerge: true, ..ready.clone() }));
        assert!(set_merge_failed(&failed, &[&lead]).starts_with("T-b couldn't merge, after T-a of its set has merged: Checks fail. "));
    }

    #[test]
    fn a_stack_merging_as_one_has_its_lane_until_a_level_leaves() {
        let run = |t: Task| Task { stack_run: Some("r".into()), ..t };
        let (a, b, x) = (run(queued("a", 5.0)), run(on(queued("b", 6.0), "a")), queued("x", 1.0));
        assert_eq!(plan(&[a.clone(), b.clone(), x.clone()], false, &[]).start, ["x"], "not under way yet");
        let merged = Task { status: Status::Done, merging: false, ..a.clone() };
        assert_eq!(plan(&[merged, b.clone(), x.clone()], false, &[]).start, ["b"]);
        let asks = plan(&[a.clone(), b.clone()], true, &[]);
        assert_eq!((asks.summarise, asks.start), (vec!["b".to_owned(), "a".into()], vec![]));
        let left = Task { stack_run: None, status: Status::InReview, merging: false, ..a };
        assert_eq!(plan(&[left, b, x], false, &[]).leave_run, [("b".to_owned(), true)]);
    }
}

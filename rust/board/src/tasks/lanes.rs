//! What a task's work goes to and how it merges, as plain functions of its project's task rows
//! (apps/server/src/tasks/lanes.ts): the task it merges into, the stack level it lands after, stacks and their main
//! line, the merge lane a task merges in, the task holding a lane's slot, those queued for it, and the lanes a stack's
//! run holds. The merge queue is derived from these rows each time and never kept in memory.

use std::collections::{HashMap, HashSet};

use huntaway_protocol::contracts::{
    StartFrom, Status, Task, TaskKind, TaskMergeApproval, TaskRestack, TaskType,
};

use super::checks::{by_board, merged};

/// How deep a walk through targets and levels goes.
const DEPTH: usize = 16;

fn find<'a>(rows: &'a [Task], id: &str) -> Option<&'a Task> {
    rows.iter().find(|t| t.id == id)
}

fn starts_from_task(t: &Task) -> Option<&str> {
    match &t.start_from {
        Some(StartFrom::Task { task_id }) => Some(task_id),
        _ => None,
    }
}

/// The tasks that start from task `id`, oldest first.
pub fn stacked_on<'a>(rows: &'a [Task], id: &str) -> Vec<&'a Task> {
    let mut out: Vec<&Task> = rows
        .iter()
        .filter(|t| starts_from_task(t) == Some(id))
        .collect();
    out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    out
}

/// The tasks that merge into task `id`, in board order, done ones too.
pub fn merging_into<'a>(rows: &'a [Task], id: &str) -> Vec<&'a Task> {
    let mut out: Vec<&Task> = rows
        .iter()
        .filter(|t| t.merges_into.as_deref() == Some(id) && t.kind == TaskKind::Task)
        .collect();
    out.sort_by(|a, b| by_board(a, b));
    out
}

/// A task some work goes to, by id; `task` is None once it's deleted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Link<'a> {
    pub id: &'a str,
    pub task: Option<&'a Task>,
}

/// The first task `t`'s work goes to that isn't merged yet. None when it merges into none, or they're all merged.
pub fn first_target<'a>(rows: &'a [Task], t: &'a Task) -> Option<Link<'a>> {
    let mut at = t;
    for _ in 0..DEPTH {
        let Some(into) = at.merges_into.as_deref() else {
            break;
        };
        let Some(target) = find(rows, into) else {
            return Some(Link {
                id: into,
                task: None,
            });
        };
        if !merged(target) {
            return Some(Link {
                id: &target.id,
                task: Some(target),
            });
        }
        at = target;
    }
    None
}

/// Where what `t` merges into stands, past its targets merged since.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetState {
    None,
    Open,
    Merged,
    Closed,
    Deleted,
}

pub fn target_state(rows: &[Task], t: &Task) -> TargetState {
    if t.merges_into.is_none() {
        return TargetState::None;
    }
    match first_target(rows, t) {
        None => TargetState::Merged,
        Some(Link { task: None, .. }) => TargetState::Deleted,
        Some(Link { task: Some(f), .. }) if f.status == Status::Done => TargetState::Closed,
        Some(_) => TargetState::Open,
    }
}

/// The open tasks whose work goes to task `id`: merging into it, or into its merged ones in turn.
pub fn reaching<'a>(rows: &'a [Task], id: &str) -> Vec<&'a Task> {
    fn walk<'a>(
        rows: &'a [Task],
        to: &str,
        depth: usize,
        seen: &mut HashSet<String>,
        out: &mut Vec<&'a Task>,
    ) {
        if depth > DEPTH {
            return;
        }
        for x in merging_into(rows, to) {
            if !seen.insert(x.id.clone()) {
                continue;
            }
            if x.status != Status::Done {
                out.push(x);
            } else if merged(x) {
                walk(rows, &x.id, depth + 1, seen, out);
            }
        }
    }
    let mut out = vec![];
    let mut seen = HashSet::from([id.to_owned()]);
    walk(rows, id, 0, &mut seen, &mut out);
    out
}

/// The task a stack level lands after: what `t` starts from (a task) when it merges into none. None for any other.
pub fn stacked_below<'a>(rows: &'a [Task], t: &'a Task) -> Option<Link<'a>> {
    if t.kind != TaskKind::Task || t.merges_into.is_some() {
        return None;
    }
    let id = starts_from_task(t)?;
    Some(Link {
        id,
        task: find(rows, id),
    })
}

/// Where stack level `t` stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackState {
    None,
    Open,
    Restack,
    Conflict,
    Merged,
    Closed,
    Deleted,
}

pub fn stack_state(rows: &[Task], t: &Task) -> StackState {
    if t.status != Status::Done && t.restack == Some(TaskRestack::Due) {
        return StackState::Restack;
    }
    if t.status != Status::Done && t.restack == Some(TaskRestack::Conflict) {
        return StackState::Conflict;
    }
    match stacked_below(rows, t) {
        None => StackState::None,
        Some(Link { task: None, .. }) => StackState::Deleted,
        Some(Link { task: Some(b), .. }) if merged(b) => StackState::Merged,
        Some(Link { task: Some(b), .. }) if b.status == Status::Done => StackState::Closed,
        Some(_) => StackState::Open,
    }
}

/// Whether stack level `t`'s merge waits for the level below it: merged, then restacked.
pub fn stack_waits(rows: &[Task], t: &Task) -> bool {
    matches!(
        stack_state(rows, t),
        StackState::Open | StackState::Restack | StackState::Conflict
    )
}

/// The open stack levels on task `id`: tasks that start from it and merge into no task, in board order.
pub fn stacked_levels<'a>(rows: &'a [Task], id: &str) -> Vec<&'a Task> {
    let mut out: Vec<&Task> = rows
        .iter()
        .filter(|t| {
            t.kind == TaskKind::Task
                && t.merges_into.is_none()
                && t.status != Status::Done
                && starts_from_task(t) == Some(id)
        })
        .collect();
    out.sort_by(|a, b| by_board(a, b));
    out
}

/// Whether `t`'s merge is held until the user says where it goes: its target, or the level below, closed or deleted.
pub fn merge_held(rows: &[Task], t: &Task) -> bool {
    if matches!(
        target_state(rows, t),
        TargetState::Closed | TargetState::Deleted
    ) {
        return true;
    }
    matches!(
        stack_state(rows, t),
        StackState::Closed | StackState::Deleted
    )
}

const HELD: &str = ": choose where it merges now";

/// Why a task merging into a closed or deleted task needs attention: `key` is that task's key (None once deleted).
/// With `stacked`, a stack level whose level below it is.
pub fn held_reason(key: Option<&str>, deleted: bool, stacked: bool) -> String {
    let link = if stacked {
        "lands after"
    } else {
        "merges into"
    };
    match key {
        None => format!("The task this one {link} was deleted{HELD}"),
        Some(key) => format!(
            "{key}, which this task {link}, was {}{HELD}",
            if deleted {
                "deleted"
            } else {
                "closed without being merged"
            }
        ),
    }
}

/// Whether `reason` is one [`held_reason`] gave.
pub fn is_held_reason(reason: Option<&str>) -> bool {
    reason.is_some_and(|r| r.ends_with(HELD))
}

/// Why held task `t` needs attention, or None when it isn't held.
pub fn held_reason_of(rows: &[Task], t: &Task) -> Option<String> {
    if !merge_held(rows, t) {
        return None;
    }
    let st = target_state(rows, t);
    if st != TargetState::Closed && st != TargetState::Deleted {
        let below = stacked_below(rows, t).and_then(|b| b.task);
        return Some(match below {
            None => held_reason(None, true, true),
            Some(b) => held_reason(Some(&b.key), false, true),
        });
    }
    let target = first_target(rows, t).and_then(|f| f.task);
    Some(match target {
        None => held_reason(None, true, false),
        Some(f) => held_reason(Some(&f.key), false, false),
    })
}

/// The merge lane `t` merges in: the first open task its work goes to (a stack level goes in the lane of the level
/// below once that's merged), else None for the project's own lane.
pub fn merge_lane<'a>(rows: &'a [Task], t: &'a Task) -> Option<&'a str> {
    let mut at = t;
    for _ in 0..DEPTH {
        match stacked_below(rows, at).and_then(|b| b.task) {
            Some(below) if merged(below) => at = below,
            _ => break,
        }
    }
    match first_target(rows, at) {
        Some(Link { task: Some(f), .. }) if f.status != Status::Done => Some(&f.id),
        _ => None,
    }
}

/// A task its agent merged and said so, out of the merge queue but still in Ready for merge until its project's
/// workflow moves it to Done (HA-276).
pub fn is_handoff(t: &Task, finished: &HashSet<String>) -> bool {
    t.status == Status::ReadyForMerge && !t.merging && !t.running && finished.contains(&t.id)
}

/// The task holding lane `lane`'s slot.
pub fn active_merge<'a>(
    rows: &'a [Task],
    lane: Option<&str>,
    finished: &HashSet<String>,
) -> Option<&'a Task> {
    let mut holding: Vec<&Task> = rows
        .iter()
        .filter(|t| {
            t.kind == TaskKind::Task
                && ((t.merging && (t.running || t.status == Status::NeedsAttention))
                    || is_handoff(t, finished))
                && t.merge_approval != Some(TaskMergeApproval::Pending)
        })
        .collect();
    holding.sort_by(|a, b| {
        a.position
            .partial_cmp(&b.position)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    holding.into_iter().find(|t| merge_lane(rows, t) == lane)
}

/// The tasks waiting in Ready for merge, in column order, held ones too; none in an archived project.
fn waiting_merges(rows: &[Task], archived: bool) -> Vec<&Task> {
    if archived {
        return vec![];
    }
    let mut out: Vec<&Task> = rows
        .iter()
        .filter(|t| {
            t.kind == TaskKind::Task
                && t.merging
                && !t.running
                && t.status == Status::ReadyForMerge
                && t.merge_approval != Some(TaskMergeApproval::Pending)
        })
        .collect();
    out.sort_by(|a, b| by_board(a, b));
    out
}

/// Tasks waiting in Ready for merge for lane `lane`'s slot, in column order, bar held ones and levels waiting.
pub fn queued_merges<'a>(rows: &'a [Task], lane: Option<&str>, archived: bool) -> Vec<&'a Task> {
    waiting_merges(rows, archived)
        .into_iter()
        .filter(|t| merge_lane(rows, t) == lane && !merge_held(rows, t) && !stack_waits(rows, t))
        .collect()
}

/// The lanes with tasks queued for them, each once, in the order their first task waits.
pub fn merge_lanes(rows: &[Task], archived: bool) -> Vec<Option<&str>> {
    let mut out: Vec<Option<&str>> = vec![];
    for t in waiting_merges(rows, archived) {
        if merge_held(rows, t) || stack_waits(rows, t) {
            continue;
        }
        let lane = merge_lane(rows, t);
        if !out.contains(&lane) {
            out.push(lane);
        }
    }
    out
}

/// The levels of stack run `run`, merged ones too.
pub fn stack_run_tasks<'a>(rows: &'a [Task], run: &str) -> Vec<&'a Task> {
    rows.iter()
        .filter(|t| t.stack_run.as_deref() == Some(run) && t.kind == TaskKind::Task)
        .collect()
}

/// The stack runs with levels among `rows`, each once.
pub fn stack_runs(rows: &[Task]) -> Vec<&str> {
    let mut out: Vec<&str> = vec![];
    for t in rows {
        if t.kind == TaskKind::Task
            && let Some(run) = t.stack_run.as_deref()
            && !out.contains(&run)
        {
            out.push(run);
        }
    }
    out
}

/// The lanes held by a stack's run, by lane (`""` for the project's own).
pub fn stack_run_lanes(rows: &[Task]) -> HashMap<String, String> {
    let mut held = HashMap::new();
    for run in stack_runs(rows) {
        let levels = stack_run_tasks(rows, run);
        let open: Vec<&Task> = levels
            .iter()
            .copied()
            .filter(|t| t.status != Status::Done)
            .collect();
        if open.is_empty() {
            continue;
        }
        let begun = levels.iter().any(|t| {
            t.status == Status::Done
                || (t.merge_approval != Some(TaskMergeApproval::Pending)
                    && (t.running || t.status == Status::NeedsAttention))
        });
        if !begun {
            continue;
        }
        let lowest = open
            .iter()
            .copied()
            .find(|t| {
                let below = stacked_below(rows, t).map(|b| b.id);
                !open.iter().any(|o| Some(o.id.as_str()) == below)
            })
            .or_else(|| open.first().copied());
        if let Some(lowest) = lowest {
            held.insert(
                merge_lane(rows, lowest).unwrap_or("").to_owned(),
                run.to_owned(),
            );
        }
    }
    held
}

/// HE-105: the task a stack thread under task `gone` goes under once `gone` is deleted: the first level landing after
/// it (an open one first). None when none does, and the thread goes with it.
pub fn stack_thread_heir<'a>(rows: &'a [Task], gone: &str) -> Option<&'a Task> {
    let on: Vec<&Task> = stacked_on(rows, gone)
        .into_iter()
        .filter(|t| t.kind == TaskKind::Task && t.merges_into.is_none() && t.id != gone)
        .collect();
    on.iter()
        .copied()
        .find(|t| t.status != Status::Done)
        .or_else(|| on.first().copied())
}

/// Whether `below` is the task `x` lands after, in the same project and profile.
fn same_stack(x: &Task, below: Option<&Task>) -> bool {
    below.is_some_and(|b| {
        b.kind == TaskKind::Task && b.project_id == x.project_id && b.profile_id == x.profile_id
    })
}

/// A stack: its bottom and its levels, the bottom first.
#[derive(Debug, Clone, PartialEq)]
pub struct Stack<'a> {
    pub bottom: &'a Task,
    pub levels: Vec<&'a Task>,
}

/// The stack `t` is in (HA-387). None for a task in no stack.
pub fn stack_of<'a>(rows: &'a [Task], t: &'a Task) -> Option<Stack<'a>> {
    let below_of = |x: &'a Task| -> Option<&'a Task> {
        let b = stacked_below(rows, x).and_then(|l| l.task);
        if same_stack(x, b) { b } else { None }
    };
    let mut bottom = t;
    let mut down = HashSet::from([t.id.as_str()]);
    let mut b = below_of(t);
    while let Some(x) = b {
        if !down.insert(x.id.as_str()) {
            break;
        }
        bottom = x;
        b = below_of(x);
    }
    if bottom.kind != TaskKind::Task {
        return None;
    }
    fn walk<'a>(
        rows: &'a [Task],
        x: &'a Task,
        below_of: &dyn Fn(&'a Task) -> Option<&'a Task>,
        seen: &mut HashSet<&'a str>,
        levels: &mut Vec<&'a Task>,
    ) {
        if seen.contains(x.id.as_str()) || levels.len() >= 256 {
            return;
        }
        seen.insert(&x.id);
        levels.push(x);
        for up in stacked_on(rows, &x.id) {
            if below_of(up).is_some_and(|b| b.id == x.id) {
                walk(rows, up, below_of, seen, levels);
            }
        }
    }
    let mut levels = vec![];
    let mut seen = HashSet::new();
    walk(rows, bottom, &below_of, &mut seen, &mut levels);
    (levels.len() > 1).then_some(Stack { bottom, levels })
}

/// Whether `t` is a stack's own thread.
pub fn is_stack_thread(t: &Task) -> bool {
    t.kind == TaskKind::Task && t.task_type == Some(TaskType::Stack)
}

/// The thread of the stack whose levels are `levels`, among `rows`: the one under its bottom, else one under another
/// of its levels. None when it has none yet (StackThreads.ts `stackThreadOf`).
pub fn stack_thread_of<'a>(rows: &'a [Task], levels: &[&Task]) -> Option<&'a Task> {
    let at = |t: &Task| {
        levels
            .iter()
            .position(|l| Some(l.id.as_str()) == t.parent_id.as_deref())
    };
    let mut found: Vec<(usize, &Task)> = rows
        .iter()
        .filter(|t| is_stack_thread(t))
        .filter_map(|t| at(t).map(|i| (i, t)))
        .collect();
    found.sort_by_key(|(i, _)| *i);
    found.first().map(|(_, t)| *t)
}

/// Whether stack level `t` is held until the user says where it goes: the level below it was deleted, or closed without
/// being merged, and it isn't done. Its stack's thread waits under it meanwhile (StackThreads.ts `heldLevel`).
pub fn held_level(rows: &[Task], t: &Task) -> bool {
    if t.status == Status::Done {
        return false;
    }
    matches!(
        stack_state(rows, t),
        StackState::Deleted | StackState::Closed
    )
}

/// The main line of the stack `t` is in, bottom first, done levels too. Just `t` for a task in no stack.
pub fn stack_line<'a>(rows: &'a [Task], t: &'a Task) -> Vec<&'a Task> {
    let mut bottom = t;
    let mut seen = HashSet::from([t.id.as_str()]);
    for _ in 0..64 {
        let Some(below) = stacked_below(rows, bottom).and_then(|b| b.task) else {
            break;
        };
        if !seen.insert(below.id.as_str()) {
            break;
        }
        bottom = below;
    }
    let mut line = vec![bottom];
    let mut at = bottom;
    for _ in 0..64 {
        let mut on: Vec<&Task> = stacked_on(rows, &at.id)
            .into_iter()
            .filter(|x| {
                x.kind == TaskKind::Task
                    && x.merges_into.is_none()
                    && !line.iter().any(|l| l.id == x.id)
            })
            .collect();
        on.sort_by_key(|x| x.number);
        let Some(next) = on
            .iter()
            .copied()
            .find(|x| x.github_stack.is_some())
            .or_else(|| on.first().copied())
        else {
            break;
        };
        line.push(next);
        at = next;
    }
    line
}

#[cfg(test)]
mod tests {
    //! The lane cases of apps/server/src/merge/decide.test.ts (those over lanes.ts alone; the queue's plan is the
    //! merge area's).

    use super::*;
    use crate::tasks::testing::row as task;
    use huntaway_protocol::contracts::Resolution;

    fn queued(t: &mut Task) {
        t.status = Status::ReadyForMerge;
        t.merging = true;
    }
    fn merging(t: &mut Task) {
        queued(t);
        t.running = true;
    }
    fn merged_(t: &mut Task) {
        t.status = Status::Done;
        t.resolution = Some(Resolution::Done);
    }
    fn closed(t: &mut Task) {
        t.status = Status::Done;
        t.resolution = Some(Resolution::NotDone);
    }
    fn into(t: &mut Task, id: &str) {
        t.merges_into = Some(id.into());
        t.start_from = Some(StartFrom::Task { task_id: id.into() });
    }
    fn on(t: &mut Task, id: &str) {
        t.start_from = Some(StartFrom::Task { task_id: id.into() });
        t.base_branch = Some(format!("ia/x-{id}"));
    }
    fn ids(v: &[&Task]) -> Vec<String> {
        v.iter().map(|t| t.id.clone()).collect()
    }
    fn slot_rows(a: impl FnOnce(&mut Task)) -> Vec<Task> {
        vec![task("a", a), task("b", queued)]
    }
    fn stack_level(over: impl FnOnce(&mut Task)) -> Task {
        task("l", |t| {
            queued(t);
            on(t, "b");
            over(t);
        })
    }
    fn none() -> HashSet<String> {
        HashSet::new()
    }

    #[test]
    fn tasks_merging_into_one_task_merge_in_a_lane_of_their_own() {
        let target = task("t", |_| {});
        let a = task("a", |t| into(t, "t"));
        let other = task("o", |_| {});
        let rows = vec![target, a.clone(), other.clone()];
        assert_eq!(merge_lane(&rows, &rows[1]), Some("t"));
        assert_eq!(merge_lane(&rows, &rows[2]), None);
        let c = task("c", |_| {});
        let b = task("b", |t| into(t, "c"));
        let x = task("x", |t| into(t, "b"));
        let rows = vec![c.clone(), b, x.clone()];
        assert_eq!(merge_lane(&rows, &rows[2]), Some("b"));
        let rows = vec![
            c.clone(),
            task("b", |t| {
                into(t, "c");
                merged_(t);
            }),
            x.clone(),
        ];
        assert_eq!(merge_lane(&rows, &rows[2]), Some("c"));
        let rows = vec![
            task("c", merged_),
            task("b", |t| {
                into(t, "c");
                merged_(t);
            }),
            x,
        ];
        assert_eq!(merge_lane(&rows, &rows[2]), None);
        let rows = vec![task("t", closed), a];
        assert_eq!(merge_lane(&rows, &rows[1]), None);
    }

    #[test]
    fn a_stack_level_merges_in_the_lane_below_once_merged() {
        let level = task("l", |t| on(t, "b"));
        let rows = vec![
            task("t", |_| {}),
            task("b", |t| {
                into(t, "t");
                merged_(t);
            }),
            level.clone(),
        ];
        assert_eq!(merge_lane(&rows, &rows[2]), Some("t"));
        let rows = vec![task("t", |_| {}), task("b", |t| into(t, "t")), level];
        assert_eq!(merge_lane(&rows, &rows[2]), None);
    }

    #[test]
    fn the_slot() {
        let id = |r: &[Task], f: &HashSet<String>| active_merge(r, None, f).map(|t| t.id.clone());
        assert_eq!(id(&slot_rows(merging), &none()).as_deref(), Some("a"));
        let waiting = |t: &mut Task| {
            t.status = Status::NeedsAttention;
            t.merging = true;
        };
        assert_eq!(id(&slot_rows(waiting), &none()).as_deref(), Some("a"));
        let pending = |t: &mut Task| {
            merging(t);
            t.merge_approval = Some(TaskMergeApproval::Pending);
        };
        assert_eq!(id(&slot_rows(pending), &none()), None);
        let waiting_pending = |t: &mut Task| {
            waiting(t);
            t.merge_approval = Some(TaskMergeApproval::Pending);
        };
        assert_eq!(id(&slot_rows(waiting_pending), &none()), None);
        let handoff = |t: &mut Task| {
            t.status = Status::ReadyForMerge;
            t.merging = false;
        };
        let finished = HashSet::from(["a".to_owned()]);
        assert_eq!(id(&slot_rows(handoff), &finished).as_deref(), Some("a"));
        assert_eq!(id(&slot_rows(handoff), &none()), None);
        let rows = vec![
            task("t", |_| {}),
            task("a", |t| {
                merging(t);
                into(t, "t");
            }),
        ];
        assert_eq!(id(&rows, &none()), None);
    }

    #[test]
    fn a_merge_back_at_the_end_of_the_queue() {
        let b = task("b", |t| {
            queued(t);
            t.position = 2.0;
        });
        let a = task("a", |t| {
            queued(t);
            t.position = 3.0;
        });
        assert_eq!(ids(&queued_merges(&[a, b], None, false)), ["b", "a"]);
    }

    #[test]
    fn closing_or_deleting_the_target_holds_the_tasks_merging_into_it() {
        let a = task("a", |t| {
            queued(t);
            into(t, "t");
        });
        let rows = vec![task("t", closed), a.clone()];
        assert_eq!(
            held_reason_of(&rows, &a).as_deref(),
            Some(
                "X-t, which this task merges into, was closed without being merged: choose where it merges now"
            )
        );
        assert_eq!(
            held_reason_of(std::slice::from_ref(&a), &a).as_deref(),
            Some("The task this one merges into was deleted: choose where it merges now")
        );
        let x = task("x", |t| {
            queued(t);
            into(t, "b");
        });
        let rows = vec![
            task("c", closed),
            task("b", |t| {
                into(t, "c");
                merged_(t);
            }),
            x.clone(),
        ];
        assert_eq!(
            held_reason_of(&rows, &x).as_deref(),
            Some(
                "X-c, which this task merges into, was closed without being merged: choose where it merges now"
            )
        );
        // Merged, it merges where that went: queued, not held.
        let rows = vec![task("t", merged_), a.clone()];
        assert!(!merge_held(&rows, &a));
        assert_eq!(ids(&queued_merges(&rows, None, false)), ["a"]);
    }

    #[test]
    fn a_stack_level_waits_for_the_level_below_then_its_restack() {
        let level = stack_level(|_| {});
        assert_eq!(
            stack_state(&[task("b", |_| {}), level.clone()], &level),
            StackState::Open
        );
        let due = stack_level(|t| t.restack = Some(TaskRestack::Due));
        assert!(stack_waits(&[task("b", merged_), due.clone()], &due));
        let conflict = stack_level(|t| t.restack = Some(TaskRestack::Conflict));
        assert!(stack_waits(
            &[task("b", merged_), conflict.clone()],
            &conflict
        ));
        let rows = vec![task("b", merged_), level.clone()];
        assert!(!stack_waits(&rows, &level));
        assert_eq!(ids(&queued_merges(&rows, None, false)), ["l"]);
        let rows = vec![task("b", closed), level.clone()];
        assert!(merge_held(&rows, &level));
        assert_eq!(
            held_reason_of(&rows, &level).as_deref(),
            Some(
                "X-b, which this task lands after, was closed without being merged: choose where it merges now"
            )
        );
        assert_eq!(
            held_reason_of(std::slice::from_ref(&level), &level).as_deref(),
            Some("The task this one lands after was deleted: choose where it merges now")
        );
    }

    #[test]
    fn a_stack_run_holds_its_lane_while_the_next_level_waits_to_be_restacked() {
        let run = "run1";
        let other = task("o", |t| {
            queued(t);
            t.position = 1.0;
        });
        let bottom = task("a", |t| {
            queued(t);
            t.stack_run = Some(run.into());
            t.position = 5.0;
            merged_(t);
        });
        let middle = task("b", |t| {
            queued(t);
            on(t, "a");
            t.stack_run = Some(run.into());
            t.position = 6.0;
            t.restack = Some(TaskRestack::Due);
        });
        let top = task("c", |t| {
            queued(t);
            on(t, "b");
            t.stack_run = Some(run.into());
            t.position = 7.0;
        });
        let lanes = stack_run_lanes(&[other, bottom, middle, top]);
        assert_eq!(lanes.get("").map(String::as_str), Some(run));
    }

    #[test]
    fn a_stack_is_its_bottom_and_everything_landing_after_it() {
        let a = task("a", |_| {});
        let b = task("b", |t| on(t, "a"));
        let c = task("c", |t| on(t, "b"));
        let d = task("d", |t| {
            on(t, "b");
            t.github_stack = Some(4);
        });
        let rows = vec![a.clone(), b.clone(), c.clone(), d];
        assert_eq!(
            ids(&stack_of(&rows, &rows[2]).unwrap().levels),
            ["a", "b", "c", "d"]
        );
        assert_eq!(stack_of(&rows, &rows[3]).unwrap().bottom.id, "a");
        assert_eq!(ids(&stack_line(&rows, &rows[2])), ["a", "b", "d"]);
        let abc = vec![a.clone(), b, c];
        assert_eq!(ids(&stack_line(&abc, &abc[0])), ["a", "b", "c"]);
        let m = vec![a.clone(), task("m", |t| into(t, "a"))];
        assert!(stack_of(&m, &m[0]).is_none());
        let one = vec![a];
        assert_eq!(ids(&stack_line(&one, &one[0])), ["a"]);
    }
}

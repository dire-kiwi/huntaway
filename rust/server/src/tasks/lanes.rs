//! How tasks depend on each other's merges: what each merges into, the stacks they form, and the lanes they merge in
//! (docs/plan/06-server.md).

use std::collections::{BTreeMap, HashSet};

use crate::contract::types::{AssistantTaskMergeApproval, AssistantTaskRestack, Resolution, StartFrom, Status, Task, TaskKind};

const DEPTH: usize = 16;

fn find<'a>(rows: &'a [Task], id: &str) -> Option<&'a Task> {
    rows.iter().find(|t| t.id == id)
}
pub fn by_board(a: &&Task, b: &&Task) -> std::cmp::Ordering {
    a.position.total_cmp(&b.position).then_with(|| a.created_at.cmp(&b.created_at))
}
fn sorted<'a>(rows: impl Iterator<Item = &'a Task>, by: impl Fn(&&Task, &&Task) -> std::cmp::Ordering) -> Vec<&'a Task> {
    let mut out: Vec<&Task> = rows.collect();
    out.sort_by(by);
    out
}
fn is_task(t: &Task) -> bool {
    t.kind == TaskKind::Task
}
fn pending(t: &Task) -> bool {
    t.merge_approval == Some(AssistantTaskMergeApproval::Pending)
}

pub fn is_merged(t: &Task) -> bool {
    t.status == Status::Done && matches!(t.resolution, None | Some(Resolution::Done))
}
/// The task it starts from.
pub fn start_task(t: &Task) -> Option<&str> {
    match &t.start_from {
        Some(StartFrom::Task { task_id }) => Some(task_id),
        _ => None,
    }
}

pub fn stacked_on<'a>(rows: &'a [Task], id: &str) -> Vec<&'a Task> {
    sorted(rows.iter().filter(|t| start_task(t) == Some(id)), |a, b| a.created_at.cmp(&b.created_at))
}
pub fn merging_into<'a>(rows: &'a [Task], id: &str) -> Vec<&'a Task> {
    sorted(rows.iter().filter(|t| t.merges_into.as_deref() == Some(id) && is_task(t)), by_board)
}

/// Another task a task is linked to: its id, and the task when it is still there.
#[derive(Clone, Copy, Debug)]
pub struct Linked<'a> {
    pub id: &'a str,
    pub task: Option<&'a Task>,
}

/// The first of the tasks it merges into that isn't merged yet.
pub fn first_target<'a>(rows: &'a [Task], t: &'a Task) -> Option<Linked<'a>> {
    let mut at = t;
    for _ in 0..DEPTH {
        let into = at.merges_into.as_deref()?;
        match find(rows, into) {
            Some(target) if is_merged(target) => at = target,
            task => return Some(Linked { id: into, task }),
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    None,
    Open,
    Restack,
    Conflict,
    Merged,
    Closed,
    Deleted,
}
impl Link {
    /// Whether it leads nowhere any more.
    pub fn is_broken(self) -> bool {
        matches!(self, Self::Closed | Self::Deleted)
    }
}

pub fn target_state(rows: &[Task], t: &Task) -> Link {
    if t.merges_into.is_none() {
        return Link::None;
    }
    match first_target(rows, t) {
        None => Link::Merged,
        Some(Linked { task: None, .. }) => Link::Deleted,
        Some(Linked { task: Some(target), .. }) if target.status == Status::Done => Link::Closed,
        Some(_) => Link::Open,
    }
}

/// The open tasks that merge into this one, through others that are merged already too.
pub fn reaching<'a>(rows: &'a [Task], id: &str) -> Vec<&'a Task> {
    fn walk<'a>(rows: &'a [Task], to: &str, depth: usize, seen: &mut HashSet<String>, out: &mut Vec<&'a Task>) {
        if depth > DEPTH {
            return;
        }
        for x in merging_into(rows, to) {
            if !seen.insert(x.id.clone()) {
                continue;
            }
            if x.status != Status::Done {
                out.push(x);
            } else if is_merged(x) {
                walk(rows, &x.id, depth + 1, seen, out);
            }
        }
    }
    let mut out = vec![];
    walk(rows, id, 0, &mut HashSet::from([id.to_owned()]), &mut out);
    out
}

/// What it lands after, when it is a level of a stack.
pub fn stacked_below<'a>(rows: &'a [Task], t: &'a Task) -> Option<Linked<'a>> {
    if !is_task(t) || t.merges_into.is_some() {
        return None;
    }
    start_task(t).map(|id| Linked { id, task: find(rows, id) })
}

pub fn stack_state(rows: &[Task], t: &Task) -> Link {
    if t.status != Status::Done {
        match t.restack {
            Some(AssistantTaskRestack::Due) => return Link::Restack,
            Some(AssistantTaskRestack::Conflict) => return Link::Conflict,
            None => {}
        }
    }
    match stacked_below(rows, t) {
        None => Link::None,
        Some(Linked { task: None, .. }) => Link::Deleted,
        Some(Linked { task: Some(below), .. }) if is_merged(below) => Link::Merged,
        Some(Linked { task: Some(below), .. }) if below.status == Status::Done => Link::Closed,
        Some(_) => Link::Open,
    }
}
pub fn stack_waits(rows: &[Task], t: &Task) -> bool {
    matches!(stack_state(rows, t), Link::Open | Link::Restack | Link::Conflict)
}
pub fn stacked_levels<'a>(rows: &'a [Task], id: &str) -> Vec<&'a Task> {
    sorted(rows.iter().filter(|t| is_task(t) && t.merges_into.is_none() && t.status != Status::Done && start_task(t) == Some(id)), by_board)
}

/// Whether it can't merge until the user says where to.
pub fn merge_held(rows: &[Task], t: &Task) -> bool {
    target_state(rows, t).is_broken() || stack_state(rows, t).is_broken()
}

const HELD: &str = ": choose where it merges now";
pub fn held_reason(key: Option<&str>, deleted: bool, stacked: bool) -> String {
    let link = if stacked { "lands after" } else { "merges into" };
    match key {
        None => format!("The task this one {link} was deleted{HELD}"),
        Some(key) => format!("{key}, which this task {link}, was {}{HELD}", if deleted { "deleted" } else { "closed without being merged" }),
    }
}
pub fn is_held_reason(reason: Option<&str>) -> bool {
    reason.is_some_and(|r| r.ends_with(HELD))
}
pub fn held_reason_of(rows: &[Task], t: &Task) -> Option<String> {
    if !merge_held(rows, t) {
        return None;
    }
    let stacked = !target_state(rows, t).is_broken();
    let gone = if stacked { stacked_below(rows, t) } else { first_target(rows, t) }.and_then(|l| l.task);
    Some(held_reason(gone.map(|t| t.key.as_str()), gone.is_none(), stacked))
}

/// The lane it merges in: the task it merges into, or none for the base branch.
pub fn merge_lane<'a>(rows: &'a [Task], t: &'a Task) -> Option<&'a str> {
    let mut at = t;
    for _ in 0..DEPTH {
        match stacked_below(rows, at).and_then(|l| l.task) {
            Some(below) if is_merged(below) => at = below,
            _ => break,
        }
    }
    first_target(rows, at).and_then(|l| l.task).filter(|t| t.status != Status::Done).map(|t| t.id.as_str())
}

/// Whether its agent has just finished merging, and the board takes it from there.
pub fn is_handoff(t: &Task, finished: &HashSet<String>) -> bool {
    t.status == Status::ReadyForMerge && !t.merging && !t.running && finished.contains(&t.id)
}
/// The merge under way in a lane.
pub fn active_merge<'a>(rows: &'a [Task], lane: Option<&str>, finished: &HashSet<String>) -> Option<&'a Task> {
    let busy = |t: &Task| (t.merging && (t.running || t.status == Status::NeedsAttention)) || is_handoff(t, finished);
    sorted(rows.iter().filter(|t| is_task(t) && busy(t) && !pending(t)), |a, b| a.position.total_cmp(&b.position))
        .into_iter()
        .find(|t| merge_lane(rows, t) == lane)
}
fn waiting_merges(rows: &[Task], archived: bool) -> Vec<&Task> {
    if archived {
        return vec![];
    }
    let waits =
        |t: &&Task| is_task(t) && t.merging && !t.running && t.status == Status::ReadyForMerge && !pending(t) && !merge_held(rows, t) && !stack_waits(rows, t);
    sorted(rows.iter().filter(waits), by_board)
}
/// A lane's merge queue.
pub fn queued_merges<'a>(rows: &'a [Task], lane: Option<&str>, archived: bool) -> Vec<&'a Task> {
    waiting_merges(rows, archived).into_iter().filter(|t| merge_lane(rows, t) == lane).collect()
}
pub fn merge_lanes(rows: &[Task], archived: bool) -> Vec<Option<String>> {
    let mut out: Vec<Option<String>> = vec![];
    for t in waiting_merges(rows, archived) {
        let lane = merge_lane(rows, t).map(str::to_owned);
        if !out.contains(&lane) {
            out.push(lane);
        }
    }
    out
}

pub fn stack_run_tasks<'a>(rows: &'a [Task], run: &str) -> Vec<&'a Task> {
    rows.iter().filter(|t| t.stack_run.as_deref() == Some(run) && is_task(t)).collect()
}
pub fn stack_runs(rows: &[Task]) -> Vec<&str> {
    let mut out: Vec<&str> = vec![];
    for run in rows.iter().filter(|t| is_task(t)).filter_map(|t| t.stack_run.as_deref()) {
        if !out.contains(&run) {
            out.push(run);
        }
    }
    out
}
/// The lanes that stacks being merged whole keep for themselves: each lane's run, the base branch's under "".
pub fn stack_run_lanes(rows: &[Task]) -> BTreeMap<String, String> {
    let mut held = BTreeMap::new();
    for run in stack_runs(rows) {
        let levels = stack_run_tasks(rows, run);
        let open: Vec<&&Task> = levels.iter().filter(|t| t.status != Status::Done).collect();
        let going = |t: &&&Task| t.status == Status::Done || (!pending(t) && (t.running || t.status == Status::NeedsAttention));
        if open.is_empty() || !levels.iter().any(|t| going(&t)) {
            continue;
        }
        let on_another = |t: &Task| stacked_below(rows, t).is_some_and(|b| open.iter().any(|o| o.id == b.id));
        let lowest = open.iter().find(|t| !on_another(t)).unwrap_or(&open[0]);
        held.insert(merge_lane(rows, lowest).unwrap_or_default().to_owned(), run.to_owned());
    }
    held
}

/// The task that takes over a stack's thread from one that goes.
pub fn stack_thread_heir<'a>(rows: &'a [Task], gone: &str) -> Option<&'a Task> {
    let on: Vec<&Task> = stacked_on(rows, gone).into_iter().filter(|t| is_task(t) && t.merges_into.is_none() && t.id != gone).collect();
    on.iter().find(|t| t.status != Status::Done).or_else(|| on.first()).copied()
}

pub struct Stack<'a> {
    pub bottom: &'a Task,
    pub levels: Vec<&'a Task>,
}

/// The stack a task is a level of, if it is of one.
pub fn stack_of<'a>(rows: &'a [Task], t: &'a Task) -> Option<Stack<'a>> {
    let below_of =
        |x: &'a Task| stacked_below(rows, x).and_then(|l| l.task).filter(|b| is_task(b) && b.project_id == x.project_id && b.profile_id == x.profile_id);
    let mut bottom = t;
    let mut down = HashSet::from([t.id.as_str()]);
    while let Some(below) = below_of(bottom) {
        if !down.insert(&below.id) {
            break;
        }
        bottom = below;
    }
    if !is_task(bottom) {
        return None;
    }
    let mut levels: Vec<&Task> = vec![];
    let mut next = vec![bottom];
    while let Some(x) = next.pop() {
        if levels.len() >= 256 || levels.iter().any(|l| l.id == x.id) {
            continue;
        }
        levels.push(x);
        next.extend(stacked_on(rows, &x.id).into_iter().rev().filter(|up| below_of(up).is_some_and(|b| b.id == x.id)));
    }
    (levels.len() > 1).then_some(Stack { bottom, levels })
}

/// The one line of a stack through a task, from its bottom up.
pub fn stack_line<'a>(rows: &'a [Task], t: &'a Task) -> Vec<&'a Task> {
    let mut bottom = t;
    let mut seen = HashSet::from([t.id.as_str()]);
    for _ in 0..64 {
        match stacked_below(rows, bottom).and_then(|l| l.task) {
            Some(below) if seen.insert(&below.id) => bottom = below,
            _ => break,
        }
    }
    let mut line = vec![bottom];
    for _ in 0..64 {
        let at = line[line.len() - 1];
        let free = |x: &&Task| is_task(x) && x.merges_into.is_none() && !line.iter().any(|l| l.id == x.id);
        let mut on: Vec<&Task> = stacked_on(rows, &at.id).into_iter().filter(free).collect();
        on.sort_by_key(|t| t.number);
        let Some(next) = on.iter().find(|x| x.github_stack.is_some()).or_else(|| on.first()) else { break };
        line.push(next);
    }
    line
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn task(id: &str) -> Task {
        Task { id: id.into(), key: format!("T-{id}"), created_at: id.into(), kind: TaskKind::Task, status: Status::Todo, use_worktree: true, ..Task::default() }
    }
    fn on(id: &str, below: &str) -> Task {
        Task { start_from: Some(StartFrom::Task { task_id: below.into() }), ..task(id) }
    }
    fn ids(tasks: &[&Task]) -> Vec<String> {
        tasks.iter().map(|t| t.id.clone()).collect()
    }

    #[test]
    fn a_stack_is_its_levels_from_the_bottom() {
        let rows = [task("a"), on("b", "a"), on("c", "b"), task("x")];
        let stack = stack_of(&rows, &rows[2]).unwrap();
        assert_eq!((stack.bottom.id.as_str(), ids(&stack.levels)), ("a", vec!["a".into(), "b".into(), "c".into()]));
        assert_eq!(ids(&stack_line(&rows, &rows[1])), ["a", "b", "c"]);
        assert!(stack_of(&rows, &rows[3]).is_none());
        assert!(stack_waits(&rows, &rows[1]));
    }

    #[test]
    fn a_merge_waits_for_what_it_merges_into() {
        let into = |id: &str, to: &str| Task { merges_into: Some(to.into()), merging: true, status: Status::ReadyForMerge, ..task(id) };
        let closed = Task { status: Status::Done, resolution: Some(Resolution::NotDone), ..task("z") };
        let rows = [task("a"), into("b", "a"), into("c", "z"), closed];
        assert_eq!(merge_lanes(&rows, false), [Some("a".to_owned())]);
        assert_eq!(ids(&queued_merges(&rows, Some("a"), false)), ["b"]);
        assert_eq!(
            held_reason_of(&rows, &rows[2]).as_deref(),
            Some("T-z, which this task merges into, was closed without being merged: choose where it merges now")
        );
        assert_eq!(target_state(&rows, &into("d", "gone")), Link::Deleted);
        assert_eq!(ids(&reaching(&rows, "a")), ["b"]);
    }
}

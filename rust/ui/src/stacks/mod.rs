//! Stacks on the board (board/stacks.ts, StackCard.tsx; HA-386, HA-388): a project's tasks grouped into stacks by
//! their levels' links (`stacked_below_id`), the column a gathered stack's card sits in, whether it can merge as a
//! whole. [`entries`] has what the columns show with stacks gathered, [`card`] the Stack card, its tab on a spread level
//! and the header's switch, [`board`] what the board does with a stack (its menu, its thread, merging it) and the dialog
//! of its title.

pub mod board;
pub mod card;
pub mod entries;

use std::collections::{HashMap, HashSet};

use huntaway_client::board::HostItem;
use huntaway_protocol::domain::{
    PrChecksOutcome, Resolution, ReviewState, StartFrom, Status as WireStatus, Task, TaskKind,
    TaskMergeApproval, TaskRestack,
};
use huntaway_widgets::Status;

pub type T = HostItem<Task>;
/// A board's tasks, by id.
pub type Tasks = indexmap::IndexMap<String, T>;

/// The board's status of a wire task.
pub fn status_of(t: &Task) -> Status {
    match t.status {
        WireStatus::Backlog => Status::Backlog,
        WireStatus::Todo => Status::Todo,
        WireStatus::InProgress => Status::InProgress,
        WireStatus::NeedsAttention => Status::NeedsAttention,
        WireStatus::InReview => Status::InReview,
        WireStatus::ReadyForMerge => Status::ReadyForMerge,
        WireStatus::Done => Status::Done,
    }
}

/// The id of the task `t` is stacked on, if it's a stack level (as the server's `db.stacked_below`).
pub fn stacked_below_id(t: &Task) -> Option<&str> {
    match (&t.kind, &t.merges_into, &t.start_from) {
        (TaskKind::Task, None, Some(StartFrom::Task { task_id })) => Some(task_id),
        _ => None,
    }
}

pub fn is_merged(t: &Task) -> bool {
    t.status == WireStatus::Done && t.resolution.unwrap_or(Resolution::Done) == Resolution::Done
}

pub fn ready_to_check(t: &Task) -> bool {
    t.status == WireStatus::InReview
        && !t.running
        && t.review
            .as_ref()
            .is_none_or(|r| r.state == ReviewState::Passed)
}

pub fn merge_awaits_approval(t: &Task) -> bool {
    t.merging && t.merge_approval == Some(TaskMergeApproval::Pending)
}

pub fn merge_queued(t: &Task) -> bool {
    t.merging && t.status == WireStatus::ReadyForMerge && !t.running && !merge_awaits_approval(t)
}

/// The pull request's checks, when they failed (`failedChecks`): `(failed, more)`.
pub fn failed_checks(t: &Task) -> Option<(Vec<String>, i64)> {
    let c = t.pr_checks.as_ref()?;
    let pr = t.pr_url.as_deref()?;
    let key = |u: &str| {
        u.split('#')
            .next()
            .unwrap_or(u)
            .trim_end_matches('/')
            .to_string()
    };
    (c.outcome == PrChecksOutcome::Failed && t.status != WireStatus::Done && key(pr) == key(&c.url))
        .then(|| {
            (
                c.failed.iter().map(|f| f.name.clone()).collect(),
                c.more_failed,
            )
        })
}

/// Done for two days by `now` (ms): off the kanban board.
pub fn is_archived(t: &Task, now: i64) -> bool {
    t.status == WireStatus::Done
        && t.done_at
            .as_deref()
            .and_then(crate::data::parse_time)
            .is_some_and(|at| at <= now - 2 * 86_400_000)
}

/// A stack: its levels from the bottom up, and what's beside it.
#[derive(Clone, Debug)]
pub struct Stack {
    /// `<host>:<bottom task's id>`: what its gathered or spread state is kept by.
    pub key: String,
    /// The task at the bottom, which keeps the stack's title.
    pub bottom: T,
    /// The main line, bottom first, in landing order.
    pub main: Vec<T>,
    /// The tasks beside it (forks, and what lands after them), in order.
    pub beside: Vec<T>,
    /// For a task beside the stack, the id of the task it lands after.
    pub after: HashMap<String, String>,
}

impl Stack {
    /// All of them: `main`, then `beside`.
    pub fn tasks(&self) -> impl Iterator<Item = &T> {
        self.main.iter().chain(self.beside.iter())
    }

    pub fn has(&self, id: &str) -> bool {
        self.tasks().any(|t| t.id == id)
    }
}

fn at(host: &str, id: &str) -> String {
    format!("{host}:{id}")
}

/// The stacks among `tasks` (`groupStacks`): from each task that isn't a level on another of them, up through what
/// lands after it. Where two land after the same level, the main line goes on with the one stacked on it on GitHub,
/// else the lowest numbered; the other, and what lands after it, is beside the stack. A stack has two tasks or more.
pub fn group_stacks(tasks: &[T]) -> Vec<Stack> {
    let all: HashSet<String> = tasks.iter().map(|t| at(&t.host_id, &t.id)).collect();
    let mut above: HashMap<String, Vec<T>> = HashMap::new();
    for t in tasks {
        if let Some(below) = stacked_below_id(t)
            && all.contains(&at(&t.host_id, below))
        {
            above
                .entry(at(&t.host_id, below))
                .or_default()
                .push(t.clone());
        }
    }
    for list in above.values_mut() {
        list.sort_by_key(|t| t.number);
    }
    let levels_on = |t: &T| {
        above
            .get(&at(&t.host_id, &t.id))
            .cloned()
            .unwrap_or_default()
    };
    let mut stacks = Vec::new();
    for bottom in tasks {
        let on_one =
            stacked_below_id(bottom).is_some_and(|b| all.contains(&at(&bottom.host_id, b)));
        if on_one || levels_on(bottom).is_empty() {
            continue;
        }
        let mut seen: HashSet<String> = HashSet::from([bottom.id.clone()]);
        let mut main = vec![bottom.clone()];
        let mut beside = Vec::new();
        let mut after = HashMap::new();
        fn beside_from(
            t: &T,
            from: &T,
            seen: &mut HashSet<String>,
            beside: &mut Vec<T>,
            after: &mut HashMap<String, String>,
            levels_on: &dyn Fn(&T) -> Vec<T>,
        ) {
            if !seen.insert(t.id.clone()) {
                return;
            }
            beside.push(t.clone());
            after.insert(t.id.clone(), from.id.clone());
            for up in levels_on(t) {
                beside_from(&up, t, seen, beside, after, levels_on);
            }
        }
        let mut level = Some(bottom.clone());
        while let Some(cur) = level {
            let ups: Vec<T> = levels_on(&cur)
                .into_iter()
                .filter(|t| !seen.contains(&t.id))
                .collect();
            let next = ups
                .iter()
                .find(|t| t.github_stack.is_some())
                .or(ups.first())
                .cloned();
            if let Some(n) = &next {
                seen.insert(n.id.clone());
                main.push(n.clone());
            }
            for t in &ups {
                if next.as_ref().is_none_or(|n| n.id != t.id) {
                    beside_from(t, &cur, &mut seen, &mut beside, &mut after, &levels_on);
                }
            }
            level = next;
        }
        stacks.push(Stack {
            key: at(&bottom.host_id, &bottom.id),
            bottom: bottom.clone(),
            main,
            beside,
            after,
        });
    }
    stacks
}

/// The order the column of a gathered stack's card is picked in, by its open levels' statuses.
const COLUMN_ORDER: [WireStatus; 6] = [
    WireStatus::NeedsAttention,
    WireStatus::InProgress,
    WireStatus::InReview,
    WireStatus::ReadyForMerge,
    WireStatus::Todo,
    WireStatus::Backlog,
];

/// The column a gathered stack's card sits in (`stackColumn`); Done once every level is.
pub fn stack_column(s: &Stack) -> WireStatus {
    let open: Vec<WireStatus> = s
        .tasks()
        .map(|t| t.status)
        .filter(|st| *st != WireStatus::Done)
        .collect();
    COLUMN_ORDER
        .into_iter()
        .find(|st| open.contains(st))
        .unwrap_or(WireStatus::Done)
}

pub fn open_main(s: &Stack) -> Vec<&T> {
    s.main
        .iter()
        .filter(|t| t.status != WireStatus::Done)
        .collect()
}

/// The level the stack's landing waits on: its lowest open main-line level.
pub fn lands_next(s: &Stack) -> Option<&T> {
    open_main(s).into_iter().next()
}

pub fn stack_run(s: &Stack) -> Option<String> {
    open_main(s).into_iter().find_map(|t| t.stack_run.clone())
}

/// The quoted title of a level, which is how the card names one.
pub fn named(t: &Task) -> String {
    format!("“{}”", t.title)
}

/// "“A”", "“A” and “B”", "“A”, “B” and 2 more".
pub fn names_of(tasks: &[&T], max: usize) -> String {
    let take = if tasks.len() > max { max - 1 } else { max };
    let names: Vec<String> = tasks.iter().take(take).map(|t| named(t)).collect();
    if tasks.len() > max {
        return format!(
            "{} and {} more",
            names.join(", "),
            tasks.len() - names.len()
        );
    }
    match names.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn status_label(t: &Task) -> String {
    status_of(t).label().to_lowercase()
}

fn not_through_why(t: &Task) -> String {
    if t.status != WireStatus::InReview {
        return status_label(t);
    }
    if t.running {
        return "its agent is working".into();
    }
    match t.review.as_ref().map(|r| r.state) {
        Some(ReviewState::Running) => "being reviewed".into(),
        Some(ReviewState::Issues) => "its review found issues".into(),
        _ => "its review didn't finish".into(),
    }
}

/// Whether a stack can merge as a whole now (`mergeCheck`), and if not why.
pub struct MergeCheck {
    pub ok: bool,
    pub reason: Option<String>,
    /// The open main-line levels that aren't through review yet.
    pub waiting: Vec<String>,
}

pub fn merge_check(s: &Stack, all: &Tasks) -> MergeCheck {
    let no = |reason: String, waiting: Vec<String>| MergeCheck {
        ok: false,
        reason: Some(reason),
        waiting,
    };
    let open = open_main(s);
    if open.is_empty() {
        return no("Every level of the stack has landed.".into(), vec![]);
    }
    if stack_run(s).is_some() {
        return no("The stack is merging.".into(), vec![]);
    }
    let waiting: Vec<&T> = open
        .iter()
        .copied()
        .filter(|t| !ready_to_check(t) && t.status != WireStatus::ReadyForMerge)
        .collect();
    if !waiting.is_empty() {
        return no(
            format!(
                "Not through review yet: {}.",
                waiting
                    .iter()
                    .map(|t| format!("{} ({})", named(t), not_through_why(t)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            waiting.iter().map(|t| t.id.clone()).collect(),
        );
    }
    if !open.iter().any(|t| t.status == WireStatus::InReview) {
        return no(
            "Every open level is in Ready for merge already.".into(),
            vec![],
        );
    }
    let ids: HashSet<&str> = open.iter().map(|t| t.id.as_str()).collect();
    let incoming: Vec<&T> = all
        .values()
        .filter(|t| {
            t.status != WireStatus::Done
                && t.merges_into.as_deref().is_some_and(|m| ids.contains(m))
                && t.host_id == s.bottom.host_id
        })
        .collect();
    if !incoming.is_empty() {
        let into = |t: &T| {
            open.iter()
                .find(|l| Some(l.id.as_str()) == t.merges_into.as_deref())
                .map_or("a level".to_string(), |l| named(l))
        };
        return no(
            format!(
                "Tasks merge into a level first: {}.",
                incoming
                    .iter()
                    .map(|t| format!("{} into {}", named(t), into(t)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            vec![],
        );
    }
    let low = open[0];
    if let Some(below_id) = stacked_below_id(low) {
        let below = all.get(below_id);
        if below.is_none_or(|b| b.status == WireStatus::Done && !is_merged(b)) {
            return no(
                format!(
                    "{} waits for you to choose where it goes, as the level below it was {}.",
                    named(low),
                    if below.is_some() {
                        "closed without being merged"
                    } else {
                        "deleted"
                    }
                ),
                vec![],
            );
        }
    }
    MergeCheck {
        ok: true,
        reason: None,
        waiting: vec![],
    }
}

/// The stack's title: its own, else its bottom task's.
pub fn stack_title(s: &Stack) -> String {
    s.bottom
        .stack_title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or(&s.bottom.title)
        .to_string()
}

/// "Stack #12" for one on GitHub, else "Stack".
fn stack_name(s: &Stack) -> String {
    match s.main.iter().find_map(|t| t.github_stack) {
        Some(n) => format!("Stack #{n}"),
        None => "Stack".into(),
    }
}

/// What the next level is doing, after "“Title” lands next: ".
fn next_why(t: &Task) -> &'static str {
    match t.status {
        WireStatus::ReadyForMerge => {
            if t.running {
                "it's merging"
            } else if t.restack == Some(TaskRestack::Due) {
                "it's being restacked"
            } else if merge_queued(t) {
                "queued to merge"
            } else {
                "it waits to merge"
            }
        }
        WireStatus::InReview => {
            if t.running {
                "its agent is working"
            } else {
                match t.review.as_ref().map(|r| r.state) {
                    Some(ReviewState::Running) => "it's being reviewed",
                    Some(ReviewState::Passed) => "it passed review",
                    Some(ReviewState::Issues) => "its review found issues",
                    _ => "it's in review",
                }
            }
        }
        WireStatus::InProgress => {
            if t.running && t.agent_wait.is_some() {
                "its agent is waiting"
            } else if t.running && t.background_work.as_ref().is_some_and(|b| b.idle) {
                "its agent is idle"
            } else if t.running {
                "its agent is working on it"
            } else {
                "it's in progress"
            }
        }
        _ => "it isn't started yet",
    }
}

// ---- the task view's parts on a stack level (StackedOn.tsx; its sections are task::levels) ---------------------------

/// A task's key as the task view names it: its project's prefix and number.
fn key_in(board: &huntaway_client::board::Board, t: &T) -> String {
    let project = t.project_id.as_deref().and_then(|id| {
        board
            .projects
            .iter()
            .find(|p| p.host_id == t.host_id && p.id == id)
    });
    match project {
        Some(p) => format!("{}-{}", p.key, t.number),
        None => t.key.clone(),
    }
}

/// The open stack levels on task `id`, in number order (`useOpenLevels`).
pub fn open_levels<'a>(
    board: &'a huntaway_client::board::Board,
    host: &str,
    id: &str,
) -> Vec<&'a T> {
    let mut levels: Vec<&T> = board
        .tasks
        .values()
        .filter(|t| {
            &*t.host_id == host && stacked_below_id(t) == Some(id) && t.status != WireStatus::Done
        })
        .collect();
    levels.sort_by_key(|t| t.number);
    levels
}

/// What a stack level's merge waits for in Ready for merge (`useStackWait`): the task below to be merged, or the
/// board's restack of it.
pub fn stack_wait(task: &T, board: &huntaway_client::board::Board) -> Option<String> {
    if task.status != WireStatus::ReadyForMerge {
        return None;
    }
    let github = task.github_stack.is_some();
    let by = if github { "GitHub" } else { "the board" };
    let below_id = stacked_below_id(task);
    let below = below_id.and_then(|id| board.tasks.get(id));
    let key = below.map_or_else(|| "the task below".to_string(), |b| key_in(board, b));
    let restack = task.restack;
    if restack == Some(TaskRestack::Due) {
        return Some(format!(
            "{key} is merged: it waits for {by} to restack it onto where that went, then merges there."
        ));
    }
    if restack == Some(TaskRestack::Conflict) {
        return Some(format!(
            "{key} is merged, but the board couldn't restack it onto where that went: it waits for its agent to."
        ));
    }
    let b = below?;
    if is_merged(b) || b.status == WireStatus::Done {
        return None;
    }
    Some(format!(
        "Waits for {key}, which it {}, to be merged. Then {by} restacks it onto where that went, and it merges there.",
        if github {
            "is stacked on (on GitHub)"
        } else {
            "lands after"
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extras::tests::task;

    #[test]
    fn groups_a_stack_with_a_fork_beside_it() {
        let tasks = vec![
            task("a", 1, "in_review", None),
            task("b", 2, "in_review", Some("a")),
            task("c", 3, "todo", Some("b")),
            // A second task landing after `a`: beside the stack, and what lands after it too.
            task("d", 4, "todo", Some("a")),
            task("e", 5, "todo", Some("d")),
            task("x", 6, "todo", None),
        ];
        let stacks = group_stacks(&tasks);
        assert_eq!(stacks.len(), 1);
        let s = &stacks[0];
        let ids = |l: &[T]| l.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&s.main), ["a", "b", "c"]);
        assert_eq!(ids(&s.beside), ["d", "e"]);
        assert_eq!(s.after["d"], "a");
        assert_eq!(stack_column(s), WireStatus::InReview);
        assert_eq!(lands_next(s).unwrap().id, "a");
        let all: Tasks = tasks.iter().map(|t| (t.id.clone(), t.clone())).collect();
        let check = merge_check(s, &all);
        assert!(!check.ok);
        assert_eq!(check.waiting, ["c"]);
        assert_eq!(
            check.reason.as_deref(),
            Some("Not through review yet: “c” (to do).")
        );
    }

    #[test]
    fn names_levels_by_title() {
        let tasks = [
            task("a", 1, "todo", None),
            task("b", 2, "todo", None),
            task("c", 3, "todo", None),
            task("d", 4, "todo", None),
        ];
        let refs: Vec<&T> = tasks.iter().collect();
        assert_eq!(names_of(&refs[..1], 3), "“a”");
        assert_eq!(names_of(&refs[..2], 3), "“a” and “b”");
        assert_eq!(names_of(&refs, 3), "“a”, “b” and 2 more");
    }
}

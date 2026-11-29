//! Stacks on the board (board/stacks.ts, StackCard.tsx; HA-386, HA-388): a project's tasks grouped into stacks by
//! their levels' links (`stacked_below_id`), the column a gathered stack's card sits in, whether it can merge as a
//! whole, and the Stack card: a pile with what the stack is for, what its landing waits on and what's wrong, and a bar
//! with a part for each level. The card names a level by its title, never its key.

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, App, Entity, FontWeight, HighlightStyle, Hsla, IntoElement, ParentElement,
    SharedString, Styled, StyledText, Window, div, prelude::*, px,
};
use huntaway_client::board::HostItem;
use huntaway_protocol::domain::{
    PrChecksOutcome, Resolution, ReviewState, StartFrom, Status as WireStatus, Task, TaskKind,
    TaskMergeApproval, TaskRestack, TaskType,
};
use huntaway_widgets::status::running_dot;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::{Icon, Status, icon};

use crate::extras::Extras;

pub type T = HostItem<Task>;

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
const COLUMN_ORDER: [Status; 6] = [
    Status::NeedsAttention,
    Status::InProgress,
    Status::InReview,
    Status::ReadyForMerge,
    Status::Todo,
    Status::Backlog,
];

/// The column a gathered stack's card sits in (`stackColumn`); Done once every level is.
pub fn stack_column(s: &Stack) -> Status {
    let open: Vec<Status> = s
        .tasks()
        .filter(|t| t.status != WireStatus::Done)
        .map(|t| status_of(t))
        .collect();
    COLUMN_ORDER
        .into_iter()
        .find(|st| open.contains(st))
        .unwrap_or(Status::Done)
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

pub fn merge_check(s: &Stack, all: &HashMap<String, &T>) -> MergeCheck {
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
    let incoming: Vec<&&T> = all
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

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Muted,
    Attention,
    Failed,
    Faint,
}

struct Note {
    tone: Tone,
    icon: Icon,
    icon_color: Option<Hsla>,
    /// The text, and the part of it in the text's colour (the next level's name).
    text: String,
    strong: Option<std::ops::Range<usize>>,
}

/// How many problem lines the card lists before it counts the rest.
const MAX_PROBLEMS: usize = 3;

fn notes(
    s: &Stack,
    all: &HashMap<String, &T>,
    check: &MergeCheck,
    hidden: usize,
    narrow: bool,
) -> Vec<Note> {
    let mut notes = Vec::new();
    let note = |tone, icon, icon_color: Option<Hsla>, text: String| Note {
        tone,
        icon,
        icon_color,
        text,
        strong: None,
    };
    let open: Vec<&T> = s.tasks().filter(|t| t.status != WireStatus::Done).collect();
    let run = stack_run(s);
    let merge: Hsla = theme::status(Status::ReadyForMerge).into();
    let attention: Hsla = theme::status(Status::NeedsAttention).into();
    if run.is_some() {
        notes.push(note(
            Tone::Muted,
            Icon::GitMerge,
            Some(merge),
            format!(
                "Merging the stack: {} of {} landed",
                s.main.iter().filter(|t| is_merged(t)).count(),
                s.main.len()
            ),
        ));
    }
    let approvals: Vec<&&T> = open.iter().filter(|t| merge_awaits_approval(t)).collect();
    if !approvals.is_empty() {
        notes.push(note(
            Tone::Muted,
            Icon::ShieldQuestionMark,
            Some(merge),
            if approvals.len() == 1 {
                format!("{}: its merge needs your approval", named(approvals[0]))
            } else {
                format!("{} merges need your approval", approvals.len())
            },
        ));
    }
    let mut problems = Vec::new();
    for t in &open {
        if t.status == WireStatus::NeedsAttention {
            problems.push(note(
                Tone::Attention,
                Icon::CircleAlert,
                Some(attention),
                format!("{} needs your attention", named(t)),
            ));
        }
        if t.restack == Some(TaskRestack::Conflict) {
            problems.push(note(
                Tone::Attention,
                Icon::CircleAlert,
                Some(attention),
                format!("{}: restack conflict", named(t)),
            ));
        }
        if let Some(below) = stacked_below_id(t) {
            let gone = all.get(below);
            if gone.is_none_or(|g| g.status == WireStatus::Done && !is_merged(g)) {
                problems.push(note(
                    Tone::Attention,
                    Icon::CircleAlert,
                    Some(attention),
                    format!("{} waits for you to choose where it goes", named(t)),
                ));
            }
        }
        if let Some((failed, more)) = failed_checks(t) {
            let n = failed.len() as i64 + more;
            problems.push(note(
                Tone::Failed,
                Icon::CircleX,
                None,
                format!(
                    "{}: {n} check{} failed",
                    named(t),
                    if n == 1 { "" } else { "s" }
                ),
            ));
        }
    }
    let many = problems.len() > MAX_PROBLEMS;
    let n_problems = problems.len();
    notes.extend(
        problems
            .into_iter()
            .take(if many { MAX_PROBLEMS - 1 } else { MAX_PROBLEMS }),
    );
    if many {
        notes.push(note(
            Tone::Attention,
            Icon::CircleAlert,
            None,
            format!(
                "and {} more things to see to",
                n_problems - MAX_PROBLEMS + 1
            ),
        ));
    }
    let next = lands_next(s);
    if open.is_empty() {
        notes.push(note(
            Tone::Muted,
            Icon::CheckCheck,
            Some(theme::status(Status::Done).into()),
            if s.tasks().all(|t| is_merged(t)) {
                "Every level has landed".into()
            } else {
                "Every level is done".into()
            },
        ));
    } else if let Some(n) = next.filter(|n| {
        run.is_none() && n.status != WireStatus::NeedsAttention && !merge_awaits_approval(n)
    }) {
        let name = named(n);
        notes.push(Note {
            tone: Tone::Muted,
            icon: Icon::Layers,
            icon_color: Some(theme::status(status_of(n)).into()),
            strong: Some(0..name.len()),
            text: format!("{name} lands next: {}", next_why(n)),
        });
    } else if next.is_none() {
        notes.push(note(
            Tone::Muted,
            Icon::Layers,
            None,
            "Its main line has landed: the tasks beside it land on their own".into(),
        ));
    }
    if run.is_none() && !open_main(s).is_empty() {
        let near = matches!(stack_column(s), Status::InReview | Status::ReadyForMerge);
        if check.ok {
            notes.push(note(
                Tone::Muted,
                Icon::GitMerge,
                Some(merge),
                if narrow {
                    "Ready to merge the whole stack: Merge the stack in its menu".into()
                } else {
                    "Ready to merge the whole stack: drag it to Ready for merge".into()
                },
            ));
        } else if near && !check.waiting.is_empty() {
            let waiting: Vec<&T> = check
                .waiting
                .iter()
                .filter_map(|id| s.tasks().find(|t| &t.id == id))
                .collect();
            notes.push(note(
                Tone::Faint,
                Icon::GitMerge,
                None,
                format!(
                    "To merge the stack: {} {} through review yet",
                    names_of(&waiting, 3),
                    if waiting.len() == 1 {
                        "isn't"
                    } else {
                        "aren't"
                    }
                ),
            ));
        }
    }
    if hidden > 0 {
        notes.push(note(
            Tone::Faint,
            Icon::ListFilter,
            None,
            format!(
                "{hidden} of its levels {} match the filters",
                if hidden == 1 { "doesn't" } else { "don't" }
            ),
        ));
    }
    notes
}

/// Where each gathered stack's card goes on the kanban board (`columnEntries`, without the filters): its levels leave
/// their columns, and its card goes in its column, in the place of its level there that comes first by hand.
#[derive(Default, Clone)]
pub struct Placement {
    pub stacks: Vec<Stack>,
    /// The tasks gathered into a card, which leave their columns.
    pub gathered: HashSet<String>,
    /// For each card, by its anchor's id: the stack (by index) and the column.
    pub cards: HashMap<String, (usize, Status)>,
}

impl Placement {
    pub fn new(stacks: Vec<Stack>, gathered: impl Fn(&Stack) -> bool, now: i64) -> Self {
        let mut p = Placement::default();
        for (i, s) in stacks.iter().enumerate() {
            if !gathered(s) || s.tasks().all(|t| is_archived(t, now)) {
                continue;
            }
            let live: Vec<&T> = s.tasks().filter(|t| !is_archived(t, now)).collect();
            let col = stack_column(s);
            let mut here: Vec<&&T> = live.iter().filter(|t| status_of(t) == col).collect();
            here.sort_by(|a, b| {
                a.position
                    .total_cmp(&b.position)
                    .then_with(|| a.created_at.cmp(&b.created_at))
            });
            let anchor = here.first().map_or(&s.bottom, |t| **t);
            p.gathered.extend(s.tasks().map(|t| t.id.clone()));
            p.cards.insert(anchor.id.clone(), (i, col));
        }
        p.stacks = stacks;
        p
    }

    /// The stack whose card stands for task `id` in column `status`.
    pub fn card(&self, id: &str, status: Status) -> Option<&Stack> {
        self.cards
            .get(id)
            .filter(|(_, col)| *col == status)
            .map(|(i, _)| &self.stacks[*i])
    }

    /// The anchors of the cards in column `status`, which the column's tasks don't have (a card's column isn't its
    /// anchor's when that one isn't open): `(anchor id, position, created at)`.
    pub fn anchors(&self, status: Status) -> Vec<(&str, f64, &str)> {
        self.cards
            .iter()
            .filter(|(_, (_, col))| *col == status)
            .filter_map(|(id, (i, _))| {
                let s = &self.stacks[*i];
                s.tasks()
                    .find(|t| &t.id == id)
                    .map(|t| (id.as_str(), t.position, t.created_at.as_str()))
            })
            .collect()
    }

    pub fn hides(&self, id: &str) -> bool {
        self.gathered.contains(id) && !self.cards.contains_key(id)
    }
}

/// A part of the bar for each level, in landing order, in its status colour; a gap, then the tasks beside it.
fn stack_bar(s: &Stack) -> impl IntoElement {
    let part = |t: &T| {
        let closed = t.status == WireStatus::Done && !is_merged(t);
        let st = status_of(t);
        let color: Hsla = if closed {
            theme::line_strong().into()
        } else {
            theme::status(st).into()
        };
        let faded = !t.running && matches!(st, Status::Todo | Status::Backlog);
        div()
            .flex_1()
            .min_w_0()
            .h(px(6.))
            .rounded_full()
            .bg(if faded { alpha(color, 0.45) } else { color })
            .when(failed_checks(t).is_some(), |d| {
                d.border_1().border_color(theme::tw::red_400())
            })
    };
    div()
        .mt(px(12.))
        .flex()
        .items_center()
        .gap(px(3.))
        .children(s.main.iter().map(part))
        .when(!s.beside.is_empty(), |d| {
            d.child(
                div()
                    .mx(px(4.))
                    .size(px(4.))
                    .flex_none()
                    .rounded_full()
                    .bg(theme::line_strong()),
            )
            .children(s.beside.iter().map(part))
        })
}

/// A small square button on the card's header (`h-6 w-6 rounded-md border bg-raised`).
fn header_button(
    id: SharedString,
    ic: Icon,
    color: Hsla,
    border: Hsla,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .my(px(-4.))
        .size(px(24.))
        .rounded(px(6.))
        .border_1()
        .border_color(border)
        .bg(theme::raised())
        .cursor_pointer()
        .child(icon(ic, 13., color))
}

/// A gathered stack's card on the kanban board (`StackCard`).
pub fn stack_card(this: &Entity<Extras>, s: &Stack, window: &Window, cx: &App) -> AnyElement {
    let e = this.read(cx);
    let all: HashMap<String, &T> = e.board.tasks.iter().map(|(k, v)| (k.clone(), v)).collect();
    let narrow = huntaway_widgets::narrow(window) || huntaway_widgets::touch();
    let thread = e.board.tasks.values().find(|t| {
        t.kind == TaskKind::Task
            && t.task_type == Some(TaskType::Stack)
            && t.host_id == s.bottom.host_id
            && t.parent_id.as_deref().is_some_and(|p| s.has(p))
    });
    let thread_asks = thread.is_some_and(|t| t.status == WireStatus::NeedsAttention);
    let attention = thread_asks || s.tasks().any(|t| t.status == WireStatus::NeedsAttention);
    let running = thread.is_some_and(|t| t.running) || s.tasks().any(|t| t.running);
    let fresh = s
        .tasks()
        .any(|t| t.status == WireStatus::InReview && t.review_unread == Some(true));
    let check = merge_check(s, &all);
    let notes = notes(s, &all, &check, 0, narrow);
    let description = s
        .bottom
        .stack_description
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_string);
    let title = stack_title(s);
    let levels = if s.beside.is_empty() {
        format!("{} levels", s.main.len())
    } else {
        format!("{} levels +{} beside", s.main.len(), s.beside.len())
    };
    let key = s.key.clone();
    let spread = {
        let this = this.clone();
        let key = key.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            this.update(cx, |e, cx| e.set_gathered(&key, false, cx));
        }
    };
    let pile = |inset: f32, bottom: f32| {
        div()
            .absolute()
            .left(px(inset))
            .right(px(inset))
            .bottom(px(bottom))
            .h(px(20.))
            .rounded_b(px(8.))
            .border_1()
            .border_color(theme::line_strong())
            .bg(theme::panel_2())
    };
    let tone_color = |tone: Tone| -> Hsla {
        match tone {
            Tone::Muted => theme::muted().into(),
            Tone::Attention => alpha(theme::tw::amber_200(), 0.9),
            Tone::Failed => theme::tw::red_400().into(),
            Tone::Faint => theme::faint().into(),
        }
    };
    div()
        .id(SharedString::from(format!("stack-{key}")))
        .flex_none()
        .relative()
        .pb(px(12.))
        .child(pile(16., 0.))
        .child(pile(8., 6.))
        .child(
            div()
                .id(SharedString::from(format!("stack-card-{key}")))
                .relative()
                .rounded(px(8.))
                .border_1()
                .border_color(if attention {
                    alpha(theme::status(Status::NeedsAttention), 0.45)
                } else {
                    alpha(theme::accent(), 0.45)
                })
                .bg(theme::panel_2())
                .p(px(12.))
                .cursor_pointer()
                .hover(|st| st.bg(theme::raised()))
                .child(
                    div()
                        .mb(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_px(11.)
                        .line_height(px(16.5))
                        .text_color(theme::faint())
                        .child(icon(Icon::Layers, 12., theme::accent()))
                        .child(
                            div()
                                .flex_none()
                                .text_color(theme::accent())
                                .child(stack_name(s)),
                        )
                        .child(div().truncate().child(huntaway_a11y::text(levels)))
                        .child(
                            div()
                                .ml_auto()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(6.))
                                .when(fresh, |d| {
                                    d.child(
                                        div()
                                            .size(px(8.))
                                            .rounded_full()
                                            .bg(theme::status(Status::InReview)),
                                    )
                                })
                                .when(running, |d| d.child(running_dot()))
                                .child(header_button(
                                    format!("stack-thread-{key}").into(),
                                    Icon::MessagesSquare,
                                    if thread_asks {
                                        theme::status(Status::NeedsAttention).into()
                                    } else {
                                        theme::muted().into()
                                    },
                                    if thread_asks {
                                        alpha(theme::status(Status::NeedsAttention), 0.6)
                                    } else {
                                        theme::line_strong().into()
                                    },
                                ))
                                .child(
                                    header_button(
                                        format!("stack-spread-{key}").into(),
                                        Icon::UnfoldVertical,
                                        theme::muted().into(),
                                        theme::line_strong().into(),
                                    )
                                    .on_click(spread),
                                ),
                        ),
                )
                .child(
                    div()
                        .text_px(13.)
                        .line_height(px(17.875))
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text(title)),
                )
                .when_some(description, |d, desc| {
                    d.child(
                        div()
                            .mt(px(4.))
                            .text_px(12.)
                            .line_height(px(16.5))
                            .text_color(theme::muted())
                            .line_clamp(3)
                            .child(huntaway_a11y::text(desc)),
                    )
                })
                .when(!notes.is_empty(), |d| {
                    d.child(
                        div()
                            .mt(px(10.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .text_px(11.5)
                            .line_height(px(15.8125))
                            .children(notes.into_iter().map(|n| {
                                let color = tone_color(n.tone);
                                let text =
                                    StyledText::new(n.text).with_highlights(n.strong.map(|r| {
                                        (
                                            r,
                                            HighlightStyle {
                                                color: Some(theme::fg().into()),
                                                ..Default::default()
                                            },
                                        )
                                    }));
                                div()
                                    .flex()
                                    .items_start()
                                    .gap(px(6.))
                                    .text_color(color)
                                    .child(div().mt(px(2.)).flex_none().child(icon(
                                        n.icon,
                                        12.,
                                        n.icon_color.unwrap_or(color),
                                    )))
                                    .child(div().min_w_0().child(text))
                            })),
                    )
                })
                .child(stack_bar(s)),
        )
        .into_any_element()
}

/// On a card of a spread stack: its place in the stack ("2 of 3", or "beside"), and the button that gathers it again
/// (`StackTab`). The card under it is pushed down 10px.
pub fn stack_tab(this: &Entity<Extras>, task_id: &str, cx: &App) -> Option<AnyElement> {
    let e = this.read(cx);
    let s = e.spread_stack_of(task_id)?;
    let i = s.main.iter().position(|t| t.id == task_id);
    let label = match i {
        Some(i) => format!("{} of {}", i + 1, s.main.len()),
        None => "beside".into(),
    };
    let key = s.key.clone();
    let this = this.clone();
    Some(
        div()
            .id(SharedString::from(format!("stack-tab-{task_id}")))
            .absolute()
            .top(px(1.))
            .right(px(8.))
            .flex()
            .items_center()
            .gap(px(4.))
            .h(px(18.))
            .px(px(6.))
            .rounded_full()
            .border_1()
            .border_color(alpha(theme::accent(), 0.5))
            .bg(gpui::rgb(0x1b1b30))
            .text_px(10.)
            .line_height(px(15.))
            .font_weight(FontWeight::NORMAL)
            .text_color(theme::accent())
            .cursor_pointer()
            .child(icon(Icon::Layers, 10., theme::accent()))
            .child(huntaway_a11y::text(label))
            .child(icon(Icon::FoldVertical, 10., alpha(theme::accent(), 0.7)))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                this.update(cx, |e, cx| e.set_gathered(&key, true, cx));
            })
            .into_any_element(),
    )
}

/// The top bar's switch that gathers or spreads every stack at once (`StacksSwitch`).
/// Labelled where the board is roomy (`WIDE_VIEWS`: 1500px beside the sidebar).
pub fn stacks_switch(this: &Entity<Extras>, window: &Window, cx: &App) -> Option<AnyElement> {
    let labelled = window.viewport_size().width >= px(1500. + 240.);
    let e = this.read(cx);
    if e.placement().stacks.is_empty() || e.view != crate::extras::View::Board {
        return None;
    }
    let gathered = e.gathered;
    let this = this.clone();
    Some(
        div()
            .id("stacks-switch")
            .mr(px(4.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(28.))
            .px(px(8.))
            .rounded(px(6.))
            .border_1()
            .text_tw_xs()
            .when(gathered, |d| {
                d.border_color(alpha(theme::accent(), 0.4))
                    .bg(alpha(theme::accent(), 0.08))
                    .text_color(theme::fg())
            })
            .when(!gathered, |d| {
                d.border_color(theme::line()).text_color(theme::muted())
            })
            .cursor_pointer()
            .child(icon(
                Icon::Layers,
                13.,
                if gathered {
                    theme::accent()
                } else {
                    theme::muted()
                },
            ))
            .when(labelled, |d| {
                d.child(huntaway_a11y::text("Stacks gathered"))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(14.))
                    .w(px(24.))
                    .px(px(2.))
                    .rounded_full()
                    .when(gathered, |d| d.justify_end().bg(theme::accent()))
                    .when(!gathered, |d| d.justify_start().bg(theme::line_strong()))
                    .child(div().size(px(10.)).rounded_full().bg(gpui::white())),
            )
            .on_click(move |_, _, cx| {
                this.update(cx, |e, cx| e.gather_all(!gathered, cx));
            })
            .into_any_element(),
    )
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
        assert_eq!(stack_column(s), Status::InReview);
        assert_eq!(lands_next(s).unwrap().id, "a");
        let all: HashMap<String, &T> = tasks.iter().map(|t| (t.id.clone(), t)).collect();
        let check = merge_check(s, &all);
        assert!(!check.ok);
        assert_eq!(check.waiting, ["c"]);
        assert_eq!(
            check.reason.as_deref(),
            Some("Not through review yet: “c” (to do).")
        );
        let p = Placement::new(stacks.clone(), |_| true, 0);
        assert!(p.card("a", Status::InReview).is_some());
        assert!(p.hides("c") && p.hides("e") && !p.hides("x"));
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

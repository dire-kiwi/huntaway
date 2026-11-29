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

/// A part of the bar for each level, in landing order, in its status colour; a gap, then the tasks beside it. Each is a
/// button named for its level (`labels`, by id), which opens it.
fn stack_bar(
    s: &Stack,
    labels: Vec<(String, String)>,
    app: &Entity<crate::app::AppState>,
) -> impl IntoElement {
    let label_of = |id: &str| {
        labels
            .iter()
            .find(|(i, _)| i == id)
            .map(|(_, l)| l.clone())
            .unwrap_or_default()
    };
    let part = |t: &T| {
        let label = label_of(&t.id);
        let (app, id) = (app.clone(), t.id.clone());
        let closed = t.status == WireStatus::Done && !is_merged(t);
        let st = status_of(t);
        let color: Hsla = if closed {
            theme::line_strong().into()
        } else {
            theme::status(st).into()
        };
        let faded = !t.running && matches!(st, Status::Todo | Status::Backlog);
        div()
            .id(SharedString::from(format!("stack-part-{}", t.id)))
            .child(huntaway_a11y::open(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                    .name(label.clone())
                    .title(label)
                    .attr("data-part", t.id.clone()),
            ))
            .flex_1()
            .min_w_0()
            .my(px(-4.))
            .py(px(4.))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                app.update(cx, |a, cx| a.open_task(&id, cx));
            })
            .child(
                div()
                    .h(px(6.))
                    .rounded_full()
                    .bg(if faded { alpha(color, 0.45) } else { color })
                    .when(failed_checks(t).is_some(), |d| {
                        d.border_1().border_color(theme::tw::red_400())
                    }),
            )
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

/// A gathered stack being dragged (to Ready for merge, which merges it whole).
#[derive(Clone, Debug)]
pub struct DraggedStack {
    pub key: String,
    pub title: String,
    pub width: f32,
}

impl gpui::Render for DraggedStack {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .w(px(self.width))
            .opacity(0.75)
            .rounded(px(8.))
            .border_1()
            .border_color(alpha(theme::accent(), 0.45))
            .bg(theme::raised())
            .p(px(12.))
            .font_family(theme::SANS)
            .flex()
            .items_center()
            .gap(px(6.))
            .child(icon(Icon::Layers, 12., theme::accent()))
            .child(
                div()
                    .text_px(13.)
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(self.title.clone())),
            )
    }
}

/// A level's name in a bar part's label: its key, as the board shows it.
fn part_label(e: &Extras, t: &T) -> String {
    let st = match status_of(t) {
        Status::Backlog => "Backlog",
        Status::Todo => "To do",
        Status::InProgress => "In progress",
        Status::NeedsAttention => "Needs attention",
        Status::InReview => "In review",
        Status::ReadyForMerge => "Ready for merge",
        Status::Done => match t.resolution {
            Some(Resolution::WontFix) => "Won't fix",
            Some(Resolution::NotDone) => "Not done",
            _ => "Done",
        },
    };
    format!(
        "{} {} · {st}{}{}",
        e.key_of(t),
        t.title,
        if t.running {
            ", its agent is working"
        } else {
            ""
        },
        if failed_checks(t).is_some() {
            ", checks failed"
        } else {
            ""
        }
    )
}

/// The level a click on the card opens: the one that lands next, else its top, else its bottom.
fn opens(s: &Stack) -> &T {
    lands_next(s).or(s.main.last()).unwrap_or(&s.bottom)
}

/// A gathered stack's card on the kanban board (`StackCard`): a click opens the level that lands next, a right-click
/// (or its menu button, on a phone) its menu, and it's dragged to Ready for merge to merge it whole.
pub fn stack_card(
    this: &Entity<Extras>,
    s: &Stack,
    env: &crate::board::card::CardEnv,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let view = env.view.clone();
    let app = env.app.clone();
    let panel = env.open.clone();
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
    let opens_task = opens(s).clone();
    let open = panel.as_deref().is_some_and(|id| s.has(id));
    let draggable = !open_main(s).is_empty() && !narrow;
    let parts: Vec<(String, String)> = s
        .tasks()
        .map(|t| (t.id.clone(), part_label(e, t)))
        .collect();
    let on_open = {
        let app = app.clone();
        let id = opens_task.id.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            app.update(cx, |a, cx| a.open_task(&id, cx));
        }
    };
    let on_menu = {
        let (view, key) = (view.clone(), key.clone());
        move |e: &gpui::MouseDownEvent, window: &mut Window, cx: &mut App| {
            if e.modifiers.control {
                return;
            }
            cx.stop_propagation();
            view.update(cx, |b, cx| b.open_stack_menu(&key, e.position, window, cx));
        }
    };
    let on_thread = {
        let (view, key) = (view.clone(), key.clone());
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            view.update(cx, |b, cx| b.open_stack_thread(&key, cx));
        }
    };
    let menu_button = {
        let (view, key) = (view.clone(), key.clone());
        move |e: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            let at = e.position();
            view.update(cx, |b, cx| b.open_stack_menu(&key, at, window, cx));
        }
    };
    let drag = DraggedStack {
        key: key.clone(),
        title: title.clone(),
        width: 0.,
    };
    let places = env.places.clone();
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
    let stack_node = huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
        .key(format!("stack:{key}"))
        .attr("data-stack", key.clone())
        .attr("data-drop-before", opens_task.id.clone());
    let mut card_node = huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
        .name(format!("Stack: {title}"))
        .title(format!("Opens {}", opens_task.title));
    if open {
        card_node = card_node.attr("aria-current", "true");
    }
    let measure_key = format!("stack:{key}");
    div()
        .id(SharedString::from(format!("stack-{key}")))
        .child(huntaway_a11y::open(stack_node))
        .flex_none()
        .relative()
        .pb(px(12.))
        .child(pile(16., 0.))
        .child(pile(8., 6.))
        .child(
            div()
                .id(SharedString::from(format!("stack-card-{key}")))
                .child(huntaway_a11y::open(card_node))
                .child(places.measure(measure_key.clone()))
                .on_click(on_open)
                .on_mouse_down(gpui::MouseButton::Right, on_menu)
                .when(draggable, |d| {
                    let places = places.clone();
                    d.on_drag(drag, move |d, _, _, cx| {
                        let mut d = d.clone();
                        d.width = places
                            .get(&format!("stack:{}", d.key))
                            .map_or(220., |b| f32::from(b.size.width));
                        cx.new(|_| d)
                    })
                })
                .when(open, |d| d.bg(theme::raised()))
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
                                .child(
                                    header_button(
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
                                    )
                                    .child(huntaway_a11y::open(
                                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                            .name("Open the stack's thread")
                                            .title(if thread_asks {
                                                "The stack's thread is asking you something"
                                            } else {
                                                "The stack's thread: message it to restack the stack, or anything else about the stack as a whole"
                                            }),
                                    ))
                                    .on_click(on_thread),
                                )
                                .child(
                                    header_button(
                                        format!("stack-spread-{key}").into(),
                                        Icon::UnfoldVertical,
                                        theme::muted().into(),
                                        theme::line_strong().into(),
                                    )
                                    .child(huntaway_a11y::open(
                                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                            .name("Spread the stack")
                                            .title("Spread the stack: show its levels' own cards"),
                                    ))
                                    .on_click(spread),
                                )
                                .when(narrow, |d| {
                                    d.child(
                                        div()
                                            .id(SharedString::from(format!("stack-menu-{key}")))
                                            .child(huntaway_a11y::open(
                                                huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                                    .name("Stack menu")
                                                    .title("Stack menu")
                                                    .attr("aria-haspopup", "menu"),
                                            ))
                                            .flex()
                                            .flex_none()
                                            .items_center()
                                            .justify_center()
                                            .my(px(-8.))
                                            .mr(px(-8.))
                                            .size(px(32.))
                                            .rounded(px(6.))
                                            .cursor_pointer()
                                            .hover(|st| st.bg(theme::white(0.05)))
                                            .child(icon(Icon::Ellipsis, 16., theme::faint()))
                                            .on_click(menu_button),
                                    )
                                }),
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
                                    .child(div().min_w_0().child(huntaway_a11y::styled(text)))
                            })),
                    )
                })
                .child(stack_bar(s, parts, &app)),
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
    let tip = match i {
        Some(i) => format!(
            "Level {} of {} of the stack “{}”. Gather the stack into one card",
            i + 1,
            s.main.len(),
            stack_title(&s)
        ),
        None => format!(
            "Beside the stack “{}”: it lands on its own. Gather the stack into one card",
            stack_title(&s)
        ),
    };
    let key = s.key.clone();
    let this = this.clone();
    Some(
        div()
            .id(SharedString::from(format!("stack-tab-{task_id}")))
            .child(huntaway_a11y::open(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                    .name("Gather the stack")
                    .title(tip),
            ))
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
            .child(huntaway_a11y::open(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Switch)
                    .name("Stacks gathered")
                    .checked(gathered)
                    .title(if gathered {
                        "Stacks are gathered into one card each: spread them all into their levels' cards"
                    } else {
                        "Gather each stack into one card"
                    }),
            ))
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

// ---- what the board does with a stack (useBoardStacks.tsx) ----------------------------------------------------------

impl crate::board::TaskBoard {
    fn stack_of(&self, key: &str, cx: &App) -> Option<Stack> {
        let e = self.extras(cx)?;
        let e = e.read(cx);
        e.placement().stacks.into_iter().find(|s| s.key == key)
    }

    /// A gathered stack's menu (`menuItems`): Merge the stack, its thread, Spread its cards, its title.
    pub fn open_stack_menu(
        &mut self,
        key: &str,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        use huntaway_widgets::menu::MenuItem;
        let Some(s) = self.stack_of(key, cx) else {
            return;
        };
        let view = cx.entity();
        let mut items = Vec::new();
        if s.main.iter().any(|t| t.status != WireStatus::Done) {
            let (view, key) = (view.clone(), s.key.clone());
            items.push(
                MenuItem::new("Merge the stack")
                    .on_select(move |_, cx| view.update(cx, |b, cx| b.merge_stack(&key, cx))),
            );
        }
        {
            let (view, key) = (view.clone(), s.key.clone());
            let item = MenuItem::new("Open the stack's thread")
                .on_select(move |_, cx| view.update(cx, |b, cx| b.open_stack_thread(&key, cx)));
            items.push(if items.is_empty() {
                item
            } else {
                item.divider()
            });
        }
        if let Some(e) = self.extras(cx) {
            let key = s.key.clone();
            items.push(
                MenuItem::new("Spread its cards")
                    .on_select(move |_, cx| e.update(cx, |e, cx| e.set_gathered(&key, false, cx))),
            );
        }
        {
            let (view, key) = (view.clone(), s.key.clone());
            items.push(MenuItem::new("Edit its title and description…").on_select(
                move |window, cx| view.update(cx, |b, cx| b.edit_stack(&key, window, cx)),
            ));
        }
        self.show_menu(at, Some(stack_title(&s).into()), items, window, cx);
    }

    /// Moves every open level of the stack's main line to Ready for merge, to merge as one run (`mergeStack`,
    /// `tasks.mergeStack`); or says why not.
    pub fn merge_stack(&mut self, key: &str, cx: &mut gpui::Context<Self>) {
        let Some(s) = self.stack_of(key, cx) else {
            return;
        };
        let all: HashMap<String, &T> = self
            .app
            .read(cx)
            .board
            .tasks
            .iter()
            .map(|(k, v)| (k.clone(), v))
            .collect();
        let check = merge_check(&s, &all);
        if !check.ok {
            self.drop_err = Some(format!(
                "The stack can't merge yet. {}",
                check.reason.unwrap_or_default()
            ));
            cx.notify();
            return;
        }
        self.drop_err = None;
        cx.notify();
        let Some(client) = self.app.read(cx).client.clone() else {
            return;
        };
        let (host, id) = (s.bottom.host_id.to_string(), s.bottom.id.clone());
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(&host, "tasks.mergeStack", serde_json::json!({ "id": id }))
                .await;
            if let Err(e) = r {
                let _ = this.update(cx, |b, cx| {
                    b.drop_err = Some(format!(
                        "Couldn't merge the stack: {}",
                        crate::task::model::error_text(&e).unwrap_or_default()
                    ));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// A gathered stack dropped (on Ready for merge, the only place that takes one).
    pub fn drop_stack(&mut self, d: &DraggedStack, cx: &mut gpui::Context<Self>) {
        self.drop_target = None;
        self.merge_stack(&d.key, cx);
    }

    /// Opens the stack's own thread, made the first time (`tasks.stackThread`).
    pub fn open_stack_thread(&mut self, key: &str, cx: &mut gpui::Context<Self>) {
        let Some(s) = self.stack_of(key, cx) else {
            return;
        };
        let Some(client) = self.app.read(cx).client.clone() else {
            return;
        };
        self.drop_err = None;
        let (host, id) = (s.bottom.host_id.to_string(), s.bottom.id.clone());
        let app = self.app.clone();
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(&host, "tasks.stackThread", serde_json::json!({ "id": id }))
                .await;
            let _ = this.update(cx, |b, cx| match r {
                Ok(t) => {
                    if let Some(id) = t["id"].as_str() {
                        app.update(cx, |a, cx| a.open_task(id, cx));
                    }
                }
                Err(e) => {
                    b.drop_err = Some(format!(
                        "Couldn't open the stack's thread: {}",
                        crate::task::model::error_text(&e).unwrap_or_else(|| "it failed".into())
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The dialog of a stack's title and description.
    pub fn edit_stack(&mut self, key: &str, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let Some(s) = self.stack_of(key, cx) else {
            return;
        };
        let client = self.app.read(cx).client.clone();
        let view = cx.entity();
        let d = cx.new(|cx| {
            StackEditDialog::new(
                &s,
                client,
                move |_, cx| {
                    view.update(cx, |b, cx| {
                        b.dialog = None;
                        cx.notify();
                    })
                },
                window,
                cx,
            )
        });
        self.dialog = Some(d.into());
        cx.notify();
    }
}

/// Edits a stack's title and description by hand (which pins them), or has the model write them again
/// (`StackEditModal`, `tasks.updateStack`).
pub struct StackEditDialog {
    bottom: T,
    client: Option<huntaway_client::Client>,
    title: Entity<huntaway_editor::TextInput>,
    description: Entity<huntaway_editor::TextInput>,
    busy: bool,
    error: Option<String>,
    on_close: OnClose,
}

type OnClose = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

impl StackEditDialog {
    pub fn new(
        s: &Stack,
        client: Option<huntaway_client::Client>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let title_text = stack_title(s);
        let title = cx.new(|cx| {
            huntaway_editor::TextInput::new(window, cx)
                .with_text(&title_text)
                .with_label("Title")
        });
        let description = cx.new(|cx| {
            huntaway_editor::TextArea::new(window, cx)
                .with_text(s.bottom.stack_description.as_deref().unwrap_or(""))
                .with_placeholder("What the whole stack is for")
                .with_label("Description")
        });
        let len = title_text.len();
        title.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select(
                huntaway_editor::Selection {
                    anchor: 0,
                    head: len,
                },
                cx,
            );
        });
        cx.observe(&title, |_, _, cx| cx.notify()).detach();
        Self {
            bottom: s.bottom.clone(),
            client,
            title,
            description,
            busy: false,
            error: None,
            on_close: std::rc::Rc::new(on_close),
        }
    }

    fn send(&mut self, body: serde_json::Value, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if self.busy {
            return;
        }
        let Some(client) = self.client.clone() else {
            (self.on_close)(window, cx);
            return;
        };
        let mut payload = serde_json::json!({ "id": self.bottom.id });
        if let (Some(p), Some(b)) = (payload.as_object_mut(), body.as_object()) {
            p.extend(b.clone());
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let host = self.bottom.host_id.to_string();
        let close = self.on_close.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = client.mutate(&host, "tasks.updateStack", payload).await;
            let _ = this.update_in(cx, |d, window, cx| match r {
                Ok(_) => close(window, cx),
                Err(e) => {
                    d.busy = false;
                    d.error = Some(format!(
                        "Couldn't change the stack: {}",
                        crate::task::model::error_text(&e).unwrap_or_default()
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let title = self.title.read(cx).text().trim().to_string();
        if title.is_empty() {
            return;
        }
        let description = self.description.read(cx).text().trim().to_string();
        self.send(
            serde_json::json!({ "title": title, "description": description }),
            window,
            cx,
        );
    }
}

impl gpui::Render for StackEditDialog {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        use huntaway_widgets::controls::Button;
        use huntaway_widgets::modal::{Modal, modal_footer};
        let this = cx.entity();
        let close = self.on_close.clone();
        let disabled = self.busy || self.title.read(cx).text().trim().is_empty();
        let hint = if self.bottom.stack_pinned {
            "Set by hand: they stay as they are as levels come and go, until a model writes them again."
        } else {
            "A model writes them from the levels' titles and descriptions as the stack changes. Set by hand, they stay as they are."
        };
        let (save, save_click, again) = (this.clone(), this.clone(), this.clone());
        let (cancel, x) = (close.clone(), close.clone());
        Modal::new(
            "stack-edit",
            "The stack's title and description",
            move |w, cx| x(w, cx),
        )
        .max_width(512.)
        .on_submit(move |w, cx| save.update(cx, |d, cx| d.save(w, cx)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(self.title.clone())
                .child(self.description.clone())
                .child(
                    div()
                        .text_px(12.)
                        .line_height(px(18.))
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(hint)),
                )
                .child(
                    modal_footer()
                        .children(self.error.clone().map(|e| {
                            div()
                                .text_tw_xs()
                                .text_color(theme::tw::red_400())
                                .child(huntaway_a11y::text(e))
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    div().mr_auto().child(
                                        Button::new("stack-again")
                                            .ghost()
                                            .label("Write them again")
                                            .disabled(self.busy)
                                            .on_click(move |_, w, cx| {
                                                again.update(cx, |d, cx| {
                                                    d.send(
                                                        serde_json::json!({ "regenerate": true }),
                                                        w,
                                                        cx,
                                                    )
                                                })
                                            }),
                                    ),
                                )
                                .child(
                                    Button::new("stack-cancel")
                                        .ghost()
                                        .label("Cancel")
                                        .on_click(move |_, w, cx| cancel(w, cx)),
                                )
                                .child(
                                    Button::new("stack-save")
                                        .primary()
                                        .label("Save")
                                        .disabled(disabled)
                                        .on_click(move |_, w, cx| {
                                            save_click.update(cx, |d, cx| d.save(w, cx))
                                        }),
                                ),
                        ),
                ),
        )
    }
}

// ---- the task view's parts on a stack level (StackedOn.tsx, stackSections.tsx, MergesInto.tsx's HeldChoice) ---------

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
fn open_levels<'a>(board: &'a huntaway_client::board::Board, host: &str, id: &str) -> Vec<&'a T> {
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

/// The title of the task view's section on the task stack level `task` lands after (`stackedOnTitle`).
pub fn stacked_on_title(task: &T) -> &'static str {
    if task.github_stack.is_some() {
        "Stacked on"
    } else {
        "Lands after"
    }
}

/// The task view's "Stacked on" or "Lands after" (`StackedOnSection`): the task below, how landing after it stands,
/// and the choice its merge waits on once that's closed or deleted (`HeldChoice`).
pub fn stacked_on_section(
    task: &T,
    board: &huntaway_client::board::Board,
    client: &huntaway_client::Client,
    open_task: impl Fn(&str, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let below_id = stacked_below_id(task).map(str::to_string);
    let below = below_id.as_deref().and_then(|id| board.tasks.get(id));
    let project = task.project_id.as_deref().and_then(|id| {
        board
            .projects
            .iter()
            .find(|p| p.host_id == task.host_id && p.id == id)
    });
    let base = project
        .and_then(|p| p.base_branch.clone())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| "the base branch".into());
    let github = task.github_stack.is_some();
    let by = if github { "GitHub" } else { "the board" };
    let open = task.status != WireStatus::Done;
    let gone = below.is_none_or(|b| b.status == WireStatus::Done && !is_merged(b));
    let text: Option<String> = if open && task.restack == Some(TaskRestack::Due) {
        Some(format!(
            "That one is merged: {by} is restacking this onto where it went."
        ))
    } else if open && task.restack == Some(TaskRestack::Conflict) {
        Some("That one is merged, but the board couldn't restack this onto where it went: its agent is asked to. Its merge waits until then.".into())
    } else if let Some(b) = below {
        if is_merged(b) {
            open.then(|| {
                format!(
                    "That one is merged, so this goes where it went ({}).",
                    task.base_branch
                        .clone()
                        .filter(|x| !x.is_empty())
                        .unwrap_or_else(|| base.clone())
                )
            })
        } else if b.status == WireStatus::Done {
            None
        } else if task.status == WireStatus::ReadyForMerge {
            Some(format!(
                "Its merge waits for that one to be merged. Then {by} restacks it onto where that went, and it merges there."
            ))
        } else if github {
            Some("Its pull request is in a stack on GitHub with that task's. It merges after that one: GitHub then restacks it onto where that went.".into())
        } else {
            Some("Its pull request targets that task's branch, as an ordinary pull request (GitHub doesn't know they're related). It merges after that one: the board then restacks it onto where that went.".into())
        }
    } else {
        None
    };
    let below_row = match below {
        Some(b) => {
            let label = if is_merged(b) {
                "merged".to_string()
            } else if b.status == WireStatus::Done {
                "closed".to_string()
            } else {
                crate::model::status_label(b.status).to_string()
            };
            let (id, open_task) = (b.id.clone(), open_task.clone());
            div()
                .id("stacked-on-below")
                .child(huntaway_a11y::open(huntaway_a11y::Node::new(
                    huntaway_a11y::Role::Button,
                )))
                .cursor_pointer()
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .on_click(move |_, w, cx| open_task(&id, w, cx))
                .child(
                    div()
                        .font_family(theme::MONO)
                        .text_px(11.5)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(key_in(board, b))),
                )
                .child(
                    div()
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text(b.title.clone())),
                )
                .child(
                    div()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(format!("({label})"))),
                )
                .into_any_element()
        }
        None => div()
            .child(huntaway_a11y::text("A task that's since been deleted."))
            .into_any_element(),
    };
    let held = (open && gone)
        .then(|| below_id.clone())
        .flatten()
        .and_then(|id| held_choice(task, &id, below, board, client, &base));
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .text_px(12.5)
                .text_color(theme::muted())
                .child(below_row),
        )
        .children(text.map(|t| {
            div()
                .text_px(12.)
                .line_height(px(18.))
                .text_color(theme::faint())
                .child(huntaway_a11y::text(t))
        }))
        .children(held)
        .into_any_element()
}

/// Where the open stack levels on `gone` (closed without being merged, or deleted) go now, all at once: where it was
/// going, or closed too (`HeldChoice` with `stacked`; `tasks.mergeTarget`).
fn held_choice(
    task: &T,
    gone_id: &str,
    gone: Option<&T>,
    board: &huntaway_client::board::Board,
    client: &huntaway_client::Client,
    base: &str,
) -> Option<AnyElement> {
    let levels = open_levels(board, &task.host_id, gone_id);
    let first = levels.first()?.id.clone();
    let gone_key = gone.map(|g| key_in(board, g));
    let under = gone
        .and_then(|g| stacked_below_id(g))
        .and_then(|id| board.tasks.get(id));
    let into = gone
        .and_then(|g| g.merges_into.as_deref())
        .and_then(|id| board.tasks.get(id));
    let onward = under.filter(|u| u.status != WireStatus::Done).or(into);
    let onward_to = onward
        .filter(|o| o.status != WireStatus::Done)
        .map_or_else(|| base.to_string(), |o| key_in(board, o));
    let one = levels.len() == 1;
    let keys = levels
        .iter()
        .map(|t| key_in(board, t))
        .collect::<Vec<_>>()
        .join(", ");
    let text = format!(
        "{}, so {}. Choose where {} now.",
        match &gone_key {
            Some(k) => format!("{k} was closed without being merged"),
            None => "The task they land after was deleted".into(),
        },
        if one {
            format!("{}'s merge waits", key_in(board, levels[0]))
        } else {
            format!("the merges of {keys} wait")
        },
        if one { "it goes" } else { "they all go" }
    );
    let after = format!(
        " The board restacks {} there, without its commits.",
        if one { "its branch" } else { "their branches" }
    );
    let choose = |to: &'static str| {
        let (client, host, id) = (client.clone(), task.host_id.to_string(), first.clone());
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            let (client, host, id) = (client.clone(), host.clone(), id.clone());
            cx.spawn(async move |_| {
                let _ = client
                    .mutate(
                        &host,
                        "tasks.mergeTarget",
                        serde_json::json!({ "id": id, "to": to }),
                    )
                    .await;
            })
            .detach();
        }
    };
    let them = if one {
        "it".to_string()
    } else {
        format!("them ({keys})")
    };
    use huntaway_widgets::controls::Button;
    Some(
        div()
            .child(huntaway_a11y::open(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Group).name("Where they merge now"),
            ))
            .flex()
            .flex_col()
            .gap(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(alpha(theme::status(Status::NeedsAttention), 0.3))
            .bg(alpha(theme::status(Status::NeedsAttention), 0.08))
            .px(px(10.))
            .py(px(8.))
            .text_px(12.)
            .line_height(px(18.))
            .text_color(alpha(theme::tw::amber_200(), 0.9))
            .child(
                div().child(huntaway_a11y::text(text)).child(
                    div()
                        .text_color(alpha(theme::tw::amber_200(), 0.7))
                        .child(huntaway_a11y::text(after)),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(6.))
                    .child(
                        Button::new("held-onward")
                            .small()
                            .label(match &gone_key {
                                Some(k) => format!("Go where {k} was going ({onward_to})"),
                                None => format!("Merge into {base} instead"),
                            })
                            .on_click(choose("onward")),
                    )
                    .child(
                        Button::new("held-close")
                            .small()
                            .danger()
                            .label(format!("Close {them} too"))
                            .on_click(choose("close")),
                    ),
            )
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

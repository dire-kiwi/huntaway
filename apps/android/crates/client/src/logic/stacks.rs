//! A stack as one card: what it says of its levels, whether it can merge as a whole, and which column it stands in
//! (apps/web/src/components/board/stacks.ts and StackCard.tsx).

use std::sync::Arc;

use super::badges::plural;
use super::board::{agent_waiting, background_idle, status_label};
use super::kanban::{Columns, is_archived};
use super::query::{Query, Sort, failed_checks, is_merged, merge_awaits_approval, merge_queued};
use super::relations::{Fate, Level, Stack, find, level};
use crate::Board;
use crate::model::{Status, Task};

/// More problems than this are counted.
const PROBLEMS: usize = 3;

impl Stack {
    pub fn title(&self) -> &str {
        let bottom = self.bottom();
        bottom.stack_title.as_deref().map(str::trim).filter(|t| !t.is_empty()).unwrap_or(&bottom.title)
    }

    /// `Stack #12` once GitHub has it.
    pub fn name(&self) -> String {
        self.main.iter().find_map(|t| t.github_stack).map_or_else(|| "Stack".to_owned(), |n| format!("Stack #{n}"))
    }

    pub fn lands_next(&self) -> Option<&Arc<Task>> {
        self.open().next()
    }

    /// Its levels are merging as one.
    pub fn is_merging(&self) -> bool {
        self.open().any(|t| t.stack_run.is_some())
    }

    pub fn has(&self, t: &Task) -> bool {
        self.tasks().any(|l| l.id == t.id && l.host_id == t.host_id)
    }
}

pub fn named(t: &Task) -> String {
    format!("“{}”", t.title)
}

fn names(tasks: &[&Arc<Task>]) -> String {
    let all: Vec<_> = tasks.iter().map(|t| named(t)).collect();
    match all.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [first, second] => format!("{first} and {second}"),
        [first, second, third] => format!("{first}, {second} and {third}"),
        [first, second, rest @ ..] => format!("{first}, {second} and {} more", rest.len()),
    }
}

/// It is through review as far as the merge queue goes.
pub fn is_ready_to_check(t: &Task) -> bool {
    t.status == Status::InReview && !t.running && t.review.as_ref().is_none_or(|r| r.state == "passed")
}

fn not_through(t: &Task) -> String {
    match t.review.as_ref().map(|r| r.state.as_str()) {
        _ if t.status != Status::InReview => status_label(t.status).to_lowercase(),
        _ if t.running => "its agent is working".into(),
        Some("running") => "being reviewed".into(),
        Some("issues") => "its review found issues".into(),
        _ => "its review didn't finish".into(),
    }
}

/// Whether a stack can merge as a whole.
#[derive(Clone, Debug, PartialEq)]
pub enum Merge {
    Ready,
    No {
        why: String,
        /// The levels that aren't through review.
        waiting: Vec<Arc<Task>>,
    },
}

pub fn merge_check(board: &Board, s: &Stack) -> Merge {
    let no = |why: String| Merge::No { why, waiting: Vec::new() };
    let open: Vec<_> = s.open().collect();
    let Some(low) = open.first() else { return no("Every level of the stack has landed.".into()) };
    if s.is_merging() {
        return no("The stack is merging.".into());
    }
    let waiting: Vec<_> = open.iter().filter(|t| !is_ready_to_check(t) && t.status != Status::ReadyForMerge).map(|t| Arc::clone(t)).collect();
    if !waiting.is_empty() {
        let said: Vec<_> = waiting.iter().map(|t| format!("{} ({})", named(t), not_through(t))).collect();
        return Merge::No { why: format!("Not through review yet: {}.", said.join(", ")), waiting };
    }
    if !open.iter().any(|t| t.status == Status::InReview) {
        return no("Every open level is in Ready for merge already.".into());
    }
    let into = |t: &Task| open.iter().find(|l| t.merges_into.as_ref() == Some(&l.id) && t.host_id == l.host_id).copied();
    let mut incoming: Vec<_> = board.tasks.values().filter(|t| t.status != Status::Done).filter_map(|t| into(t).map(|l| (t, l))).collect();
    if !incoming.is_empty() {
        incoming.sort_by_key(|(t, _)| t.number);
        let said: Vec<_> = incoming.iter().map(|(t, l)| format!("{} into {}", named(t), named(l))).collect();
        return no(format!("Tasks merge into a level first: {}.", said.join(", ")));
    }
    match level(board, low) {
        Some((Level::On(fate), _)) if fate.holds() => {
            let was = if fate == Fate::Deleted { "deleted" } else { "closed without being merged" };
            no(format!("{} waits for you to choose where it goes, as the level below it was {was}.", named(low)))
        }
        _ => Merge::Ready,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Say {
    Merging,
    Approve,
    Attention,
    Failed,
    More,
    Landed,
    /// The level that lands next, whose name comes first.
    Next(Status),
    Beside,
    Ready,
    Waits,
    Hidden,
}

/// A line of what a stack's card says.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub say: Say,
    pub text: String,
    pub title: Option<String>,
    /// The level it opens.
    pub opens: Option<Arc<Task>>,
}

fn next_why(t: &Task) -> &'static str {
    let review = t.review.as_ref().map(|r| r.state.as_str());
    match t.status {
        Status::ReadyForMerge if t.running => "it's merging",
        Status::ReadyForMerge if t.restack.as_deref() == Some("due") => "it's being restacked",
        Status::ReadyForMerge if merge_queued(t) => "queued to merge",
        Status::ReadyForMerge => "it waits to merge",
        Status::InReview if t.running => "its agent is working",
        Status::InReview => match review {
            Some("running") => "it's being reviewed",
            Some("passed") => "it passed review",
            Some("issues") => "its review found issues",
            _ => "it's in review",
        },
        Status::InProgress if agent_waiting(t).is_some() => "its agent is waiting",
        Status::InProgress if background_idle(t) => "its agent is idle",
        Status::InProgress if t.running => "its agent is working on it",
        Status::InProgress => "it's in progress",
        _ => "it isn't started yet",
    }
}

fn problems(board: &Board, t: &Arc<Task>) -> Vec<Note> {
    let note = |say, text: String, title: Option<String>| Note { say, text, title, opens: Some(t.clone()) };
    let mut all = Vec::new();
    if t.status == Status::NeedsAttention {
        all.push(note(Say::Attention, format!("{} needs your attention", named(t)), t.attention_reason.clone()));
    }
    match level(board, t).map(|(level, _)| level) {
        Some(Level::Conflict) => {
            let title = "The level below is merged, but the board couldn't restack this onto where it went: its agent is asked to";
            all.push(note(Say::Attention, format!("{}: restack conflict", named(t)), Some(title.into())));
        }
        Some(Level::On(fate)) if fate.holds() => {
            let was = if fate == Fate::Deleted { "deleted" } else { "closed without being merged" };
            let title = format!("The level below it was {was}: choose where it goes now in its sidebar");
            all.push(note(Say::Attention, format!("{} waits for you to choose where it goes", named(t)), Some(title)));
        }
        _ => {}
    }
    if let Some(checks) = failed_checks(t) {
        let names: Vec<_> = checks.failed.iter().map(|f| f.name.clone()).collect();
        let failed = names.len() + checks.more_failed as usize;
        all.push(note(Say::Failed, format!("{}: {} failed", named(t), plural(failed, "check")), Some(names.join(", "))));
    }
    all
}

/// What a stack's card says, `hidden` being how many of its levels the filters leave out.
pub fn notes(board: &Board, s: &Stack, hidden: usize) -> Vec<Note> {
    let note = |say, text: String, title: Option<&str>| Note { say, text, title: title.map(str::to_owned), opens: None };
    let mut all = Vec::new();
    let open: Vec<_> = s.tasks().filter(|t| t.status != Status::Done).collect();
    let merging = s.is_merging();
    if merging {
        let landed = s.main.iter().filter(|t| is_merged(t)).count();
        let title = "Its levels merge bottom first, as one run of the merge queue: nothing else merges between them";
        all.push(note(Say::Merging, format!("Merging the stack: {landed} of {} landed", s.main.len()), Some(title)));
    }
    let asks: Vec<_> = open.iter().filter(|t| merge_awaits_approval(t)).collect();
    if let Some(first) = asks.first() {
        let said =
            if asks.len() == 1 { format!("{}: its merge needs your approval", named(first)) } else { format!("{} merges need your approval", asks.len()) };
        all.push(Note { opens: Some(Arc::clone(first)), ..note(Say::Approve, said, Some("Each level's merge is approved on its own, in its thread")) });
    }
    let mut wrong: Vec<_> = open.iter().flat_map(|t| problems(board, t)).collect();
    if wrong.len() > PROBLEMS {
        let more = wrong.len() - PROBLEMS + 1;
        wrong.truncate(PROBLEMS - 1);
        wrong.push(note(Say::More, format!("and {more} more things to see to"), None));
    }
    all.extend(wrong);
    match s.lands_next() {
        _ if open.is_empty() => {
            let said = if s.tasks().all(|t| is_merged(t)) { "Every level has landed" } else { "Every level is done" };
            all.push(note(Say::Landed, said.into(), None));
        }
        Some(next) if !merging && next.status != Status::NeedsAttention && !merge_awaits_approval(next) => {
            let said = format!("{} lands next: {}", named(next), next_why(next));
            all.push(Note { opens: Some(next.clone()), ..note(Say::Next(next.status), said, None) });
        }
        None => all.push(note(Say::Beside, "Its main line has landed: the tasks beside it land on their own".into(), None)),
        Some(_) => {}
    }
    if !merging && s.lands_next().is_some() {
        match merge_check(board, s) {
            Merge::Ready => {
                let title = "Its levels then merge bottom first, as one run of the merge queue";
                all.push(note(Say::Ready, "Ready to merge the whole stack: drag it to Ready for merge".into(), Some(title)));
            }
            Merge::No { why, waiting } if !waiting.is_empty() && matches!(s.column(), Status::InReview | Status::ReadyForMerge) => {
                let isnt = if waiting.len() == 1 { "isn't" } else { "aren't" };
                let who = names(&waiting.iter().collect::<Vec<_>>());
                all.push(note(Say::Waits, format!("To merge the stack: {who} {isnt} through review yet"), Some(&why)));
            }
            Merge::No { .. } => {}
        }
    }
    if hidden > 0 {
        all.push(note(Say::Hidden, format!("{hidden} of its levels {} match the filters", if hidden == 1 { "doesn't" } else { "don't" }), None));
    }
    all
}

/// The thread for the stack as a whole, once somebody opened it.
pub fn thread<'a>(board: &'a Board, s: &Stack) -> Option<&'a Arc<Task>> {
    let of = |t: &Task| t.kind == "task" && t.task_type.as_deref() == Some("stack") && t.host_id == s.bottom().host_id;
    board.tasks.values().find(|t| of(t) && t.parent_id.as_deref().is_some_and(|id| find(board, t, id).is_some_and(|l| s.has(l))))
}

/// A place in a column: a task, or a whole stack where one of its levels stands.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub task: Arc<Task>,
    pub stack: Option<Arc<Stack>>,
    /// The stack's levels that the filters leave out.
    pub hidden: usize,
}

/// The columns of `shown` with the levels of each of `gathered` as one card.
pub fn entries(shown: &Columns, gathered: &[Arc<Stack>], query: &Query, sort: Sort, now: i64) -> Vec<(Status, Vec<Entry>)> {
    let of = |status: Status| -> Vec<Entry> {
        let alone = shown.of(status).iter().filter(|t| !gathered.iter().any(|s| s.has(t)));
        let mut all: Vec<(Arc<Task>, Entry)> = alone.map(|t| (t.clone(), Entry { task: t.clone(), stack: None, hidden: 0 })).collect();
        for s in gathered {
            let live: Vec<_> = s.tasks().filter(|t| !is_archived(t, now)).collect();
            let kept: Vec<_> = live.iter().filter(|t| query.keeps(t) && query.shows_status(t.status)).collect();
            if kept.is_empty() || stands_in(s, &kept, query) != status {
                continue;
            }
            let first = |a: &&&Arc<Task>, b: &&&Arc<Task>| a.position.total_cmp(&b.position).then_with(|| a.created_at.cmp(&b.created_at));
            let task = live.iter().filter(|t| t.status == status).min_by(first).map_or(s.bottom(), |t| t);
            // What the card is sorted by is the whole stack's.
            let as_one = Task {
                title: s.title().to_owned(),
                last_activity_at: s.tasks().map(|t| t.last_activity_at.clone()).max().unwrap_or_default(),
                created_at: s.bottom().created_at.clone(),
                cost_usd: s.tasks().map(|t| t.cost_usd).sum(),
                ..Task::clone(task)
            };
            all.push((Arc::new(as_one), Entry { task: task.clone(), stack: Some(s.clone()), hidden: live.len() - kept.len() }));
        }
        let mut order: Vec<_> = all.iter().map(|(t, _)| t.clone()).collect();
        if sort == Sort::Manual {
            order.sort_by(|a, b| a.position.total_cmp(&b.position).then_with(|| a.created_at.cmp(&b.created_at)));
        }
        sort.apply(&mut order);
        order.iter().filter_map(|t| all.iter().find(|(as_one, _)| Arc::ptr_eq(as_one, t)).map(|(_, entry)| entry.clone())).collect()
    };
    super::kanban::COLUMNS.into_iter().chain([super::kanban::QUEUE]).map(|status| (status, of(status))).collect()
}

/// The stack's own column, or where one of its levels that is shown stands when that column isn't.
fn stands_in(s: &Stack, kept: &[&&Arc<Task>], query: &Query) -> Status {
    const ORDER: [Status; 7] =
        [Status::NeedsAttention, Status::InProgress, Status::InReview, Status::ReadyForMerge, Status::Todo, Status::Backlog, Status::Done];
    let own = s.column();
    if query.shows_status(own) {
        return own;
    }
    ORDER.into_iter().find(|status| kept.iter().any(|t| t.status == *status)).unwrap_or(own)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::logic::relations::stacks;

    fn task(id: &str, more: Value) -> Arc<Task> {
        let number = u64::from(id.as_bytes()[0]);
        let mut v = json!({ "id": id, "host_id": "h", "project_id": "x", "kind": "task", "status": "todo", "number": number, "title": id, "position": number });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        Arc::new(serde_json::from_value(v).unwrap())
    }

    /// Three levels, each with what `more` says of it.
    fn stack(more: [Value; 3]) -> (Board, Stack, Vec<Arc<Task>>) {
        let below = [None, Some("a"), Some("b")];
        let tasks: Vec<_> = ["a", "b", "c"]
            .into_iter()
            .zip(below)
            .zip(more)
            .map(|((id, below), mut more)| {
                if let Some(below) = below {
                    more["start_from"] = json!({ "type": "task", "task_id": below });
                }
                task(id, more)
            })
            .collect();
        let board = Board { tasks: tasks.iter().map(|t| ((t.host_id.clone(), t.id.clone()), t.clone())).collect(), ..Board::default() };
        let stack = stacks(&tasks).remove(0);
        (board, stack, tasks)
    }

    fn said(board: &Board, s: &Stack) -> Vec<String> {
        notes(board, s, 0).into_iter().map(|n| n.text).collect()
    }

    #[test]
    fn a_stack_says_what_lands_next_and_what_stands_in_the_way_of_merging() {
        let passed = || json!({ "status": "in_review", "review": { "state": "passed" } });
        let (b, s, _) = stack([json!({ "status": "done" }), passed(), json!({ "status": "in_review", "running": true })]);
        assert_eq!(said(&b, &s), ["“b” lands next: it passed review", "To merge the stack: “c” isn't through review yet"]);
        assert!(matches!(merge_check(&b, &s), Merge::No { why, .. } if why == "Not through review yet: “c” (its agent is working)."));

        let (b, s, _) = stack([passed(), passed(), passed()]);
        assert_eq!(merge_check(&b, &s), Merge::Ready);
        assert_eq!(said(&b, &s).last().map(String::as_str), Some("Ready to merge the whole stack: drag it to Ready for merge"));

        let (mut b, s, _) = stack([passed(), passed(), passed()]);
        let into = task("z", json!({ "merges_into": "b" }));
        b.tasks.insert(("h".into(), "z".into()), into);
        assert!(matches!(merge_check(&b, &s), Merge::No { why, .. } if why == "Tasks merge into a level first: “z” into “b”."));

        let (b, s, _) = stack([json!({ "status": "done", "resolution": "wont_fix" }), passed(), passed()]);
        assert!(matches!(merge_check(&b, &s), Merge::No { why, .. } if why.starts_with("“b” waits for you")));
        assert_eq!(said(&b, &s)[0], "“b” waits for you to choose where it goes");
    }

    #[test]
    fn a_stack_says_what_needs_a_person_and_counts_the_rest() {
        let asks = || json!({ "status": "needs_attention", "restack": "conflict" });
        let (b, s, _) = stack([asks(), asks(), json!({})]);
        assert_eq!(said(&b, &s), ["“a” needs your attention", "“a”: restack conflict", "and 2 more things to see to"]);
        let run = || json!({ "status": "ready_for_merge", "merging": true, "stack_run": "r" });
        let (b, s, _) = stack([json!({ "status": "done" }), run(), run()]);
        assert_eq!(said(&b, &s), ["Merging the stack: 1 of 3 landed"]);
        let (b, s, _) = stack([json!({ "status": "done" }), json!({ "status": "done" }), json!({ "status": "done" })]);
        assert_eq!(said(&b, &s), ["Every level has landed"]);
    }

    #[test]
    fn a_gathered_stack_stands_once_where_its_neediest_level_is() {
        let (_, s, mut tasks) = stack([json!({ "status": "in_review", "cost_usd": 1 }), json!({ "status": "in_progress", "cost_usd": 5 }), json!({})]);
        tasks.push(task("e", json!({ "status": "in_progress", "cost_usd": 2 })));
        let columns = Columns::new(tasks, 0);
        let s = Arc::new(s);
        let of = |query: &Query, sort: Sort, status: Status| -> String {
            let all = entries(&columns.shown(query, sort, None), std::slice::from_ref(&s), query, sort, 0);
            let (_, column) = all.into_iter().find(|(at, _)| *at == status).unwrap();
            column.iter().map(|e| if e.stack.is_some() { format!("[{}-{}]", e.task.id, e.hidden) } else { e.task.id.clone() }).collect()
        };
        let all = Query::default();
        assert_eq!(of(&all, Sort::Manual, Status::InProgress), "[b-0]e");
        assert_eq!(of(&all, Sort::Title, Status::InProgress), "[b-0]e");
        assert_eq!((of(&all, Sort::Manual, Status::InReview), of(&all, Sort::Manual, Status::Todo)), (String::new(), String::new()));
        let only = Query { statuses: vec![Status::Todo], ..Query::default() };
        assert_eq!(of(&only, Sort::Manual, Status::Todo), "[c-2]");
    }
}

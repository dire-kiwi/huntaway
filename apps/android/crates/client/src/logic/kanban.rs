//! The board of columns: what is in each, and where a card goes when it is dropped. Ported from
//! apps/web/src/components/board (taskBoard/state.ts, taskBoard/interactions.tsx, boardQuery.ts and Board.tsx).

use std::cmp::Reverse;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::board::epoch_ms;
use super::query::{Query, Sort};
use super::sidebar::{group_of, group_projects};
use super::time::is_due;
use crate::Board;
use crate::model::{Host, Status, Task};

/// The columns, left to right. What is ready for merge waits in a queue of its own above them.
pub const COLUMNS: [Status; 6] = [Status::Backlog, Status::Todo, Status::InProgress, Status::NeedsAttention, Status::InReview, Status::Done];
pub const QUEUE: Status = Status::ReadyForMerge;
/// How long a done task stays on the board.
const ARCHIVE_AFTER: i64 = 2 * 24 * 60 * 60 * 1000;

/// A task with a card, and not an assistant's, a routine's or another special thread.
pub fn on_board(t: &Task) -> bool {
    let special = matches!(t.task_type.as_deref(), Some("assistant" | "routine" | "learning" | "pens" | "pen"));
    t.kind == "task" && t.parent_id.is_none() && !special
}

pub fn is_archived(t: &Task, now: i64) -> bool {
    t.status == Status::Done && t.done_at.as_deref().and_then(epoch_ms).is_some_and(|at| at <= now - ARCHIVE_AFTER)
}

/// Which tasks a board shows: one project's, or all of a profile's.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Project {
        host: String,
        id: String,
    },
    /// The projects of a group on a host, and the tasks that plan for them.
    Group {
        host: String,
        name: String,
    },
    /// By name: a profile is on several hosts.
    Profile(String),
}

impl Scope {
    pub fn tasks(&self, board: &Board) -> Vec<Arc<Task>> {
        let profiles: Vec<(&str, &str)> = match self {
            Self::Profile(name) => board.profiles.iter().filter(|p| p.name == *name).map(|p| (p.host_id.as_str(), p.id.as_str())).collect(),
            Self::Project { .. } | Self::Group { .. } => Vec::new(),
        };
        let projects: Vec<&str> = match self {
            Self::Group { host, name } => group_projects(board, host, name).iter().map(|p| p.id.as_str()).collect(),
            _ => Vec::new(),
        };
        let here = |t: &Task| match self {
            Self::Project { host, id } => t.host_id == *host && t.project_id.as_ref() == Some(id),
            Self::Group { host, name } => t.host_id == *host && (group_of(t) == Some(name) || t.project_id.as_deref().is_some_and(|id| projects.contains(&id))),
            Self::Profile(_) => profiles.contains(&(t.host_id.as_str(), t.profile_id.as_str())),
        };
        board.tasks.values().filter(|t| on_board(t) && here(t)).cloned().collect()
    }
}

/// The cards of each status in their order, and the archived ones, the last done first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Columns {
    cards: Vec<(Status, Vec<Arc<Task>>)>,
    pub archived: Vec<Arc<Task>>,
}

impl Columns {
    pub fn new(tasks: Vec<Arc<Task>>, now: i64) -> Self {
        let mut cards: Vec<(Status, Vec<Arc<Task>>)> = COLUMNS.into_iter().chain([QUEUE]).map(|s| (s, Vec::new())).collect();
        let mut archived = Vec::new();
        for t in tasks {
            if is_archived(&t, now) {
                archived.push(t);
            } else if let Some((_, column)) = cards.iter_mut().find(|(s, _)| *s == t.status) {
                column.push(t);
            }
        }
        for (_, column) in &mut cards {
            column.sort_by(|a, b| a.position.total_cmp(&b.position).then_with(|| a.created_at.cmp(&b.created_at)).then_with(|| a.id.cmp(&b.id)));
        }
        let done = |t: &Task| t.done_at.clone().unwrap_or_else(|| t.updated_at.clone());
        archived.sort_by_cached_key(|t| (Reverse(done(t)), t.id.clone()));
        Self { cards, archived }
    }

    /// What of them a board narrowed to `query` shows, sorted. While `snoozing` a task with a reminder is away until then.
    pub fn shown(&self, query: &Query, sort: Sort, snoozing: Option<i64>) -> Self {
        let away = |t: &Task| snoozing.is_some_and(|now| t.remind_at.is_some() && !is_due(t.remind_at.as_deref(), now));
        let of = |status: Status, cards: &[Arc<Task>]| -> Vec<_> {
            cards.iter().filter(|t| query.shows_status(status) && query.keeps(t) && !away(t)).cloned().collect()
        };
        let sorted = |mut shown: Vec<Arc<Task>>| {
            sort.apply(&mut shown);
            shown
        };
        Self { cards: self.cards.iter().map(|(status, cards)| (*status, sorted(of(*status, cards)))).collect(), archived: of(Status::Done, &self.archived) }
    }

    /// Every task, the archived too.
    pub fn all(&self) -> impl Iterator<Item = &Arc<Task>> {
        self.cards.iter().flat_map(|(_, cards)| cards).chain(&self.archived)
    }

    /// Those with a reminder, the soonest first.
    pub fn reminders(&self, query: &Query) -> Vec<Arc<Task>> {
        let mut all: Vec<_> = self.all().filter(|t| t.remind_at.is_some() && query.keeps(t)).cloned().collect();
        all.sort_by_cached_key(|t| (t.remind_at.as_deref().and_then(epoch_ms), t.id.clone()));
        all
    }

    pub fn of(&self, status: Status) -> &[Arc<Task>] {
        self.cards.iter().find(|(s, _)| *s == status).map_or(&[], |(_, cards)| cards)
    }
}

/// Where a card dropped before the `at`th of `column` goes: its position, and those of the cards that have to make room.
pub fn drop_position(column: &[Arc<Task>], at: usize) -> (f64, Vec<(Arc<Task>, f64)>) {
    let prev = at.checked_sub(1).and_then(|i| column.get(i)).map(|t| t.position);
    let next = column.get(at).map(|t| t.position);
    let position = match (prev, next) {
        (None, None) => 1.0,
        (Some(prev), None) => prev + 1.0,
        (None, Some(next)) => next - 1.0,
        (Some(prev), Some(next)) => f64::midpoint(prev, next),
    };
    if prev.is_none_or(|p| p < position) && next.is_none_or(|n| position < n) {
        return (position, Vec::new());
    }
    let places = column.iter().zip(1_u32..).map(|(t, nth)| (t, f64::from(if nth as usize <= at { nth } else { nth + 1 })));
    let moves = places.filter(|(t, place)| (t.position - place).abs() > f64::EPSILON).map(|(t, place)| (t.clone(), place)).collect();
    (u32::try_from(at).map_or(1.0, f64::from) + 1.0, moves)
}

/// Whether moving `t` to `to` also starts its agent: it goes in progress, has never run, and its host can run it.
pub fn starts_agent(t: &Task, to: Status, host: Option<&Host>) -> bool {
    to == Status::InProgress && t.status != Status::InProgress && t.session_id.is_none() && !t.running && host.is_some_and(can_run_agents)
}

pub fn can_run_agents(h: &Host) -> bool {
    h.connected && h.agents != Some(false)
}

/// The tasks with every word of `text` in their key, title, description, branch or project, best first: the one whose
/// key it is, then those not done, then those that say it in their title, then the most recent.
pub fn search(board: &Board, scope: &Scope, text: &str, now: i64) -> Vec<Arc<Task>> {
    let whole = text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    if whole.is_empty() {
        return Vec::new();
    }
    let has = |said: &str| whole.split(' ').all(|w| said.contains(w));
    let mut hits: Vec<_> = scope
        .tasks(board)
        .into_iter()
        .filter_map(|t| {
            let project = board.projects.iter().find(|p| p.host_id == t.host_id && Some(&p.id) == t.project_id.as_ref()).map_or("", |p| &p.name);
            let named = format!("{}\n{}", t.key, t.title).to_lowercase();
            let all = format!("{named}\n{}\n{}\n{project}", t.description, t.branch.as_deref().unwrap_or("")).to_lowercase();
            let age = if is_archived(&t, now) { 2 } else { u8::from(t.status == Status::Done) };
            has(&all).then(|| ((t.key.to_lowercase() != whole, age, !has(&named)), Reverse(t.last_activity_at.clone()), t))
        })
        .collect();
    hits.sort_by(|a, b| (&a.0, &a.1, &a.2.id).cmp(&(&b.0, &b.1, &b.2.id)));
    hits.into_iter().map(|(_, _, t)| t).collect()
}

/// How long ago `iso` was, as the web board says it.
pub fn time_ago(iso: &str, now: i64) -> String {
    let Some(at) = epoch_ms(iso) else { return String::new() };
    match (now - at).max(0) / 1000 {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 86_400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

/// `4s`, `1m 02s`, `3h 07m` or `2d 5h`.
pub fn duration(ms: i64) -> String {
    match ms.max(0) / 1000 {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {:02}s", s / 60, s % 60),
        s if s < 86_400 => format!("{}h {:02}m", s / 3600, s / 60 % 60),
        s => format!("{}d {}h", s / 86_400, s / 3600 % 24),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::logic::board::iso;
    use crate::model::{Profile, Project};

    const NOW: i64 = 1_795_000_000_000;

    fn task(id: &str, more: Value) -> Arc<Task> {
        let mut v =
            json!({ "id": id, "host_id": "h", "profile_id": "p", "project_id": "x", "kind": "task", "status": "todo", "key": format!("X-{id}"), "title": id });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        Arc::new(serde_json::from_value(v).unwrap())
    }

    fn ids(tasks: &[Arc<Task>]) -> Vec<&str> {
        tasks.iter().map(|t| t.id.as_str()).collect()
    }

    fn board(tasks: Vec<Arc<Task>>) -> Board {
        let profile = |host: &str, id: &str, name: &str| Profile { host_id: host.into(), id: id.into(), name: name.into(), ..Profile::default() };
        Board {
            profiles: vec![profile("h", "p", "Work"), profile("g", "q", "Work"), profile("h", "o", "Other")],
            projects: vec![Project { host_id: "h".into(), id: "x".into(), profile_id: "p".into(), name: "Zebra".into(), ..Project::default() }],
            tasks: tasks.into_iter().map(|t| ((t.host_id.clone(), t.id.clone()), t)).collect(),
            ..Board::default()
        }
    }

    #[test]
    fn a_board_has_its_projects_or_its_profiles_tasks() {
        let b = board(vec![
            task("1", json!({})),
            task("2", json!({ "project_id": null })),
            task("3", json!({ "host_id": "g", "profile_id": "q", "project_id": "y" })),
            task("4", json!({ "profile_id": "o", "project_id": "z" })),
            task("5", json!({ "parent_id": "1" })),
            task("6", json!({ "task_type": "assistant" })),
            task("7", json!({ "kind": "review" })),
        ]);
        let of = |scope: Scope| {
            let mut ids: Vec<String> = scope.tasks(&b).iter().map(|t| t.id.clone()).collect();
            ids.sort();
            ids
        };
        assert_eq!(of(Scope::Project { host: "h".into(), id: "x".into() }), ["1"]);
        assert_eq!(of(Scope::Profile("Work".into())), ["1", "2", "3"]);
        assert_eq!(of(Scope::Profile("Other".into())), ["4"]);
    }

    #[test]
    fn columns_are_in_order_without_the_long_done() {
        let done = |days: i64| json!({ "status": "done", "done_at": iso(NOW - days * 86_400_000) });
        let c = Columns::new(
            vec![
                task("b", json!({ "position": 2 })),
                task("a", json!({ "position": 1 })),
                task("c", json!({ "position": 2, "created_at": "2026" })),
                task("new", done(1)),
                task("old", done(3)),
                task("q", json!({ "status": "ready_for_merge" })),
            ],
            NOW,
        );
        assert_eq!(ids(c.of(Status::Todo)), ["a", "b", "c"]);
        assert_eq!((ids(c.of(Status::Done)), ids(c.of(QUEUE)), ids(&c.archived)), (vec!["new"], vec!["q"], vec!["old"]));
        assert!(c.of(Status::InReview).is_empty());
    }

    #[test]
    fn a_narrowed_board_has_what_was_asked_for_and_a_reminder_keeps_a_task_away() {
        let c = Columns::new(
            vec![
                task("a", json!({ "position": 1, "title": "Zebra", "starred": true })),
                task("b", json!({ "position": 2, "title": "Apple" })),
                task("c", json!({ "position": 3, "title": "Later", "remind_at": iso(NOW + 60_000) })),
                task("d", json!({ "position": 4, "title": "Now", "remind_at": iso(NOW) })),
                task("e", json!({ "status": "done", "starred": true })),
            ],
            NOW,
        );
        let everything = Query::default();
        assert_eq!(ids(c.shown(&everything, Sort::Manual, Some(NOW)).of(Status::Todo)), ["a", "b", "d"]);
        assert_eq!(ids(c.shown(&everything, Sort::Title, None).of(Status::Todo)), ["b", "c", "d", "a"]);
        assert_eq!(ids(&c.reminders(&everything)), ["d", "c"]);
        let starred = Query { flags: vec![super::super::query::Flag::Starred], statuses: vec![Status::Todo], ..Query::default() };
        let shown = c.shown(&starred, Sort::Manual, None);
        assert_eq!((ids(shown.of(Status::Todo)), shown.all().count(), c.all().count()), (vec!["a"], 1, 5));
    }

    #[test]
    fn a_dropped_card_goes_between_its_neighbours_or_has_them_make_room() {
        let at = |id: &str, position: f64| task(id, json!({ "position": position }));
        assert_eq!(drop_position(&[], 0), (1.0, vec![]));
        let column = [at("a", 1.0), at("b", 2.0)];
        assert_eq!(drop_position(&column, 0), (0.0, vec![]));
        assert_eq!(drop_position(&column, 1), (1.5, vec![]));
        assert_eq!(drop_position(&column, 2), (3.0, vec![]));
        let tied = [at("a", 1.0), at("b", 1.0), at("c", 7.0)];
        assert_eq!(drop_position(&tied, 1), (2.0, vec![(tied[1].clone(), 3.0), (tied[2].clone(), 4.0)]));
    }

    #[test]
    fn a_task_that_never_ran_starts_when_it_goes_in_progress() {
        let host = Host { connected: true, ..Host::default() };
        let fresh = task("1", json!({}));
        assert!(starts_agent(&fresh, Status::InProgress, Some(&host)));
        assert!(!starts_agent(&fresh, Status::InReview, Some(&host)) && !starts_agent(&fresh, Status::InProgress, None));
        assert!(!starts_agent(&fresh, Status::InProgress, Some(&Host { agents: Some(false), ..host.clone() })));
        assert!(!starts_agent(&task("2", json!({ "session_id": "s" })), Status::InProgress, Some(&host)));
        assert!(!starts_agent(&task("3", json!({ "running": true })), Status::InProgress, Some(&host)));
    }

    #[test]
    fn a_search_puts_the_key_first_then_what_is_not_done_then_titles() {
        let b = board(vec![
            task("1", json!({ "title": "Fix the login", "last_activity_at": "2026-01-01" })),
            task("2", json!({ "title": "Other", "description": "about login", "last_activity_at": "2026-03-01" })),
            task("3", json!({ "title": "Login page", "status": "done", "last_activity_at": "2026-04-01" })),
            task("4", json!({ "title": "Login again", "last_activity_at": "2026-02-01" })),
        ]);
        let find = |text: &str| search(&b, &Scope::Profile("Work".into()), text, NOW).iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(find("LOGIN"), ["4", "1", "2", "3"]);
        assert_eq!(find("x-3"), ["3"]);
        assert_eq!(find("zebra page"), ["3"]);
        assert!(find("  ").is_empty() && find("nothing").is_empty());
    }

    #[test]
    fn says_times_as_the_web_board_does() {
        let ago = |s: i64| time_ago(&iso(NOW - s * 1000), NOW);
        assert_eq!([5, 300, 7300, 200_000].map(ago), ["just now", "5m ago", "2h ago", "2d ago"]);
        assert_eq!([4, 62, 3 * 3600 + 420, 190_000].map(|s| duration(s * 1000)), ["4s", "1m 02s", "3h 07m", "2d 4h"]);
    }
}

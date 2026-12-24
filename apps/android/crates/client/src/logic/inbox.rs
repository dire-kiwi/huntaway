//! A profile's threads as an inbox: what waits, what is put off and what is settled
//! (apps/web/src/components/layout/sidebar/inboxModel.ts).

use std::cmp::{Ordering, Reverse};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::board::{epoch_ms, unread_in_review};
use super::kanban::on_board;
use super::stacks::is_ready_to_check;
use super::time::is_due;
use crate::Board;
use crate::model::{Status, Task};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    /// What needs the person first.
    #[default]
    Priority,
    Recent,
}

/// Which project's threads are listed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Only {
    /// By its host and id.
    Project(String, String),
    /// Those in no project.
    Scratch,
}

impl Only {
    fn has(&self, t: &Task) -> bool {
        match self {
            Self::Project(host, id) => t.host_id == *host && t.project_id.as_ref() == Some(id),
            Self::Scratch => t.project_id.is_none(),
        }
    }
}

type Tasks = Vec<Arc<Task>>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inbox {
    pub pinned: Tasks,
    pub inbox: Tasks,
    pub snoozed: Tasks,
    pub backlog: Tasks,
    pub settled: Tasks,
}

/// The threads of the profile called `name`, on every host.
pub fn threads(board: &Board, name: &str) -> Tasks {
    let mine = |t: &Task| board.profiles.iter().any(|p| p.name == name && p.host_id == t.host_id && p.id == t.profile_id);
    board.tasks.values().filter(|t| on_board(t) && mine(t)).cloned().collect()
}

fn tier(t: &Task, now: i64) -> u8 {
    match () {
        () if t.status == Status::NeedsAttention || is_due(t.remind_at.as_deref(), now) => 0,
        () if unread_in_review(t) || is_ready_to_check(t) => 1,
        () if t.running || matches!(t.status, Status::InProgress | Status::ReadyForMerge) => 2,
        () => 3,
    }
}

fn order(a: &Task, b: &Task, sort: Sort, now: i64) -> Ordering {
    let tiers = if sort == Sort::Priority { tier(a, now).cmp(&tier(b, now)) } else { Ordering::Equal };
    let recent = |t: &Task| Reverse((t.last_activity_at.clone(), t.updated_at.clone()));
    tiers.then_with(|| recent(a).cmp(&recent(b))).then_with(|| a.id.cmp(&b.id))
}

fn says(t: &Task, project: Option<&str>, text: &str) -> bool {
    let all = [Some(t.title.as_str()), Some(&t.key), project, t.branch.as_deref(), t.attention_reason.as_deref(), t.group_name.as_deref()];
    all.into_iter().flatten().any(|said| said.to_lowercase().contains(text))
}

impl Inbox {
    /// `project` names the project of a task, for the search.
    pub fn new<'a>(tasks: &[Arc<Task>], sort: Sort, only: Option<&Only>, search: &str, now: i64, project: impl Fn(&Task) -> Option<&'a str>) -> Self {
        let text = search.trim().to_lowercase();
        let mut all = Self::default();
        for t in tasks.iter().filter(|t| only.is_none_or(|o| o.has(t)) && (text.is_empty() || says(t, project(t), &text))) {
            let of = match () {
                () if t.settled_at.is_some() => &mut all.settled,
                () if t.remind_at.is_some() && !is_due(t.remind_at.as_deref(), now) => &mut all.snoozed,
                () if t.status == Status::Backlog => &mut all.backlog,
                () if t.starred => &mut all.pinned,
                () => &mut all.inbox,
            };
            of.push(t.clone());
        }
        all.pinned.sort_by(|a, b| order(a, b, sort, now));
        all.inbox.sort_by(|a, b| order(a, b, sort, now));
        all.snoozed.sort_by_cached_key(|t| (t.remind_at.as_deref().and_then(epoch_ms), t.id.clone()));
        all.backlog.sort_by(|a, b| order(a, b, Sort::Recent, now));
        all.settled.sort_by_cached_key(|t| (Reverse(t.settled_at.clone()), t.id.clone()));
        all
    }

    /// What waits, the pinned first.
    pub fn active(&self) -> impl Iterator<Item = &Arc<Task>> {
        self.pinned.iter().chain(&self.inbox)
    }

    pub fn attention(&self) -> usize {
        self.active().filter(|t| t.status == Status::NeedsAttention).count()
    }

    pub fn is_empty(&self) -> bool {
        [&self.pinned, &self.inbox, &self.snoozed, &self.backlog, &self.settled].into_iter().all(|of| of.is_empty())
    }

    /// The thread to go on with once `t` leaves the inbox: the next one, or the one before the last.
    pub fn after(&self, t: &Task) -> Option<&Arc<Task>> {
        let all: Vec<_> = self.active().collect();
        let Some(at) = all.iter().position(|x| x.host_id == t.host_id && x.id == t.id) else { return all.first().copied() };
        all.get(at + 1).or_else(|| at.checked_sub(1).and_then(|i| all.get(i))).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::super::board::iso;
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn task(id: &str, minutes: i64, more: impl FnOnce(&mut Task)) -> Arc<Task> {
        let at = iso(NOW - minutes * 60_000);
        let mut t = Task {
            id: id.into(),
            title: format!("Task {id}"),
            kind: "task".into(),
            status: Status::Todo,
            last_activity_at: at.clone(),
            updated_at: at,
            ..Task::default()
        };
        more(&mut t);
        Arc::new(t)
    }

    fn ids(of: &[Arc<Task>]) -> Vec<&str> {
        of.iter().map(|t| t.id.as_str()).collect()
    }

    fn inbox(tasks: &[Arc<Task>], sort: Sort, only: Option<&Only>, search: &str) -> Inbox {
        Inbox::new(tasks, sort, only, search, NOW, |t| t.project_id.as_ref().map(|_| "Shop"))
    }

    fn all() -> Vec<Arc<Task>> {
        vec![
            task("todo", 1, |_| {}),
            task("runs", 5, |t| t.running = true),
            task("review", 9, |t| t.status = Status::InReview),
            task("asks", 30, |t| t.status = Status::NeedsAttention),
            task("due", 40, |t| t.remind_at = Some(iso(NOW - 1000))),
            task("later", 2, |t| t.remind_at = Some(iso(NOW + 60_000))),
            task("star", 50, |t| (t.starred, t.project_id) = (true, Some("p".into()))),
            task("idea", 3, |t| t.status = Status::Backlog),
            task("over", 4, |t| (t.starred, t.settled_at) = (true, Some(iso(NOW)))),
        ]
    }

    #[test]
    fn what_needs_the_person_comes_first() {
        let of = inbox(&all(), Sort::Priority, None, "");
        assert_eq!(ids(&of.inbox), ["asks", "due", "review", "runs", "todo"]);
        assert_eq!((ids(&of.pinned), ids(&of.snoozed), ids(&of.backlog), ids(&of.settled)), (vec!["star"], vec!["later"], vec!["idea"], vec!["over"]));
        assert_eq!(ids(&inbox(&all(), Sort::Recent, None, "").inbox), ["todo", "runs", "review", "asks", "due"]);
        assert_eq!(of.attention(), 1);
    }

    #[test]
    fn a_project_and_a_search_narrow_it() {
        assert_eq!(ids(&inbox(&all(), Sort::Priority, Some(&Only::Project(String::new(), "p".into())), "").pinned), ["star"]);
        assert!(inbox(&all(), Sort::Priority, Some(&Only::Scratch), "").pinned.is_empty());
        assert_eq!(ids(&inbox(&all(), Sort::Priority, None, " TASK r").inbox), ["review", "runs"]);
        assert!(inbox(&all(), Sort::Priority, None, "nothing").is_empty());
    }

    #[test]
    fn the_next_thread_follows_one_that_is_settled() {
        let all = all();
        let of = inbox(&all, Sort::Priority, None, "");
        let after = |id: &str| of.after(all.iter().find(|t| t.id == id).unwrap()).map(|t| t.id.as_str());
        assert_eq!((after("star"), after("todo"), after("idea")), (Some("asks"), Some("runs"), Some("star")));
    }
}

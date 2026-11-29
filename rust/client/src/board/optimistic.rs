//! Changes shown before the host's event for them comes (packages/client/src/board/tasks.ts and marks.ts): moving,
//! reordering and starring a card, and a task's star and reminder. Pure here; `Client::move_task` and
//! `Client::save_marks` run them.
//!
//! As built in Rust: a move is shown on top of the board as the host's events leave it, as a mark is, rather than
//! holding the host's events back while it saves (`Atom.optimistic`); a second move of the same card replaces the
//! first.

use std::sync::Arc;

use huntaway_protocol::domain::Task;
use indexmap::IndexMap;
use serde_json::{Map, Value};

use super::merge::{Board, HostItem};

/// A move in flight: the task and its patch (`tasks.update`'s), as `shownAtOnce` shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingMove {
    pub host_id: String,
    pub id: String,
    pub patch: Value,
    /// Which save this is, so a newer one of the same card replaces it.
    pub n: u64,
}

/// What a star or reminder save changes: `starred`, `remind_at`, `reminder` (a `TaskPatch`'s).
pub type Marks = Value;

/// A star or reminder save in flight.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingMarks {
    pub host_id: String,
    pub id: String,
    pub patch: Marks,
    pub n: u64,
}

/// `task` with `changes` (fields of its wire form); the task itself if it doesn't read back.
fn changed(task: &Arc<Task>, changes: Map<String, Value>) -> Arc<Task> {
    if changes.is_empty() {
        return task.clone();
    }
    let Ok(Value::Object(mut wire)) = serde_json::to_value(&**task) else {
        return task.clone();
    };
    for (k, v) in changes {
        wire.insert(k, v);
    }
    match serde_json::from_value::<Task>(Value::Object(wire)) {
        Ok(t) if t == **task => task.clone(),
        Ok(t) => Arc::new(t),
        Err(e) => {
            log::warn!("an optimistic change this client can't show: {e}");
            task.clone()
        }
    }
}

/// The fields of a patch a task shows as they are, and so can be shown before the host answers.
fn shown_at_once(task: &Arc<Task>, patch: &Value) -> Arc<Task> {
    let mut changes = Map::new();
    for k in ["status", "position", "starred", "pen_id"] {
        if let Some(v) = patch.get(k) {
            changes.insert(k.into(), v.clone());
        }
    }
    changed(task, changes)
}

/// The board with a task changed as `patch` will change it (pure).
pub fn with_patch(board: &Board, host_id: &str, id: &str, patch: &Value) -> Board {
    let Some(task) = board.tasks.get(id).filter(|t| &*t.host_id == host_id) else {
        return board.clone();
    };
    let item = shown_at_once(&task.item, patch);
    if Arc::ptr_eq(&item, &task.item) {
        return board.clone();
    }
    let mut tasks = (*board.tasks).clone();
    tasks.insert(
        id.to_owned(),
        HostItem {
            host_id: task.host_id.clone(),
            item,
        },
    );
    Board {
        tasks: Arc::new(tasks),
        ..board.clone()
    }
}

/// `task` as `patch` shows it (pure): a blank or null `remind_at` clears the reminder's note too, as the host does.
pub fn with_marks(task: &Arc<Task>, patch: &Marks) -> Arc<Task> {
    let mut changes = Map::new();
    let remind_at = patch.get("remind_at");
    let cleared = match remind_at {
        Some(Value::Null) => true,
        Some(Value::String(s)) => s.trim().is_empty(),
        _ => false,
    };
    if let Some(v) = patch.get("starred") {
        changes.insert("starred".into(), v.clone());
    }
    if let Some(v) = remind_at {
        changes.insert(
            "remind_at".into(),
            if cleared { Value::Null } else { v.clone() },
        );
    }
    if cleared {
        changes.insert("reminder".into(), Value::Null);
    } else if let Some(v) = patch.get("reminder") {
        changes.insert("reminder".into(), v.clone());
    }
    changed(task, changes)
}

/// The tasks with the saves in flight shown on them, oldest first (pure); the same map when none is.
pub fn with_pending_marks(
    tasks: &Arc<IndexMap<String, HostItem<Task>>>,
    pending: &[PendingMarks],
) -> Arc<IndexMap<String, HostItem<Task>>> {
    if pending.is_empty() {
        return tasks.clone();
    }
    let mut out = (**tasks).clone();
    for p in pending {
        if let Some(t) = out
            .get_mut(&p.id)
            .filter(|t| &*t.host_id == p.host_id.as_str())
        {
            t.item = with_marks(&t.item, &p.patch);
        }
    }
    Arc::new(out)
}

/// The board with the moves and then the marks in flight shown on it.
pub fn shown(board: &Board, moves: &[PendingMove], marks: &[PendingMarks]) -> Board {
    let mut b = board.clone();
    for m in moves {
        b = with_patch(&b, &m.host_id, &m.id, &m.patch);
    }
    let tasks = with_pending_marks(&b.tasks, marks);
    if !Arc::ptr_eq(&tasks, &b.tasks) {
        b.tasks = tasks;
    }
    b
}

#[cfg(test)]
mod tests {
    // The optimistic cases of packages/client/test/board.test.ts.
    use super::*;
    use crate::board::merge::HostPart;
    use crate::board::merge::merge_boards;
    use crate::board::merge::tests::{board_of, live};
    use crate::testing::fixtures::{snapshot, task};
    use serde_json::json;

    fn board(tasks: Value) -> Board {
        merge_boards(
            &Board::default(),
            &[HostPart {
                host_id: "host-a".into(),
                session: live("host-a"),
                board: Some(board_of("host-a", vec![snapshot(json!({"tasks": tasks}))])),
                entry: None,
            }],
            Some("host-a"),
            true,
        )
    }

    #[test]
    fn an_optimistic_patch_shows_the_new_status_place_star_and_pen_and_nothing_else() {
        let b = board(json!([task(json!({}))]));
        let moved = with_patch(
            &b,
            "host-a",
            "task-1",
            &json!({"status": "in_progress", "position": 7, "starred": true, "title": "Not shown until it is saved"}),
        );
        let t = &moved.tasks["task-1"];
        assert_eq!(t.status.as_str(), "in_progress");
        assert_eq!(t.position, 7.0);
        assert!(t.starred);
        assert_eq!(t.title, "A task");
        // Another host's task with that id is not this one.
        let other = with_patch(&b, "host-b", "task-1", &json!({"status": "done"}));
        assert!(Arc::ptr_eq(&other.tasks, &b.tasks));
    }

    #[test]
    fn star_and_reminder_saves_in_flight_show_on_the_hosts_task_in_order() {
        let b = board(json!([task(json!({}))]));
        assert!(Arc::ptr_eq(&with_pending_marks(&b.tasks, &[]), &b.tasks));
        let p = |patch: Value, host: &str| PendingMarks {
            host_id: host.into(),
            id: "task-1".into(),
            patch,
            n: 0,
        };
        // A snooze, then a clear while the snooze saves: the clear shows, and takes the note with it.
        let snooze = p(
            json!({"remind_at": "2026-11-12T10:00:00.000Z", "reminder": "Think it over"}),
            "host-a",
        );
        let clear = p(json!({"remind_at": null}), "host-a");
        let t = &with_pending_marks(&b.tasks, std::slice::from_ref(&snooze))["task-1"];
        assert_eq!(
            (t.remind_at.as_deref(), t.reminder.as_deref()),
            (Some("2026-11-12T10:00:00.000Z"), Some("Think it over"))
        );
        let t = &with_pending_marks(&b.tasks, &[snooze, clear])["task-1"];
        assert_eq!(
            (t.remind_at.as_deref(), t.reminder.as_deref()),
            (None, None)
        );
        // A star on top of what the host says (a rename meanwhile stays); another host's task is not this one.
        let renamed = board(json!([task(json!({"title": "Renamed meanwhile"}))]));
        let t =
            &with_pending_marks(&renamed.tasks, &[p(json!({"starred": true}), "host-a")])["task-1"];
        assert!(t.starred);
        assert_eq!(t.title, "Renamed meanwhile");
        assert!(
            !with_pending_marks(&b.tasks, &[p(json!({"starred": true}), "host-b")])["task-1"]
                .starred
        );
    }
}

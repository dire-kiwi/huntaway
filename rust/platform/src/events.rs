//! The board's event bus (apps/server/src/platform/Events.ts): numbers each event, keeps a tail of them for a
//! subscriber that resumes, and publishes to every subscriber. A subscriber that falls [`BACKLOG`] behind is cut off:
//! its stream ends, and `board.watch` sends `resync`.
//!
//! An event emitted inside [`crate::db::Db::tx`] (with [`crate::db::Tx::emit`]) is published after the commit, in
//! commit order, and not at all on a rollback; [`Events::emit`] publishes at once. This is the only way anything
//! reaches a client.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use huntaway_protocol::events::{BoardEvent, Since};
use serde_json::Value;
use tokio::sync::mpsc;

/// How many events are kept for a subscriber that resumes, not counting those a later one replaces.
pub const TAIL: usize = 5000;
/// How many events a subscriber may fall behind before it is cut off.
pub const BACKLOG: usize = 10_000;

/// An event's fields but `type` and `seq`, in its schema's order.
pub type Fields = Vec<(String, Value)>;

pub struct Events {
    /// This process's boot id: a `since` from another boot cannot be replayed.
    pub boot: String,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    seq: i64,
    subscribers: Vec<mpsc::Sender<BoardEvent>>,
    tail: Tail,
}

/// The events kept for a replay, by number. One a later event replaces (`replacedBy`) is dropped at once, so it holds
/// at most [`TAIL`] events.
#[derive(Default)]
pub struct Tail {
    events: BTreeMap<i64, BoardEvent>,
    /// The number of the latest event of each `replacedBy` key.
    latest: HashMap<String, i64>,
    /// The newest event dropped for room (not replaced): a `since` below it can't be replayed.
    floor: i64,
}

impl Tail {
    /// Adds `event`, deleting an earlier one with its key, and drops the oldest past [`TAIL`].
    pub fn keep(&mut self, event: BoardEvent) {
        let seq = event.seq();
        if let Some(key) = event.replaced_by()
            && let Some(before) = self.latest.insert(key, seq)
        {
            self.events.remove(&before);
        }
        self.events.insert(seq, event);
        while self.events.len() > TAIL {
            let Some((seq, oldest)) = self.events.pop_first() else {
                break;
            };
            self.floor = seq;
            if let Some(key) = oldest.replaced_by()
                && self.latest.get(&key) == Some(&seq)
            {
                self.latest.remove(&key);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

/// A subscription: the number it continues from, the replay if `since` could be served, and the live events.
pub struct Watch {
    pub seq: i64,
    /// With a `since` this boot's tail still covers: the events after it. Otherwise none, and a snapshot is due.
    pub replay: Option<Vec<BoardEvent>>,
    /// Every event after `seq`. It ends (`recv` gives None) when this subscriber fell [`BACKLOG`] behind.
    pub live: mpsc::Receiver<BoardEvent>,
}

impl Events {
    pub fn new() -> Events {
        Events {
            boot: uuid::Uuid::new_v4().to_string(),
            state: Mutex::new(State::default()),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The last number given.
    pub fn seq(&self) -> i64 {
        self.state().seq
    }

    /// Publishes an event of `kind` with `fields` at once. Inside a transaction, use [`crate::db::Tx::emit`].
    pub fn emit(&self, kind: &str, fields: impl IntoIterator<Item = (String, Value)>) {
        let mut state = self.state();
        Events::publish(&mut state, kind, fields);
    }

    /// Publishes events at once, in order, as one batch (a transaction's, after its commit): no subscriber that
    /// [`Events::sync`]s after taking the first sees only some of them, as no fiber of the TS server's runs between
    /// the events one commit publishes.
    pub fn emit_all(&self, events: impl IntoIterator<Item = (String, Fields)>) {
        let mut state = self.state();
        for (kind, fields) in events {
            Events::publish(&mut state, &kind, fields);
        }
    }

    /// Waits until a batch being published ([`Events::emit_all`]) is all published: a subscriber that took an event
    /// calls it before taking what else is there, to take the rest of the event's batch with it.
    pub fn sync(&self) {
        drop(self.state());
    }

    fn publish(state: &mut State, kind: &str, fields: impl IntoIterator<Item = (String, Value)>) {
        let event = BoardEvent::new(kind, fields, state.seq + 1);
        state.seq += 1;
        // A full queue is a subscriber that fell behind: it is dropped, which ends its stream. A closed one is gone.
        state
            .subscribers
            .retain(|s| s.try_send(event.clone()).is_ok());
        state.tail.keep(event);
    }

    /// Subscribes, from `since` when this boot can replay it. The subscription lasts until `live` is dropped.
    pub fn watch(&self, since: Option<&Since>) -> Watch {
        let (tx, live) = mpsc::channel(BACKLOG);
        let mut state = self.state();
        let replay = since
            .filter(|s| s.boot == self.boot && s.seq <= state.seq && s.seq >= state.tail.floor)
            .map(|s| {
                state
                    .tail
                    .events
                    .range(s.seq + 1..)
                    .map(|(_, e)| e.clone())
                    .collect()
            });
        state.subscribers.push(tx);
        Watch {
            seq: state.seq,
            replay,
            live,
        }
    }
}

impl Default for Events {
    fn default() -> Self {
        Events::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn gone(id: &str) -> Fields {
        vec![("id".into(), json!(id))]
    }
    fn task_gone(id: &str) -> Fields {
        vec![("id".into(), json!(id)), ("project_id".into(), Value::Null)]
    }
    fn usage(config: &str, plan: &str) -> Fields {
        vec![(
            "usage".into(),
            json!({ "config_id": config, "limits": [], "plan": plan }),
        )]
    }
    fn since(events: &Events, seq: i64) -> Since {
        Since {
            boot: events.boot.clone(),
            seq,
        }
    }
    fn seqs(events: &[BoardEvent]) -> Vec<i64> {
        events.iter().map(BoardEvent::seq).collect()
    }

    #[tokio::test]
    async fn numbers_events_and_delivers_them_to_a_subscriber() {
        let events = Events::new();
        let mut watch = events.watch(None);
        events.emit("project_deleted", gone("a"));
        events.emit("project_deleted", gone("b"));
        let first = watch.live.recv().await.unwrap();
        let second = watch.live.recv().await.unwrap();
        assert_eq!(
            [(first.kind(), first.seq()), (second.kind(), second.seq())],
            [("project_deleted", 1), ("project_deleted", 2)]
        );
    }

    #[test]
    fn replays_from_a_since_of_this_boot_and_asks_for_a_snapshot_otherwise() {
        let events = Events::new();
        for id in ["1", "2", "3"] {
            events.emit("project_deleted", gone(id));
        }
        let resumed = events.watch(Some(&since(&events, 1)));
        assert_eq!(seqs(&resumed.replay.unwrap()), [2, 3]);
        assert_eq!(resumed.seq, 3);
        let other = Since {
            boot: "another".into(),
            seq: 1,
        };
        assert!(events.watch(Some(&other)).replay.is_none());
        assert!(events.watch(Some(&since(&events, 99))).replay.is_none());
        assert!(events.watch(None).replay.is_none());
    }

    #[tokio::test]
    async fn a_subscriber_that_falls_too_far_behind_is_cut_off() {
        let events = Events::new();
        let mut watch = events.watch(None);
        for i in 0..=BACKLOG {
            events.emit("project_deleted", gone(&i.to_string()));
        }
        let mut seen = 0;
        while watch.live.recv().await.is_some() {
            seen += 1;
        }
        // The stream ends after the BACKLOG it holds; board.watch then sends `resync`.
        assert_eq!(seen, BACKLOG);
    }

    #[test]
    fn a_replay_leaves_out_an_event_a_later_one_with_the_same_task_or_config_replaces() {
        let events = Events::new();
        events.emit("usage", usage("c1", "pro")); // 1
        events.emit("project_deleted", gone("p")); // 2
        events.emit("task_deleted", task_gone("t1")); // 3
        events.emit("usage", usage("c1", "max")); // 4, replaces 1
        events.emit("usage", usage("c2", "pro")); // 5
        events.emit("task_deleted", task_gone("t1")); // 6, replaces 3
        let all = events.watch(Some(&since(&events, 0)));
        assert_eq!(seqs(&all.replay.unwrap()), [2, 4, 5, 6]);
        let later = events.watch(Some(&since(&events, 3)));
        assert_eq!(seqs(&later.replay.unwrap()), [4, 5, 6]);
    }

    #[test]
    fn keeps_tail_events_besides_those_replaced() {
        let events = Events::new();
        let tail = TAIL as i64;
        // Replaced ones don't count: a task changing again and again leaves room for every other event.
        for _ in 0..3 * TAIL {
            events.emit("task_deleted", task_gone("busy"));
        }
        for i in 0..TAIL - 1 {
            events.emit("project_deleted", gone(&i.to_string()));
        }
        let whole = events.watch(Some(&since(&events, 0))).replay.unwrap();
        assert_eq!(whole.len(), TAIL);
        assert_eq!(whole[0].seq(), 3 * tail);
        // One more drops the oldest kept (the busy task's last), which a `since` before it needed.
        events.emit("project_deleted", gone("last"));
        assert!(
            events
                .watch(Some(&since(&events, 3 * tail - 1)))
                .replay
                .is_none()
        );
        let after = events
            .watch(Some(&since(&events, 3 * tail)))
            .replay
            .unwrap();
        assert_eq!(after.len(), TAIL);
        assert_eq!(after.last().unwrap().seq(), 4 * tail);
    }

    #[test]
    fn holds_no_more_than_tail_events_under_mixed_traffic() {
        let mut tail = Tail::default();
        let mut most = 0;
        // Half of the events are three busy tasks' changes, half are other events.
        for seq in 1..=(4 * TAIL) as i64 {
            let event = if seq % 2 == 0 {
                BoardEvent::new("task_deleted", task_gone(&format!("busy-{}", seq % 3)), seq)
            } else {
                BoardEvent::new("project_deleted", gone(&seq.to_string()), seq)
            };
            tail.keep(event);
            most = most.max(tail.len());
        }
        assert_eq!(most, TAIL);
        let busy = tail
            .events
            .values()
            .filter(|e| e.kind() == "task_deleted")
            .count();
        assert_eq!(busy, 3, "one of each busy task");
        assert_eq!(tail.latest.len(), 3);
        assert!(tail.floor < *tail.events.keys().next().unwrap());
    }
}

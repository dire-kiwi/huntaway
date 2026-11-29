//! The board's event bus (apps/server/src/platform/Events.ts): numbers each event, keeps a tail of them for a
//! subscriber that resumes, and publishes to every subscriber. A subscriber that falls `BACKLOG` behind is cut off: its
//! stream ends with `resync`.
//!
//! This server changes nothing yet, so nothing emits; `board.watch` subscribes all the same, so that resuming and the
//! live stream work the TS server's way once writes come.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use huntaway_protocol::events::{BoardEvent, Since};
use serde_json::Value;
use tokio::sync::mpsc;

/// How many events are kept for a subscriber that resumes, not counting those a later one replaces.
pub const TAIL: usize = 5000;
/// How many events a subscriber may fall behind before it is cut off with `resync`.
pub const BACKLOG: usize = 10_000;

pub struct Bus {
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

/// The events kept for a replay, by number. One a later event replaces is dropped at once.
#[derive(Default)]
struct Tail {
    events: BTreeMap<i64, BoardEvent>,
    latest: HashMap<String, i64>,
    /// The newest event dropped for room (not replaced): a `since` below it can't be replayed.
    floor: i64,
}

impl Tail {
    fn keep(&mut self, event: BoardEvent) {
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
}

/// A subscription: the number it continues from, the replay if `since` could be served, and the live events.
pub struct Watch {
    pub seq: i64,
    /// With a `since` this boot's tail still covers: the events after it. Otherwise none, and a snapshot is due.
    pub replay: Option<Vec<BoardEvent>>,
    pub live: mpsc::Receiver<BoardEvent>,
}

impl Bus {
    pub fn new() -> Bus {
        Bus {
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

    /// Publishes an event of `kind` with `fields` (its schema's fields but `type` and `seq`, in order).
    pub fn emit(&self, kind: &str, fields: impl IntoIterator<Item = (String, Value)>) {
        let mut state = self.state();
        let event = BoardEvent::new(kind, fields, state.seq + 1);
        state.seq += 1;
        state
            .subscribers
            .retain(|s| s.try_send(event.clone()).is_ok());
        state.tail.keep(event);
    }

    /// Subscribes, from `since` when this boot can replay it.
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

impl Default for Bus {
    fn default() -> Self {
        Bus::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str) -> Vec<(String, Value)> {
        vec![("task".into(), serde_json::json!({ "id": id }))]
    }

    #[tokio::test]
    async fn numbers_publishes_and_replays() {
        let bus = Bus::new();
        let mut first = bus.watch(None);
        assert_eq!((first.seq, first.replay.is_none()), (0, true));
        bus.emit("task", task("a"));
        bus.emit("task", task("b"));
        bus.emit("task", task("a"));
        assert_eq!(first.live.recv().await.unwrap().seq(), 1);
        // A later event about the same task replaces the earlier one in a replay.
        let since = Since {
            boot: bus.boot.clone(),
            seq: 0,
        };
        let resumed = bus.watch(Some(&since));
        let seqs: Vec<i64> = resumed
            .replay
            .unwrap()
            .iter()
            .map(BoardEvent::seq)
            .collect();
        assert_eq!((resumed.seq, seqs), (3, vec![2, 3]));
        // Another boot's, or one from the future, is a snapshot.
        assert!(
            bus.watch(Some(&Since {
                boot: "other".into(),
                seq: 0
            }))
            .replay
            .is_none()
        );
        assert!(
            bus.watch(Some(&Since {
                boot: bus.boot.clone(),
                seq: 9
            }))
            .replay
            .is_none()
        );
    }
}

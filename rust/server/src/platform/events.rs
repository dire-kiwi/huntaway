//! The board's events: numbered in the order they were committed, sent to everyone watching, and the last of them kept for
//! those who come back. Who is too slow to take them is told to start over.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use tokio::sync::mpsc;

pub const TAIL: usize = 5000;
pub const BACKLOG: usize = 10_000;

pub type Event = Arc<Value>;

pub struct Events {
    /// This start of the server: what `seq` counts from is gone with it.
    pub boot: String,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    seq: i64,
    watchers: Vec<mpsc::Sender<Event>>,
    tail: Tail,
}

#[derive(Default)]
struct Tail {
    events: BTreeMap<i64, Event>,
    /// Where the last event about each task and usage is: only that one is kept.
    latest: HashMap<String, i64>,
    /// The last `seq` that was dropped for want of room.
    floor: i64,
}

pub struct Watch {
    pub seq: i64,
    /// What was missed since, when it is all still here.
    pub replay: Option<Vec<Event>>,
    pub live: mpsc::Receiver<Event>,
}

pub struct Since {
    pub boot: String,
    pub seq: i64,
}

fn replaced_by(event: &Value) -> Option<String> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    Some(match event["type"].as_str()? {
        "task" => format!("task {}", text(&event["task"]["id"])),
        "task_deleted" => format!("task {}", text(&event["id"])),
        "usage" => format!("usage {}", text(&event["usage"]["config_id"])),
        _ => return None,
    })
}

impl Tail {
    fn keep(&mut self, seq: i64, event: Event) {
        if let Some(key) = replaced_by(&event)
            && let Some(before) = self.latest.insert(key, seq)
        {
            self.events.remove(&before);
        }
        self.events.insert(seq, event);
        while self.events.len() > TAIL {
            let Some((seq, oldest)) = self.events.pop_first() else { break };
            self.floor = seq;
            if let Some(key) = replaced_by(&oldest)
                && self.latest.get(&key) == Some(&seq)
            {
                self.latest.remove(&key);
            }
        }
    }
}

impl Default for Events {
    fn default() -> Self {
        Self { boot: super::text::uuid(), state: Mutex::default() }
    }
}

impl Events {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn publish(&self, mut event: Value) {
        let mut state = self.state();
        state.seq += 1;
        let seq = state.seq;
        event["seq"] = json!(seq);
        let event = Arc::new(event);
        // One that is full is dropped: its stream ends, and says so.
        state.watchers.retain(|w| w.try_send(event.clone()).is_ok());
        state.tail.keep(seq, event);
    }

    pub fn seq(&self) -> i64 {
        self.state().seq
    }

    pub fn watch(&self, since: Option<&Since>) -> Watch {
        let (sender, live) = mpsc::channel(BACKLOG);
        let mut state = self.state();
        state.watchers.retain(|w| !w.is_closed());
        state.watchers.push(sender);
        let replay = since
            .filter(|s| s.boot == self.boot && s.seq <= state.seq && s.seq >= state.tail.floor)
            .map(|s| state.tail.events.range(s.seq + 1..).map(|(_, e)| e.clone()).collect());
        Watch { seq: state.seq, replay, live }
    }

    pub fn resync(&self) -> Event {
        Arc::new(json!({"type": "resync", "seq": self.seq()}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, title: &str) -> Value {
        json!({"type": "task", "task": {"id": id, "title": title}})
    }

    #[test]
    fn what_was_missed_is_replayed_once_each() {
        let events = Events::default();
        events.publish(task("a", "one"));
        let since = Since { boot: events.boot.clone(), seq: 1 };
        events.publish(task("b", "one"));
        events.publish(task("b", "two"));
        let watch = events.watch(Some(&since));
        let replay = watch.replay.unwrap();
        assert_eq!(watch.seq, 3);
        assert_eq!(replay.iter().map(|e| e["task"]["title"].as_str().unwrap()).collect::<Vec<_>>(), ["two"]);
        assert!(events.watch(Some(&Since { boot: "another".into(), seq: 1 })).replay.is_none());
        assert!(events.watch(None).replay.is_none());
    }

    #[test]
    fn too_far_back_is_not_replayed() {
        let events = Events::default();
        for n in 0..TAIL + 3 {
            events.publish(json!({"type": "agent_tools_changed", "n": n}));
        }
        let at = |seq| events.watch(Some(&Since { boot: events.boot.clone(), seq })).replay.map(|r| r.len());
        assert_eq!(at(2), None);
        assert_eq!(at(3), Some(TAIL));
    }

    #[tokio::test]
    async fn one_that_is_too_slow_is_let_go() {
        let events = Events::default();
        let mut watch = events.watch(None);
        for _ in 0..=BACKLOG {
            events.publish(json!({"type": "agent_tools_changed"}));
        }
        let mut n = 0;
        while watch.live.recv().await.is_some() {
            n += 1;
        }
        assert_eq!(n, BACKLOG);
    }
}

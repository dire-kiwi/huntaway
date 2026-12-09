//! What the golden tests share: the fixtures (recorded by rust/agents/scripts/record.mjs), a thread folded as the
//! board folds it, and JSON compared as text.

#![allow(dead_code)]

use std::path::PathBuf;

use huntaway_agents::claude::translate::TurnFacts;
use huntaway_protocol::contracts::Agent;
use huntaway_protocol::thread::{
    AnyThreadEvent, Item, Snapshot, Thread, ThreadEvent, ThreadRequest, ThreadStatus, apply_event,
    initial_state,
};
use huntaway_threads::NewEvent;
use huntaway_threads::model::{ItemMeta, ItemMetas};
use serde::Serialize;
use serde_json::Value;

pub fn fixture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).expect("a fixture is JSON")
}

/// `value` as JSON text, as a TypeScript client would get it.
pub fn text(value: &impl Serialize) -> String {
    serde_json::to_string(value).expect("it serializes")
}

/// Asserts that `ours` is `theirs` as JSON text, key order included.
#[track_caller]
pub fn same(ours: &impl Serialize, theirs: &Value, what: &str) {
    let (a, b) = (text(ours), text(theirs));
    assert!(a == b, "{what}\n ours: {a}\ntheirs: {b}");
}

/// A thread the board folds its events into.
pub struct Folded {
    pub snapshot: Snapshot,
}

impl Folded {
    pub fn new(created_at: &str) -> Folded {
        let thread = Thread {
            id: "thread".into(),
            harness: Agent::Claude,
            status: ThreadStatus::Idle,
            title: None,
            model: None,
            effort: None,
            permission_mode: None,
            cwd: None,
            session_id: None,
            created_at: created_at.into(),
            updated_at: None,
        };
        Folded {
            snapshot: initial_state(thread),
        }
    }

    /// Each event saved, one at a time, and applied.
    pub fn append(&mut self, events: &[NewEvent]) {
        for e in events {
            let saved = e.clone().saved("thread", self.snapshot.seq + 1);
            let event: ThreadEvent =
                serde_json::from_value(serde_json::to_value(&saved).unwrap()).unwrap();
            apply_event(&mut self.snapshot, &AnyThreadEvent::Known(event));
        }
    }

    pub fn items(&self) -> &[Item] {
        &self.snapshot.items
    }

    pub fn requests(&self) -> &[ThreadRequest] {
        &self.snapshot.requests
    }
}

pub fn events_of(v: &Value) -> Vec<NewEvent> {
    serde_json::from_value(v.clone()).expect("events read")
}

pub fn turn_of(v: Option<&Value>) -> Option<TurnFacts> {
    let v = v?;
    Some(TurnFacts {
        cost: v["cost"].as_f64().unwrap(),
        stopping: v["stopping"].as_bool().unwrap(),
        compact: v["compact"].as_bool().unwrap(),
    })
}

/// Metas as the fixtures write them: `[id, meta]` pairs in order.
pub fn meta_pairs(metas: &ItemMetas) -> Vec<(String, ItemMeta)> {
    metas.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
}

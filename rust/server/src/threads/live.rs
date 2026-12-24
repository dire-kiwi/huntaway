//! What is told of the threads as it happens: their events once they are committed, and what an agent is writing before it is
//! an item.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::store::text;

#[derive(Default)]
pub struct Live(Mutex<State>);

#[derive(Default)]
struct State {
    watchers: HashMap<String, Vec<mpsc::UnboundedSender<Value>>>,
    /// What each agent is writing now.
    previews: HashMap<String, Preview>,
    started: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preview {
    pub item_id: String,
    pub text: String,
    /// Its length as JavaScript counts it, which is what the clients' offsets are in.
    units: usize,
}
impl Preview {
    pub fn wire(&self) -> Value {
        json!({"item_id": self.item_id, "text": self.text})
    }
}

/// How long a text is as JavaScript has it.
pub fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

impl State {
    fn say(&mut self, task: &str, messages: &[Value]) {
        if let Some(all) = self.watchers.get_mut(task) {
            all.retain(|w| messages.iter().all(|m| w.send(m.clone()).is_ok()));
            if all.is_empty() {
                self.watchers.remove(task);
            }
        }
    }
}

impl Live {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn watch(&self, task: &str) -> mpsc::UnboundedReceiver<Value> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut state = self.state();
        let all = state.watchers.entry(task.to_owned()).or_default();
        all.retain(|w| !w.is_closed());
        all.push(sender);
        receiver
    }

    pub fn watchers(&self, task: &str) -> usize {
        self.state().watchers.get(task).map_or(0, |all| all.iter().filter(|w| !w.is_closed()).count())
    }

    /// Tells what was saved. An item of the thread itself ends what its agent was writing: that is what it became.
    pub fn saved(&self, task: &str, events: &[Value]) {
        let mut state = self.state();
        if events.iter().any(|e| text(e, "type") == "item.added" && e["item"]["parent_id"].is_null()) {
            state.previews.remove(task);
        }
        state.say(task, events);
    }

    /// More of what the thread's agent is writing.
    pub fn preview(&self, boot: &str, task: &str, more: &str, seq: impl FnOnce() -> i64) {
        if more.is_empty() {
            return;
        }
        let mut state = self.state();
        let started = state.started + 1;
        let current = state.previews.entry(task.to_owned()).or_default();
        let new = current.item_id.is_empty();
        if new {
            current.item_id = format!("stream:{boot}:{started}");
        }
        let (item_id, offset) = (current.item_id.clone(), current.units);
        current.text.push_str(more);
        current.units += units(more);
        if new {
            state.started = started;
        }
        if state.watchers.contains_key(task) {
            state.say(task, &[json!({"type": "preview", "thread_id": task, "seq": seq(), "item_id": item_id, "offset": offset, "text": more})]);
        }
    }

    pub fn end_preview(&self, task: &str) {
        self.state().previews.remove(task);
    }

    pub fn preview_of(&self, task: &str) -> Option<Preview> {
        self.state().previews.get(task).cloned()
    }
}

/// The same messages with what was written in pieces put together.
pub fn joined(messages: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    let piece = |m: &Value| text(m, "type") == "preview" && m["offset"].is_number();
    for m in messages {
        if let Some(before) = out.last_mut()
            && piece(before)
            && piece(&m)
            && before["item_id"] == m["item_id"]
            && m["offset"].as_u64() == before["offset"].as_u64().map(|at| at + units(text(before, "text")) as u64)
        {
            before["seq"] = m["seq"].clone();
            before["text"] = json!(format!("{}{}", text(before, "text"), text(&m, "text")));
        } else {
            out.push(m);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_agent_writes_is_told_in_pieces_and_ends_with_its_item() {
        let live = Live::default();
        live.preview("b", "t", "Hé ", || 4);
        let mut watch = live.watch("t");
        live.preview("b", "t", "😀", || 4);
        live.preview("b", "t", "!", || 4);
        assert_eq!(live.preview_of("t").unwrap().text, "Hé 😀!");
        let told = joined(vec![watch.try_recv().unwrap(), watch.try_recv().unwrap()]);
        assert_eq!(told, [json!({"type": "preview", "thread_id": "t", "seq": 4, "item_id": "stream:b:1", "offset": 3, "text": "😀!"})]);
        live.saved("t", &[json!({"type": "item.added", "item": {"id": "x", "parent_id": "sub"}})]);
        assert!(live.preview_of("t").is_some());
        live.saved("t", &[json!({"type": "item.added", "item": {"id": "x"}})]);
        assert!(live.preview_of("t").is_none());
        live.preview("b", "t", "Next", || 5);
        assert_eq!(live.preview_of("t").unwrap().item_id, "stream:b:2");
        drop(watch);
        assert_eq!(live.watchers("t"), 0);
    }
}

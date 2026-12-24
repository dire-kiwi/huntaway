//! What the board is asked for as it is drawn: a view names a call, gets the answer there is, and the poll asks for what
//! has none or is old. The web app's `query` atoms.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use huntaway_client::model::Session;
use huntaway_client::{Board, CallError, Pending};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::state::State;

/// Answers that nothing has looked at for so long are forgotten.
const KEEP: i64 = 5 * 60_000;
/// After a refusal it is asked again no sooner.
const RETRY: i64 = 30_000;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    host: String,
    method: &'static str,
    payload: String,
}

#[derive(Default)]
struct Read {
    payload: Value,
    answer: Option<Rc<Result<Value, CallError>>>,
    /// The answer as the view that asked reads it.
    parsed: RefCell<Option<Rc<dyn Any>>>,
    pending: Option<Pending<Value>>,
    /// When it was last asked for.
    asked: Option<i64>,
    /// When a view last looked at it.
    seen: i64,
    /// The drawing that looked at it last.
    drawn: u64,
    every: Option<Duration>,
    stale: bool,
}

#[derive(Default)]
pub struct Reads {
    all: RefCell<HashMap<Key, Read>>,
    /// Counts the drawings of the window.
    drawing: Cell<u64>,
    now: Cell<i64>,
}

/// What a query has come to.
#[derive(Clone, Debug, Default)]
pub enum Answer {
    #[default]
    Asking,
    Got(Rc<Result<Value, CallError>>),
}

impl Answer {
    pub fn value(&self) -> Option<&Value> {
        match self {
            Self::Got(answer) => answer.as_ref().as_ref().ok(),
            Self::Asking => None,
        }
    }
}

/// What a query has come to, read as a `T`.
#[derive(Clone, Debug)]
pub enum Got<T> {
    Asking,
    Refused(String),
    Is(Rc<T>),
}

impl<T> Got<T> {
    pub fn is(&self) -> Option<&Rc<T>> {
        if let Self::Is(it) = self { Some(it) } else { None }
    }

    pub fn refused(&self) -> Option<&str> {
        if let Self::Refused(why) = self { Some(why) } else { None }
    }
}

impl Reads {
    /// Has `value` as an answer that came, for a scene.
    pub fn put(&self, host: &str, method: &'static str, payload: Value, value: Value) {
        let key = Key { host: host.to_owned(), method, payload: payload.to_string() };
        let answer = Some(Rc::new(Ok(value)));
        self.all.borrow_mut().insert(key, Read { payload, answer, asked: Some(0), ..Read::default() });
    }

    /// Whether an answer of `method` that is there is about to be another.
    pub fn renews(&self, method: &str) -> bool {
        self.all.borrow().iter().any(|(key, read)| key.method == method && (read.stale || read.pending.is_some()))
    }

    /// When `method` was last asked for.
    pub fn asked(&self, method: &str) -> Option<i64> {
        self.all.borrow().iter().filter(|(key, _)| key.method == method).filter_map(|(_, read)| read.asked).max()
    }

    /// What is known of `method`, by what it was asked with.
    #[cfg(test)]
    pub fn known(&self, method: &str) -> Vec<(Value, Value)> {
        let all = self.all.borrow();
        let answers = all
            .iter()
            .filter(|(key, _)| key.method == method)
            .filter_map(|(_, read)| Some((read.payload.clone(), read.answer.as_ref()?.as_ref().as_ref().ok()?.clone())));
        answers.collect()
    }

    pub fn begin_drawing(&self) {
        self.drawing.set(self.drawing.get() + 1);
    }
}

impl State {
    /// `method`'s answer on `host`, asked for once this has been drawn, and again `every` so often while it is shown in a
    /// window that is looked at.
    pub fn read(&self, host: &str, method: &'static str, payload: Value, every: Option<Duration>) -> Answer {
        let key = Key { host: host.to_owned(), method, payload: payload.to_string() };
        let mut all = self.reads.all.borrow_mut();
        let read = all.entry(key).or_insert_with(|| {
            // The poll that asks runs before a drawing, so there has to be another.
            (self.wake())();
            Read { payload, ..Read::default() }
        });
        (read.drawn, read.seen, read.every) = (self.reads.drawing.get(), self.reads.now.get(), every);
        read.answer.clone().map_or(Answer::Asking, Answer::Got)
    }

    /// `read`, with the answer as a `T`, which is made of it once.
    pub fn read_as<T: DeserializeOwned + 'static>(&self, host: &str, method: &'static str, payload: Value, every: Option<Duration>) -> Got<T> {
        let key = Key { host: host.to_owned(), method, payload: payload.to_string() };
        let Answer::Got(answer) = self.read(host, method, payload, every) else { return Got::Asking };
        let value = match answer.as_ref() {
            Ok(value) => value,
            Err(why) => return Got::Refused(why.text.clone()),
        };
        let all = self.reads.all.borrow();
        let parsed = all.get(&key).map(|read| &read.parsed);
        if let Some(it) = parsed.and_then(|p| p.borrow().clone()).and_then(|it| it.downcast::<T>().ok()) {
            return Got::Is(it);
        }
        match T::deserialize(value) {
            Ok(it) => {
                let it = Rc::new(it);
                if let Some(p) = parsed {
                    *p.borrow_mut() = Some(it.clone());
                }
                Got::Is(it)
            }
            Err(why) => Got::Refused(format!("The host's answer isn't one this app knows: {why}")),
        }
    }

    /// Has what `methods` answered asked for again: something changed it. What is shown stays until then.
    pub fn reread(&self, methods: &[&str]) {
        for (key, read) in self.reads.all.borrow_mut().iter_mut() {
            read.stale |= methods.contains(&key.method);
        }
        (self.wake())();
    }

    /// Has what the hosts told of since `before` asked for again, and all of a host that was away.
    pub fn reread_news(&self, before: &Board) {
        let told = |((host, topic), seq): &(&(String, String), &u64)| before.news.get(&(host.clone(), topic.clone())) != Some(*seq);
        let news: Vec<_> = self.board.news.iter().filter(told).map(|((host, topic), _)| (host, topic.split_once('/').unwrap_or((topic, "")))).collect();
        let live = |of: &Board, host: &String| of.sessions.get(host) == Some(&Session::Live);
        let back: Vec<_> = self.board.sessions.keys().filter(|host| before.loaded && live(&self.board, host) && !live(before, host)).collect();
        for (key, read) in self.reads.all.borrow_mut().iter_mut() {
            let of = |topic: &str| match topic {
                "tools" => key.method.starts_with("agentTools."),
                "images" => key.method.starts_with("images."),
                "checkpoints" => key.method.starts_with("checkpoints."),
                "automations" => key.method.starts_with("automations."),
                "learning" => key.method.starts_with("learning."),
                "workflows" => key.method == "workflows.list",
                "workflow-runs" => key.method == "workflows.runsOfTask",
                "rules" => key.method == "approvalRules.get",
                "log" => key.method == "approvalRules.log",
                "project" => key.method == "projects.systemPrompt",
                _ => false,
            };
            // The gallery is told of by its project, which a task's own images aren't asked for with.
            let about = |topic: &str, id: &str| of(topic) && (topic == "images" || key.payload.contains(id));
            read.stale |= back.contains(&&key.host) || news.iter().any(|(host, (topic, id))| **host == key.host && about(topic, id));
        }
    }

    /// Takes the answers that have come and asks for what is missing. True when something shown changed.
    pub fn sync_reads(&self, now: i64, tx: &mut rune::Tx) -> bool {
        let Some(client) = &self.client else { return false };
        self.reads.now.set(now);
        let mut changed = false;
        let mut next: Option<i64> = None;
        let mut all = self.reads.all.borrow_mut();
        let drawing = self.reads.drawing.get();
        all.retain(|_, read| read.pending.is_some() || read.drawn == drawing || now - read.seen < KEEP);
        for (key, read) in all.iter_mut() {
            if let Some(answer) = read.pending.as_mut().and_then(Pending::take) {
                read.pending = None;
                // A refusal doesn't take away what is known, unless it is that it's gone.
                let keeps = answer.as_ref().is_err_and(|why| why.tag != "NotFound") && read.answer.as_ref().is_some_and(|had| had.is_ok());
                if !keeps && read.answer.as_deref() != Some(&answer) {
                    read.answer = Some(Rc::new(answer));
                    read.parsed.take();
                    changed = true;
                }
            }
            if read.drawn != drawing || read.pending.is_some() {
                continue;
            }
            let every = match read.answer.as_deref() {
                Some(Err(_)) => Some(read.every.map_or(RETRY, |e| e.as_millis() as i64)),
                _ => read.every.map(|e| e.as_millis() as i64),
            };
            let due = read.asked.zip(every).map(|(asked, every)| asked + every);
            if read.asked.is_none() || read.stale || (self.focused && due.is_some_and(|due| due <= now)) {
                read.pending = Some(client.call(&key.host, key.method, read.payload.clone()));
                (read.asked, read.stale) = (Some(now), false);
            } else if let Some(due) = due.filter(|_| self.focused) {
                next = Some(next.map_or(due, |n| n.min(due)));
            }
        }
        if let Some(next) = next {
            tx.wake_after(Duration::from_millis((next - now).max(0).unsigned_abs()));
        }
        changed
    }
}

//! What the board is asked for as it is drawn: a view names a call, gets the answer there is, and the poll asks for what
//! has none or is old. The web app's `query` atoms.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use huntaway_client::{CallError, Pending};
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

impl Reads {
    /// Has `value` as an answer that came, for a scene.
    pub fn put(&self, host: &str, method: &'static str, payload: Value, value: Value) {
        let key = Key { host: host.to_owned(), method, payload: payload.to_string() };
        let answer = Some(Rc::new(Ok(value)));
        self.all.borrow_mut().insert(key, Read { payload, answer, asked: Some(0), ..Read::default() });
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

    /// Has what `methods` answered asked for again: something changed it. What is shown stays until then.
    pub fn reread(&self, methods: &[&str]) {
        for (key, read) in self.reads.all.borrow_mut().iter_mut() {
            read.stale |= methods.contains(&key.method);
        }
        (self.wake())();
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
                // A refusal doesn't take away what is known.
                let keeps = answer.is_err() && read.answer.as_ref().is_some_and(|had| had.is_ok());
                if !keeps && read.answer.as_deref() != Some(&answer) {
                    read.answer = Some(Rc::new(answer));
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

//! The Chrome DevTools Protocol: commands and their answers, and the events in between, over whatever carries them.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, timeout, timeout_at};

use crate::platform::json;
use crate::platform::lock::held;
use crate::platform::text::secs;

/// What a command came to, or why it didn't.
pub type Done<T = Value> = Result<T, String>;

#[derive(Debug)]
pub struct Event {
    pub method: String,
    pub params: Value,
    pub session: Option<String>,
}

struct Inner {
    write: mpsc::UnboundedSender<String>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Done>>>,
    next: AtomicU64,
    watchers: Mutex<Vec<mpsc::UnboundedSender<Arc<Event>>>>,
    /// Why it closed, once it has.
    closed: watch::Sender<Option<String>>,
}
#[derive(Clone)]
pub struct Cdp(Arc<Inner>);

impl Cdp {
    /// One whose commands go to `write`; `receive` takes what comes back.
    pub fn new(write: mpsc::UnboundedSender<String>) -> Self {
        let closed = watch::Sender::new(None);
        Self(Arc::new(Inner { write, pending: Mutex::default(), next: AtomicU64::new(1), watchers: Mutex::default(), closed }))
    }

    pub fn receive(&self, text: &str) {
        let Ok(mut message) = json::from_str::<Value>(text) else { return };
        let Some(id) = message["id"].as_u64() else {
            let Some(method) = message["method"].as_str().map(str::to_owned) else { return };
            let session = message["sessionId"].as_str().map(str::to_owned);
            let event = Arc::new(Event { method, params: message["params"].take(), session });
            held(&self.0.watchers).retain(|to| to.send(event.clone()).is_ok());
            return;
        };
        let Some(waiting) = held(&self.0.pending).remove(&id) else { return };
        let done = match &message["error"] {
            Value::Object(e) => Err(e.get("message").and_then(Value::as_str).unwrap_or("the browser refused the command").to_owned()),
            _ => Ok(message["result"].take()),
        };
        let _ = waiting.send(done);
    }

    pub fn close(&self, why: &str) {
        let is_first = self.0.closed.send_if_modified(|was| was.is_none() && was.insert(why.to_owned()) == why);
        if is_first {
            for (_, waiting) in held(&self.0.pending).drain() {
                let _ = waiting.send(Err(why.to_owned()));
            }
            held(&self.0.watchers).clear();
        }
    }
    pub fn why_closed(&self) -> Option<String> {
        self.0.closed.borrow().clone()
    }
    pub async fn closed(&self) {
        let _ = self.0.closed.subscribe().wait_for(Option::is_some).await;
    }

    fn write(&self, id: u64, method: &str, params: &Value, session: Option<&str>) {
        let mut message = json!({"id": id, "method": method, "params": params});
        if let Some(session) = session {
            message["sessionId"] = session.into();
        }
        let _ = self.0.write.send(message.to_string());
    }
    pub async fn send(&self, method: &str, params: Value, session: Option<&str>, limit: Duration) -> Done {
        let id = self.0.next.fetch_add(1, Ordering::Relaxed);
        let (done, answer) = oneshot::channel();
        held(&self.0.pending).insert(id, done);
        // Looked at once it waits, as what waits then is told of the close.
        if let Some(why) = self.why_closed() {
            held(&self.0.pending).remove(&id);
            return Err(why);
        }
        self.write(id, method, &params, session);
        match timeout(limit, answer).await {
            Ok(done) => done.unwrap_or_else(|_| Err("the browser closed".into())),
            Err(_) => {
                held(&self.0.pending).remove(&id);
                Err(format!("the browser didn't answer {method} within {}s", limit.as_secs()))
            }
        }
    }
    /// Gives a command whose answer nobody waits for.
    pub fn tell(&self, method: &str, params: &Value, session: Option<&str>) {
        self.write(self.0.next.fetch_add(1, Ordering::Relaxed), method, params, session);
    }
    /// What happens from now on.
    pub fn events(&self) -> mpsc::UnboundedReceiver<Arc<Event>> {
        let (to, events) = mpsc::unbounded_channel();
        if self.why_closed().is_none() {
            held(&self.0.watchers).push(to);
        }
        events
    }
}

/// A page of a browser's: one of its sessions, or all there is.
#[derive(Clone)]
pub struct Page {
    pub cdp: Cdp,
    pub session: Option<String>,
}
impl Page {
    pub async fn send(&self, method: &str, params: Value) -> Done {
        self.send_within(method, params, secs(30)).await
    }
    pub async fn send_within(&self, method: &str, params: Value, limit: Duration) -> Done {
        self.cdp.send(method, params, self.session.as_deref(), limit).await
    }
    pub fn tell(&self, method: &str, params: &Value) {
        self.cdp.tell(method, params, self.session.as_deref());
    }
    pub fn events(&self) -> Events {
        Events { all: self.cdp.events(), session: self.session.clone() }
    }
}

pub struct Events {
    all: mpsc::UnboundedReceiver<Arc<Event>>,
    session: Option<String>,
}
impl Events {
    /// The page's next one; none once the browser has closed.
    pub async fn next(&mut self) -> Option<Arc<Event>> {
        loop {
            let event = self.all.recv().await?;
            if event.session == self.session {
                return Some(event);
            }
        }
    }
    /// The next one like that, if it comes in time.
    pub async fn find(&mut self, like: impl Fn(&Event) -> bool, limit: Duration) -> Option<Arc<Event>> {
        let until = Instant::now() + limit;
        loop {
            let event = timeout_at(until, self.next()).await.ok()??;
            if like(&event) {
                return Some(event);
            }
        }
    }
}

pub fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

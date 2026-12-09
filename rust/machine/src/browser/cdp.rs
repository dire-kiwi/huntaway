//! The Chrome DevTools Protocol over any carrier of whole JSON messages (apps/server/src/browser/cdp.ts): Chrome's own
//! pipe ([`super::chrome`]), or the desktop app's relay of its browser pane's <webview> (`Browsers`' desktop role).
//! Commands are `{id, method, params, sessionId?}`; answers `{id, result}` or `{id, error}`; events
//! `{method, params, sessionId?}`. The connection is gone once its messages end (or it is closed): whatever still waits
//! then fails, and every subscription ends.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use huntaway_protocol::json_text;
use serde_json::{Map, Value};
use tokio::sync::{mpsc, oneshot, watch};

use super::BrowserError;

/// How long a command waits for its answer unless it says otherwise.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// An event, with the session it came from (none for the browser itself, or a page reached directly).
#[derive(Debug, Clone, PartialEq)]
pub struct CdpEvent {
    pub method: String,
    pub params: Map<String, Value>,
    pub session_id: Option<String>,
}

/// A command's answer.
pub type CdpResult = Map<String, Value>;

/// Events from now on, until the connection is gone (then `recv` gives None).
pub type Subscription = mpsc::UnboundedReceiver<Arc<CdpEvent>>;

type Pending = HashMap<i64, oneshot::Sender<Result<CdpResult, BrowserError>>>;

struct Inner {
    write: mpsc::UnboundedSender<String>,
    pending: Mutex<Pending>,
    next_id: AtomicI64,
    /// Why it is gone, once it is.
    status: watch::Sender<Option<String>>,
    subscribers: Mutex<Vec<mpsc::UnboundedSender<Arc<CdpEvent>>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A CDP connection. Cheap to clone: every clone is the same connection.
#[derive(Clone)]
pub struct Cdp {
    inner: Arc<Inner>,
}

/// A string field of a record, or "".
pub fn str_of<'a>(r: &'a Map<String, Value>, key: &str) -> &'a str {
    r.get(key).and_then(Value::as_str).unwrap_or("")
}

/// A finite number field of a record, or `fallback`.
pub fn num_of(r: Option<&Map<String, Value>>, key: &str, fallback: f64) -> f64 {
    r.and_then(|r| r.get(key))
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .unwrap_or(fallback)
}

/// A record field of a record.
pub fn record<'a>(r: &'a Map<String, Value>, key: &str) -> Option<&'a Map<String, Value>> {
    r.get(key).and_then(Value::as_object)
}

impl Cdp {
    /// A connection that sends each message on `write` and reads `messages` (one JSON message each) until they end,
    /// when it is gone with `ended`'s reason.
    pub fn new(
        write: mpsc::UnboundedSender<String>,
        mut messages: mpsc::UnboundedReceiver<String>,
        ended: BoxFuture<'static, String>,
    ) -> Cdp {
        let cdp = Cdp {
            inner: Arc::new(Inner {
                write,
                pending: Mutex::default(),
                next_id: AtomicI64::new(1),
                status: watch::channel(None).0,
                subscribers: Mutex::default(),
            }),
        };
        let me = cdp.clone();
        tokio::spawn(async move {
            let mut status = me.inner.status.subscribe();
            loop {
                tokio::select! {
                    m = messages.recv() => match m {
                        Some(text) => me.on_message(&text),
                        None => break,
                    },
                    // Closed by its owner: nothing more is read.
                    _ = async { let _ = status.wait_for(Option::is_some).await; } => return,
                }
            }
            let why = ended.await;
            me.close(&why);
        });
        cdp
    }

    /// A connection that was never there: every command fails with `why`.
    pub fn gone(why: &str) -> Cdp {
        let (write, _) = mpsc::unbounded_channel();
        let cdp = Cdp {
            inner: Arc::new(Inner {
                write,
                pending: Mutex::default(),
                next_id: AtomicI64::new(1),
                status: watch::channel(None).0,
                subscribers: Mutex::default(),
            }),
        };
        cdp.close(why);
        cdp
    }

    fn on_message(&self, text: &str) {
        // As JSON.parse: a page's text cut inside an emoji has half of it (`"\ud83d"`), which strict JSON refuses.
        let v = match json_text::from_str::<Value>(text) {
            Ok(Value::Object(v)) => v,
            Ok(_) => return,
            Err(e) => {
                tracing::warn!(
                    module = "browser",
                    "a message of the browser's doesn't read: {e}"
                );
                let waiting =
                    json_text::answer_id(text).and_then(|id| lock(&self.inner.pending).remove(&id));
                if let Some(w) = waiting {
                    let _ = w.send(Err(BrowserError::Cdp(format!(
                        "the browser's answer can't be read: {e}"
                    ))));
                }
                return;
            }
        };
        let session_id = v
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let Some(id) = v.get("id").and_then(Value::as_f64) else {
            if let Some(method) = v.get("method").and_then(Value::as_str) {
                let params = match v.get("params") {
                    Some(Value::Object(p)) => p.clone(),
                    _ => Map::new(),
                };
                let event = Arc::new(CdpEvent {
                    method: method.to_owned(),
                    params,
                    session_id,
                });
                lock(&self.inner.subscribers).retain(|s| s.send(event.clone()).is_ok());
            }
            return;
        };
        let Some(waiting) = lock(&self.inner.pending).remove(&(id as i64)) else {
            return;
        };
        let answer = match v.get("error") {
            Some(Value::Object(e)) => {
                let message = str_of(e, "message");
                Err(BrowserError::Cdp(if message.is_empty() {
                    "the browser refused the command".into()
                } else {
                    message.to_owned()
                }))
            }
            _ => Ok(match v.get("result") {
                Some(Value::Object(r)) => r.clone(),
                _ => Map::new(),
            }),
        };
        let _ = waiting.send(answer);
    }

    /// The connection is gone (once): what waits fails with `why`, subscriptions end.
    pub fn close(&self, why: &str) {
        let first = self.inner.status.send_if_modified(|s| {
            if s.is_some() {
                return false;
            }
            *s = Some(why.to_owned());
            true
        });
        if !first {
            return;
        }
        let pending: Pending = std::mem::take(&mut *lock(&self.inner.pending));
        for (_, p) in pending {
            let _ = p.send(Err(BrowserError::Cdp(why.to_owned())));
        }
        lock(&self.inner.subscribers).clear();
    }

    /// Why it is gone, once it is; None before.
    pub fn status(&self) -> Option<String> {
        self.inner.status.borrow().clone()
    }

    /// Waits until the connection is gone, and says why.
    pub async fn closed(&self) -> String {
        let mut rx = self.inner.status.subscribe();
        match rx.wait_for(Option::is_some).await {
            Ok(why) => why.clone().unwrap_or_default(),
            Err(_) => String::new(),
        }
    }

    /// Its events from now on, until it is gone.
    pub fn subscribe(&self) -> Subscription {
        let (tx, rx) = mpsc::unbounded_channel();
        if self.status().is_none() {
            lock(&self.inner.subscribers).push(tx);
        }
        rx
    }

    /// Send `method` (to `session`'s target, when given) and wait at most `timeout` for its answer.
    pub async fn send(
        &self,
        method: &str,
        params: Value,
        session: Option<&str>,
        timeout: Duration,
    ) -> Result<CdpResult, BrowserError> {
        if let Some(why) = self.status() {
            return Err(BrowserError::Cdp(why));
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (done, answer) = oneshot::channel();
        lock(&self.inner.pending).insert(id, done);
        let params = if params.is_object() {
            params
        } else {
            Value::Object(Map::new())
        };
        let mut message = Map::new();
        message.insert("id".into(), id.into());
        message.insert("method".into(), method.into());
        message.insert("params".into(), params);
        if let Some(s) = session {
            message.insert("sessionId".into(), s.into());
        }
        let text = Value::Object(message).to_string();
        if self.inner.write.send(text).is_err() {
            lock(&self.inner.pending).remove(&id);
            return Err(BrowserError::Cdp(
                self.status().unwrap_or_else(|| "the browser closed".into()),
            ));
        }
        match tokio::time::timeout(timeout, answer).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(BrowserError::Cdp(
                self.status().unwrap_or_else(|| "the browser closed".into()),
            )),
            Err(_) => {
                lock(&self.inner.pending).remove(&id);
                Err(BrowserError::Cdp(format!(
                    "the browser didn't answer {method} within {}s",
                    timeout.as_secs_f64().round() as i64
                )))
            }
        }
    }
}

/// One page of a connection: its session's commands and events (`session` None for a page reached directly).
#[derive(Clone)]
pub struct CdpPage {
    pub cdp: Cdp,
    pub session: Option<String>,
}

impl CdpPage {
    pub fn of(cdp: &Cdp, session: Option<String>) -> CdpPage {
        CdpPage {
            cdp: cdp.clone(),
            session,
        }
    }

    /// `method` on the page, within [`SEND_TIMEOUT`].
    pub async fn send(&self, method: &str, params: Value) -> Result<CdpResult, BrowserError> {
        self.send_within(method, params, SEND_TIMEOUT).await
    }

    pub async fn send_within(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<CdpResult, BrowserError> {
        self.cdp
            .send(method, params, self.session.as_deref(), timeout)
            .await
    }

    pub fn subscribe(&self) -> Subscription {
        self.cdp.subscribe()
    }

    /// The page's next event `matches` picks from `sub`, within `timeout`; None when it doesn't come.
    pub async fn next_event(
        &self,
        sub: &mut Subscription,
        matches: impl Fn(&CdpEvent) -> bool,
        timeout: Duration,
    ) -> Option<Arc<CdpEvent>> {
        tokio::time::timeout(timeout, async {
            while let Some(e) = sub.recv().await {
                if e.session_id == self.session && matches(&e) {
                    return Some(e);
                }
            }
            // Gone: nothing more comes; the wait runs out as the TS's does.
            std::future::pending::<Option<Arc<CdpEvent>>>().await
        })
        .await
        .ok()
        .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pair() -> (
        Cdp,
        mpsc::UnboundedReceiver<String>,
        mpsc::UnboundedSender<String>,
    ) {
        let (write, sent) = mpsc::unbounded_channel();
        let (answer, messages) = mpsc::unbounded_channel();
        let cdp = Cdp::new(write, messages, Box::pin(async { "the test ended".into() }));
        (cdp, sent, answer)
    }

    #[tokio::test(start_paused = true)]
    async fn text_cut_inside_an_emoji_still_answers_and_still_is_an_event() {
        let (cdp, mut sent, answer) = pair();
        let mut events = cdp.subscribe();
        let ask = || {
            let cdp = cdp.clone();
            tokio::spawn(async move { cdp.send("A.b", json!({}), None, SEND_TIMEOUT).await })
        };
        let asking = ask();
        sent.recv().await.unwrap();
        answer
            .send(r#"{"method":"Page.titled","params":{"title":"cut \ud83d"}}"#.into())
            .unwrap();
        answer
            .send(r#"{"id":1,"result":{"value":"cut \ud83d"}}"#.into())
            .unwrap();
        let got = asking.await.unwrap().unwrap();
        assert_eq!(got["value"], "cut \u{fffd}");
        assert_eq!(events.recv().await.unwrap().params["title"], "cut \u{fffd}");

        // One deeper than is read fails its command then, not at its timeout.
        let asking = ask();
        sent.recv().await.unwrap();
        let deep = format!("{}{}", "[".repeat(5000), "]".repeat(5000));
        answer
            .send(format!(r#"{{"id":2,"result":{{"value":{deep}}}}}"#))
            .unwrap();
        let why = asking.await.unwrap().unwrap_err().reason();
        assert!(why.contains("can't be read"), "{why}");
    }

    #[tokio::test]
    async fn commands_get_their_answers_and_events_go_to_subscribers() {
        let (cdp, mut sent, answer) = pair();
        let mut events = cdp.subscribe();
        let asking = {
            let cdp = cdp.clone();
            tokio::spawn(async move {
                cdp.send("A.b", json!({"x": 1}), Some("S"), SEND_TIMEOUT)
                    .await
            })
        };
        let command: Value = serde_json::from_str(&sent.recv().await.unwrap()).unwrap();
        assert_eq!(
            command,
            json!({"id": 1, "method": "A.b", "params": {"x": 1}, "sessionId": "S"})
        );
        answer
            .send(r#"{"method":"E.f","params":{"y":2},"sessionId":"S"}"#.into())
            .unwrap();
        answer
            .send(r#"{"id":1,"result":{"ok":true}}"#.into())
            .unwrap();
        assert_eq!(
            Value::Object(asking.await.unwrap().unwrap()),
            json!({"ok": true})
        );
        let e = events.recv().await.unwrap();
        assert_eq!(
            (e.method.as_str(), e.session_id.as_deref()),
            ("E.f", Some("S"))
        );
        // A refusal says why; once the messages end, what waits fails with the carrier's reason.
        let refused = {
            let cdp = cdp.clone();
            tokio::spawn(async move { cdp.send("A.c", json!({}), None, SEND_TIMEOUT).await })
        };
        sent.recv().await.unwrap();
        answer
            .send(r#"{"id":2,"error":{"message":"nope"}}"#.into())
            .unwrap();
        assert_eq!(
            refused.await.unwrap().unwrap_err(),
            BrowserError::Cdp("nope".into())
        );
        let waiting = {
            let cdp = cdp.clone();
            tokio::spawn(async move { cdp.send("A.d", json!({}), None, SEND_TIMEOUT).await })
        };
        sent.recv().await.unwrap();
        drop(answer);
        assert_eq!(cdp.closed().await, "the test ended");
        assert_eq!(
            waiting.await.unwrap().unwrap_err(),
            BrowserError::Cdp("the test ended".into())
        );
        assert!(events.recv().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_command_not_answered_in_time_says_so() {
        let (cdp, _sent, _answer) = pair();
        let e = cdp
            .send("Page.navigate", json!({}), None, Duration::from_secs(15))
            .await
            .unwrap_err();
        assert_eq!(
            e,
            BrowserError::Cdp("the browser didn't answer Page.navigate within 15s".into())
        );
    }
}

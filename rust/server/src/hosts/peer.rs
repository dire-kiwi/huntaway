//! Calling another host: the client's side of the RPC, over a websocket either host opened.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::Message;
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::AbortHandle;

use crate::error::{Error, Res, defect};
use crate::platform::lock::held;
use crate::platform::ws::End;

/// How often it is asked whether it is still there, and after how long without a word it isn't.
pub const PING: Duration = Duration::from_secs(20);
const SILENCE: Duration = Duration::from_secs(60);

enum Said {
    Chunk(Vec<Value>),
    End(Res<Value>),
}
enum Waiting {
    One(oneshot::Sender<Res<Value>>),
    Stream(mpsc::UnboundedSender<Said>),
}
/// What was asked and isn't answered yet; none once the connection is gone.
type Asked = Arc<Mutex<Option<HashMap<u64, Waiting>>>>;

struct Inner {
    out: mpsc::UnboundedSender<String>,
    asked: Asked,
    next: AtomicU64,
    gone: watch::Receiver<bool>,
    headers: Value,
    stop: Arc<Notify>,
    work: AbortHandle,
}
impl Drop for Inner {
    fn drop(&mut self) {
        self.work.abort();
    }
}

#[derive(Clone)]
pub struct Peer(Arc<Inner>);

/// What a call fails with when its connection did.
pub fn lost() -> Error {
    Error::Tagged(json!({"_tag": "RpcClientError", "message": "the connection to it was lost"}))
}
/// The name of what a call failed with.
pub fn tag(e: &Error) -> String {
    e.wire().and_then(|w| w["_tag"].as_str().map(str::to_owned)).unwrap_or_else(|| "Defect".into())
}

fn done(exit: &mut Value) -> Res<Value> {
    if exit["_tag"] == "Success" {
        return Ok(exit["value"].take());
    }
    let cause = &exit["cause"];
    let of = |tag: &str| cause.as_array().into_iter().flatten().find(|c| c["_tag"] == tag);
    if let Some(fail) = of("Fail") {
        return Err(Error::from_wire(&fail["error"]));
    }
    match of("Die") {
        Some(die) => Err(defect(die["defect"].as_str().map_or_else(|| die["defect"].to_string(), str::to_owned))),
        None => Err(Error::Interrupted),
    }
}

/// One call of a host that there is no connection to.
pub async fn ask(http: &reqwest::Client, url: &str, token: &str, name: &str, payload: impl Serialize) -> Res<Value> {
    let request = json!({"_tag": "Request", "id": "1", "tag": name, "payload": serde_json::to_value(payload)?, "headers": []});
    let failed = |e: reqwest::Error| Error::Tagged(json!({"_tag": "RpcClientError", "message": crate::error::request(&e)}));
    let answer = http.post(format!("{url}/api/rpc")).bearer_auth(token).body(format!("{request}\n")).send().await.map_err(failed)?;
    let status = answer.status();
    let said = answer.text().await.map_err(failed)?;
    let exit = said.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|l| l["_tag"] == "Exit");
    let no = || Error::Tagged(json!({"_tag": "RpcClientError", "message": format!("it isn't a Huntaway host (HTTP {})", status.as_u16())}));
    done(&mut exit.ok_or_else(no)?["exit"])
}

/// Hands on what a line says; whether the connection is still any good.
fn heard(asked: &Asked, line: &str) -> bool {
    let Ok(mut said) = serde_json::from_str::<Value>(line) else { return false };
    let id = said["requestId"].as_str().map_or_else(|| said["requestId"].as_u64(), |id| id.parse().ok());
    let mut asked = held(asked);
    let Some(all) = asked.as_mut() else { return false };
    match (said["_tag"].as_str().unwrap_or_default(), id) {
        ("Chunk", Some(id)) => {
            if let (Some(Waiting::Stream(to)), Value::Array(values)) = (all.get(&id), said["values"].take()) {
                let _ = to.send(Said::Chunk(values));
            }
        }
        ("Exit", Some(id)) => match all.remove(&id) {
            Some(Waiting::One(to)) => drop(to.send(done(&mut said["exit"]))),
            Some(Waiting::Stream(to)) => drop(to.send(Said::End(done(&mut said["exit"])))),
            None => {}
        },
        ("Defect" | "ClientProtocolError", _) => return false,
        _ => {}
    }
    true
}

async fn talk(end: End, asked: &Asked, mut lines: mpsc::UnboundedReceiver<String>) {
    let End { mut to, mut from } = end;
    let writing = async {
        let mut pings = tokio::time::interval_at(tokio::time::Instant::now() + PING, PING);
        loop {
            let line = tokio::select! {
                line = lines.recv() => line,
                _ = pings.tick() => Some("{\"_tag\":\"Ping\"}\n".into()),
            };
            let Some(line) = line else { return };
            if to.send(Message::Text(line.into())).await.is_err() {
                return;
            }
        }
    };
    let reading = async {
        // The start of a line whose end hasn't come yet.
        let mut rest = String::new();
        while let Ok(Some(message)) = tokio::time::timeout(SILENCE, from.next()).await {
            let mut looked = rest.len();
            match message {
                Message::Text(text) => rest.push_str(&text),
                Message::Binary(bytes) => rest.push_str(&String::from_utf8_lossy(&bytes)),
                Message::Close(_) => return,
                Message::Ping(_) | Message::Pong(_) => continue,
            }
            while let Some(at) = rest[looked..].find('\n') {
                let line: String = rest.drain(..=looked + at).collect();
                looked = 0;
                if !line.trim().is_empty() && !heard(asked, line.trim()) {
                    return;
                }
            }
        }
    };
    tokio::select! {
        () = writing => {}
        () = reading => {}
    }
}

impl Peer {
    /// Speaks over this connection, each call with this token when there is one.
    pub fn over(end: End, token: Option<&str>) -> Self {
        let (out, lines) = mpsc::unbounded_channel();
        let (told, gone) = watch::channel(false);
        let asked: Asked = Arc::new(Mutex::new(Some(HashMap::new())));
        let its = asked.clone();
        let stop = Arc::new(Notify::new());
        let stopped = stop.clone();
        let work = tokio::spawn(async move {
            tokio::select! {
                () = talk(end, &its, lines) => {}
                () = stopped.notified() => {}
            }
            // What waits for an answer learns that none comes.
            drop(held(&its).take());
            let _ = told.send(true);
        });
        let headers = token.map_or_else(|| json!([]), |token| json!([["authorization", format!("Bearer {token}")]]));
        Self(Arc::new(Inner { out, asked, next: AtomicU64::new(1), gone, headers, stop, work: work.abort_handle() }))
    }

    /// Ends the connection.
    pub fn close(&self) {
        self.0.stop.notify_one();
    }
    pub fn is_gone(&self) -> bool {
        *self.0.gone.borrow()
    }
    /// Until the connection is lost.
    pub async fn gone(&self) {
        let _ = self.0.gone.clone().wait_for(|gone| *gone).await;
    }

    fn ask(&self, name: &str, payload: &impl Serialize, waiting: Waiting) -> Res<Asking> {
        let id = self.0.next.fetch_add(1, Ordering::Relaxed);
        held(&self.0.asked).as_mut().ok_or_else(lost)?.insert(id, waiting);
        let mut request = json!({"_tag": "Request", "id": id.to_string(), "tag": name, "headers": self.0.headers});
        // One without a payload has none, rather than null.
        let payload = serde_json::to_value(payload)?;
        if !payload.is_null() {
            request["payload"] = payload;
        }
        let _ = self.0.out.send(format!("{request}\n"));
        Ok(Asking { peer: self.clone(), id })
    }

    pub async fn call<T: DeserializeOwned>(&self, name: &str, payload: impl Serialize) -> Res<T> {
        let (sender, receiver) = oneshot::channel();
        let _asking = self.ask(name, &payload, Waiting::One(sender))?;
        let answer = receiver.await.map_err(|_| lost())??;
        serde_json::from_value(answer).map_err(|e| defect(format!("can't read its answer to {name}: {e}")))
    }

    pub fn stream(&self, name: &str, payload: impl Serialize) -> Res<Values> {
        let (sender, said) = mpsc::unbounded_channel();
        let asking = self.ask(name, &payload, Waiting::Stream(sender))?;
        Ok(Values { asking, said, here: vec![].into_iter() })
    }
}

/// A call on its way, which is taken back when nobody waits for it any more.
struct Asking {
    peer: Peer,
    id: u64,
}
impl Drop for Asking {
    fn drop(&mut self) {
        let was = held(&self.peer.0.asked).as_mut().and_then(|all| all.remove(&self.id));
        if was.is_some() {
            let _ = self.peer.0.out.send(format!("{}\n", json!({"_tag": "Interrupt", "requestId": self.id.to_string()})));
        }
    }
}

/// What a stream says, as it is taken.
pub struct Values {
    asking: Asking,
    said: mpsc::UnboundedReceiver<Said>,
    here: std::vec::IntoIter<Value>,
}
impl Values {
    /// The next value; none once it is over.
    pub async fn next<T: DeserializeOwned>(&mut self) -> Res<Option<T>> {
        loop {
            if let Some(value) = self.here.next() {
                return Ok(Some(serde_json::from_value(value)?));
            }
            match self.said.recv().await {
                Some(Said::Chunk(values)) => {
                    let _ = self.asking.peer.0.out.send(format!("{}\n", json!({"_tag": "Ack", "requestId": self.asking.id.to_string()})));
                    self.here = values.into_iter();
                }
                Some(Said::End(done)) => return done.map(|_| None),
                None => return Err(lost()),
            }
        }
    }
}

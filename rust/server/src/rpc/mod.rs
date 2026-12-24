//! The RPC the clients speak (docs/plan/05-protocol.md): Effect's RPC protocol, a JSON message a line. Over a websocket
//! (`GET /api/rpc`) a stream waits for its reader to take each chunk; over HTTP (`POST /api/rpc`) it doesn't.

mod calls;
mod git;
mod host;
mod hosts;
pub mod session;
mod threads;

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use futures_util::{FutureExt, Stream, StreamExt};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio::task::AbortHandle;

pub use session::{Headers, Session};

use crate::app::App;
use crate::contract;
use crate::error::{Error, Res, defect};
use crate::platform::json;
use crate::platform::lines::Lines;
use crate::{error, warn};

/// The longest message either side sends.
pub const MAX_MESSAGE: usize = 16 * 1024 * 1024;
/// How many values one chunk of a stream has at most.
const CHUNK: usize = 256;
/// How many lines a client has read before others have their turn.
const TURN: usize = 128;

pub type Values = Pin<Box<dyn Stream<Item = Res<Value>> + Send>>;

pub enum Answer {
    One(Value),
    Stream(Values),
}

pub fn one(value: &impl Serialize) -> Res<Answer> {
    Ok(Answer::One(serde_json::to_value(value)?))
}

pub fn arg<T: DeserializeOwned>(payload: Value) -> Res<T> {
    serde_json::from_value(payload).map_err(|e| defect(format!("can't read the payload: {e}")))
}

/// A stream of what `work` sends, for as long as someone takes it.
pub fn stream<F>(work: impl FnOnce(mpsc::Sender<Res<Value>>) -> F) -> Answer
where
    F: Future<Output = ()> + Send + 'static,
{
    let (sender, receiver) = mpsc::channel(CHUNK);
    let task = tokio::spawn(work(sender));
    Answer::Stream(Box::pin(Ended { values: tokio_stream::wrappers::ReceiverStream::new(receiver), task: task.abort_handle() }))
}

struct Ended {
    values: tokio_stream::wrappers::ReceiverStream<Res<Value>>,
    task: AbortHandle,
}
impl Stream for Ended {
    type Item = Res<Value>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<Self::Item>> {
        self.values.poll_next_unpin(cx)
    }
}
impl Drop for Ended {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Calls a method for a session that may: what it takes is checked against the contract first.
pub async fn call(app: &App, session: &Session, headers: &Headers, name: &str, payload: Value) -> Res<Answer> {
    let Some(method) = contract::method(name) else { return Err(defect(format!("Unknown request tag: {name}"))) };
    if let Some(scope) = &method.scope
        && !session.may(scope)
    {
        return Err(Error::Forbidden { scope: scope.clone() });
    }
    method.payload.check(&payload).map_err(|why| defect(format!("{name} doesn't take that: {why}")))?;
    calls::call(app, session, headers, name, payload).await
}

/// The same, with who calls it from its headers. A method anyone may call needs none.
pub async fn call_with(app: &App, headers: &Headers, name: &str, payload: Value) -> Res<Answer> {
    let open = contract::method(name).is_some_and(|m| m.scope.is_none());
    let session = if open { Session::nobody() } else { session::of(app, headers)? };
    let answer = call(app, &session, headers, name, payload).await?;
    match (session.device_id, answer) {
        (Some(device), Answer::Stream(values)) => Ok(Answer::Stream(until_unpaired(app.clone(), device, values))),
        (_, answer) => Ok(answer),
    }
}

/// A device's stream, which ends when it is unpaired.
fn until_unpaired(app: App, device: String, values: Values) -> Values {
    let gone = Box::pin(async move { crate::hosts::devices::gone(&app, &device).await });
    Box::pin(futures_util::stream::unfold(Some((values, gone)), |on| async move {
        let (mut values, mut gone) = on?;
        tokio::select! {
            biased;
            () = &mut gone => Some((Err(Error::Unauthorized), None)),
            value = values.next() => value.map(|v| (v, Some((values, gone)))),
        }
    }))
}

fn exit(id: &Value, done: Res<Value>) -> Value {
    let exit = match done {
        Ok(value) => json!({"_tag": "Success", "value": value}),
        Err(Error::Interrupted) => json!({"_tag": "Failure", "cause": [{"_tag": "Interrupt"}]}),
        Err(e) => match e.wire() {
            Some(error) => json!({"_tag": "Failure", "cause": [{"_tag": "Fail", "error": error}]}),
            None => json!({"_tag": "Failure", "cause": [{"_tag": "Die", "defect": e.text()}]}),
        },
    };
    json!({"_tag": "Exit", "requestId": id, "exit": exit})
}

struct Request {
    /// How many more chunks its reader is ready for.
    ready: Arc<Semaphore>,
    task: Option<AbortHandle>,
}

/// One client's calls: what it sends comes in by `take`, what it is answered goes to `out`.
pub struct Client {
    app: App,
    headers: Headers,
    out: mpsc::Sender<String>,
    /// Whether it says when it has taken a chunk.
    acks: bool,
    requests: Arc<Mutex<HashMap<String, Request>>>,
    /// Told whenever one of them ends.
    ended: Arc<Notify>,
    lines: Lines,
}

impl Client {
    pub fn new(app: App, headers: Headers, out: mpsc::Sender<String>, acks: bool) -> Self {
        Self { app, headers, out, acks, requests: Arc::default(), ended: Arc::default(), lines: Lines::default() }
    }

    async fn say(&self, message: &Value) {
        let _ = self.out.send(format!("{message}\n")).await;
    }

    /// Takes what came in, which may be several messages or part of one. Who sent it may not even be known yet, so a lot
    /// of it lets others work in between, and none of it is for anyone once nobody reads the answers.
    pub async fn take(&mut self, piece: &[u8]) {
        let mut lines = std::mem::take(&mut self.lines);
        lines.add(piece);
        let mut taken = 0;
        while let Some(line) = lines.next() {
            self.message(line).await;
            taken += 1;
            if taken % TURN == 0 {
                if self.out.is_closed() {
                    return;
                }
                tokio::task::yield_now().await;
            }
        }
        self.lines = lines;
        if self.lines.waiting() > MAX_MESSAGE {
            self.lines = Lines::default();
            self.say(&json!({"_tag": "Defect", "defect": "the message is too long"})).await;
        }
    }

    /// Takes a last line that has no end.
    pub async fn finish(&mut self) {
        let line = self.lines.rest();
        self.message(&line).await;
    }

    async fn message(&self, line: &[u8]) {
        if line.trim_ascii().is_empty() {
            return;
        }
        let Ok(message) = json::from_slice::<Value>(line) else {
            return self.say(&json!({"_tag": "Defect", "defect": "that isn't JSON"})).await;
        };
        let key = |id: &Value| id.as_str().map_or_else(|| id.to_string(), str::to_owned);
        match message["_tag"].as_str().unwrap_or_default() {
            "Request" => self.request(message),
            "Ack" => {
                if let Some(request) = self.requests().get(&key(&message["requestId"])) {
                    request.ready.add_permits(1);
                }
            }
            "Interrupt" => {
                // Only a stream is stopped: work that has begun ends as it would, and its answer goes nowhere.
                let stopped = self.requests().remove(&key(&message["requestId"])).and_then(|r| r.task);
                if let Some(task) = stopped {
                    task.abort();
                    self.say(&exit(&message["requestId"], Err(Error::Interrupted))).await;
                }
            }
            "Ping" => self.say(&json!({"_tag": "Pong"})).await,
            "Eof" => {}
            other => self.say(&json!({"_tag": "Defect", "defect": format!("Unknown request tag: {other}")})).await,
        }
    }

    fn requests(&self) -> std::sync::MutexGuard<'_, HashMap<String, Request>> {
        self.requests.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn request(&self, mut message: Value) {
        let id = message["id"].take();
        let key = id.as_str().map_or_else(|| id.to_string(), str::to_owned);
        let name = message["tag"].as_str().unwrap_or_default().to_owned();
        let payload = message["payload"].take();
        let mut headers = self.headers.clone();
        headers.add(&message["headers"]);
        let streams = contract::method(&name).is_some_and(|m| m.streams);
        let ready = Arc::new(Semaphore::new(0));
        let (app, out, acks, requests, ended) = (self.app.clone(), self.out.clone(), self.acks, self.requests.clone(), self.ended.clone());
        let work = {
            let (ready, key) = (ready.clone(), key.clone());
            async move {
                let done = std::panic::AssertUnwindSafe(answer(&app, &headers, &name, payload, &id, &out, acks.then_some(&ready))).catch_unwind().await;
                let done = done.unwrap_or_else(|_| Err(defect(format!("{name} failed"))));
                if let Err(Error::Defect(why)) = &done {
                    error!("rpc", "{name}: {why}");
                }
                let known = requests.lock().unwrap_or_else(PoisonError::into_inner).remove(&key).is_some();
                if known {
                    let _ = out.send(format!("{}\n", exit(&id, done))).await;
                }
                ended.notify_waiters();
            }
        };
        // Held while it starts, so that it is known before it can end.
        let mut requests = self.requests();
        if requests.contains_key(&key) {
            warn!("rpc", "request {key} is here already");
            return;
        }
        let task = tokio::spawn(work).abort_handle();
        requests.insert(key, Request { ready, task: streams.then_some(task) });
    }

    /// Until everything asked for was answered, or nobody reads the answers any more.
    pub async fn settled(&self) {
        loop {
            let ended = self.ended.notified();
            if self.requests().is_empty() {
                return;
            }
            tokio::select! {
                () = ended => {}
                () = self.out.closed() => return,
            }
        }
    }
}

impl Drop for Client {
    /// Its streams end with it; other work goes on to its end.
    fn drop(&mut self) {
        for (_, request) in self.requests().drain() {
            if let Some(task) = request.task {
                task.abort();
            }
        }
    }
}

async fn answer(
    app: &App,
    headers: &Headers,
    name: &str,
    payload: Value,
    id: &Value,
    out: &mpsc::Sender<String>,
    ready: Option<&Arc<Semaphore>>,
) -> Res<Value> {
    let mut values = match call_with(app, headers, name, payload).await? {
        Answer::One(value) => return Ok(value),
        Answer::Stream(values) => values,
    };
    loop {
        let Some(first) = values.next().await else { return Ok(Value::Null) };
        let mut chunk = vec![first?];
        let mut end = None;
        while chunk.len() < CHUNK {
            match values.next().now_or_never() {
                Some(Some(Ok(value))) => chunk.push(value),
                Some(Some(Err(e))) => {
                    end = Some(Err(e));
                    break;
                }
                Some(None) => {
                    end = Some(Ok(Value::Null));
                    break;
                }
                None => break,
            }
        }
        if out.send(format!("{}\n", json!({"_tag": "Chunk", "requestId": id, "values": chunk}))).await.is_err() {
            return Err(Error::Interrupted);
        }
        if let Some(end) = end {
            return end;
        }
        if let Some(ready) = ready {
            ready.acquire().await.map_err(|_| Error::Interrupted)?.forget();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[tokio::test]
    async fn many_empty_lines_hold_nobody_up() {
        let board = crate::testing::board().await;
        let turns = Arc::new(AtomicUsize::new(0));
        let others = tokio::spawn({
            let turns = turns.clone();
            async move {
                loop {
                    turns.fetch_add(1, Ordering::Relaxed);
                    tokio::task::yield_now().await;
                }
            }
        });
        // Taking a line at a time out of the front of it would take a minute.
        let nothing = vec![b'\n'; 1 << 21];
        let (out, mut answers) = mpsc::channel(8);
        let mut client = Client::new(board.clone(), Headers::default(), out, false);
        client.take(&nothing).await;
        assert!(turns.swap(0, Ordering::Relaxed) > nothing.len() / TURN / 2);
        client.take(b"{\"_tag\":\"Pi").await;
        client.take(b"ng\"}\n{\"_tag\":\"Ping\"}").await;
        client.finish().await;
        for _ in 0..2 {
            assert_eq!(answers.recv().await.as_deref(), Some("{\"_tag\":\"Pong\"}\n"));
        }
        // Nobody reads the answers any more.
        drop(answers);
        client.take(&nothing).await;
        assert!(turns.load(Ordering::Relaxed) < 10);
        others.abort();
    }
}

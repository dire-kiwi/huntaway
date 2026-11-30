//! An Effect RPC client over a websocket (effect 4.1.4's `RpcClient.layerProtocolSocket` with NDJSON, as
//! `LinkConnections.clientOver` makes one): a linked host's RPCs, called by this host. Requests carry `authorization:
//! Bearer <token>` when there is a token; a stream's chunks are acknowledged as they come; a `Ping` goes every 20 s, and
//! a connection silent for 60 s (no frame from the peer, so a proxy's pongs don't count) is dead.
//!
//! A [`PeerClient`] runs over one connection ([`PeerClient::over`]), which ends it, or over a [`Connector`]
//! ([`PeerClient::reopening`]) that opens a new connection whenever a call finds none: the hub's way to a host that
//! dialled in, whose every socket the host opens on request.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use huntaway_protocol::envelope::{Cause, Exit, FromServer, RequestId};
use huntaway_protocol::ndjson::{Parser, RPC_MAX_MESSAGE};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};

use crate::pipe::{End, Frame};

/// The RPC ping's interval, and how long a link may be silent before it counts as dead.
pub const PING: Duration = Duration::from_secs(20);
pub const SILENCE: Duration = Duration::from_secs(60);

/// Why a call gave no value.
#[derive(Debug, Clone, PartialEq)]
pub enum CallError {
    /// One of the method's errors, or the session's: the encoded tagged error (`{"_tag":"LinkRefused",…}`).
    Failed(Value),
    /// A defect.
    Died(Value),
    Interrupted,
    /// No connection, or it went.
    Disconnected(String),
    /// What came isn't what the method answers.
    Decode(String),
}

impl CallError {
    pub fn tag(&self) -> Option<&str> {
        match self {
            CallError::Failed(e) => e.get("_tag").and_then(Value::as_str),
            _ => None,
        }
    }

    fn from_cause(cause: &[Cause]) -> CallError {
        if let Some(error) = cause.iter().find_map(|c| match c {
            Cause::Fail { error } => Some(error.clone()),
            _ => None,
        }) {
            return CallError::Failed(error);
        }
        if let Some(defect) = cause.iter().find_map(|c| match c {
            Cause::Die { defect } => Some(defect.clone()),
            _ => None,
        }) {
            return CallError::Died(defect);
        }
        CallError::Interrupted
    }

    /// The error's text: its `reason` or `message`, else its tag.
    pub fn reason(&self) -> String {
        match self {
            CallError::Failed(e) => e
                .get("reason")
                .or_else(|| e.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| self.tag().map(str::to_owned))
                .unwrap_or_else(|| e.to_string()),
            CallError::Died(d) => d
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| d.to_string()),
            CallError::Interrupted => "interrupted".into(),
            CallError::Disconnected(why) => why.clone(),
            CallError::Decode(why) => why.clone(),
        }
    }
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason())
    }
}

/// What a request is waiting for.
enum Waiting {
    Exit(oneshot::Sender<Result<Value, CallError>>),
    Stream(mpsc::UnboundedSender<Result<Value, CallError>>),
}

struct Conn {
    out: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<i64, Waiting>>>,
    closed: watch::Receiver<bool>,
    stop: Arc<tokio::sync::Notify>,
}

/// A connection nothing holds any more ends: its client went (a link forgotten, a dial-in dropped).
impl Drop for Conn {
    fn drop(&mut self) {
        self.stop.notify_one();
    }
}

impl Conn {
    fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    /// Runs the connection over `end` until it ends: its reader, its writer, the ping.
    fn start(end: End) -> Conn {
        let End { mut tx, mut rx } = end;
        let (out, mut outgoing) = mpsc::unbounded_channel::<String>();
        let pending: Arc<Mutex<HashMap<i64, Waiting>>> = Arc::default();
        let (closed_tx, closed) = watch::channel(false);
        let table = pending.clone();
        let acks = out.clone();
        let stop = Arc::new(tokio::sync::Notify::new());
        let stopped = stop.clone();
        tokio::spawn(async move {
            let mut parser = Parser::new(RPC_MAX_MESSAGE);
            let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING, PING);
            let mut heard = tokio::time::Instant::now();
            let why = loop {
                tokio::select! {
                    _ = stopped.notified() => break "closed by this host".to_owned(),
                    line = outgoing.recv() => match line {
                        Some(line) => if let Err(e) = tx.send(Frame::Text(line)).await { break e },
                        None => break "closed".to_owned(),
                    },
                    frame = rx.next() => {
                        let bytes = match frame {
                            Some(Ok(Frame::Text(t))) => t.into_bytes(),
                            Some(Ok(Frame::Binary(b))) => b,
                            Some(Ok(Frame::Close(code, reason))) => break format!("closed ({code} {reason})"),
                            Some(Err(e)) => break e,
                            None => break "closed".to_owned(),
                        };
                        heard = tokio::time::Instant::now();
                        // Each line converted to a FromServer on a stack grown for a deep one (a host's answer
                        // can nest 1024 levels, as a stored tool input does).
                        let Ok(messages) = parser.decode_as::<FromServer>(&bytes) else { break "a message that isn't NDJSON".to_owned() };
                        for message in messages.into_iter().flatten() {
                            take(&table, &acks, message);
                        }
                    }
                    _ = ping.tick() => {
                        if heard.elapsed() >= SILENCE {
                            break "no answer for a minute".to_owned();
                        }
                        let _ = tx.send(Frame::Text("{\"_tag\":\"Ping\"}\n".to_owned())).await;
                    }
                }
            };
            let _ = tx.close().await;
            let _ = closed_tx.send(true);
            let all: Vec<Waiting> = table
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .drain()
                .map(|(_, w)| w)
                .collect();
            for w in all {
                let e = CallError::Disconnected(why.clone());
                match w {
                    Waiting::Exit(s) => {
                        let _ = s.send(Err(e));
                    }
                    Waiting::Stream(s) => {
                        let _ = s.send(Err(e));
                    }
                }
            }
        });
        Conn {
            out,
            pending,
            closed,
            stop,
        }
    }
}

/// One message from the server, to whoever waits for it.
fn take(
    table: &Mutex<HashMap<i64, Waiting>>,
    acks: &mpsc::UnboundedSender<String>,
    message: FromServer,
) {
    let id_of = |r: &RequestId| match r {
        RequestId::Number(n) => Some(*n),
        RequestId::String(s) => s.parse().ok(),
    };
    match message {
        FromServer::Chunk { request_id, values } => {
            let Some(id) = id_of(&request_id) else { return };
            let table = table.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(Waiting::Stream(s)) = table.get(&id) {
                for v in values {
                    let _ = s.send(Ok(v));
                }
                let _ = acks.send(format!("{{\"_tag\":\"Ack\",\"requestId\":{id}}}\n"));
            }
        }
        FromServer::Exit { request_id, exit } => {
            let Some(id) = id_of(&request_id) else { return };
            let Some(w) = table.lock().unwrap_or_else(|e| e.into_inner()).remove(&id) else {
                return;
            };
            let result = match exit {
                Exit::Success { value } => Ok(value.unwrap_or(Value::Null)),
                Exit::Failure { cause } => Err(CallError::from_cause(&cause)),
            };
            match w {
                Waiting::Exit(s) => {
                    let _ = s.send(result);
                }
                // A stream that ends well just ends; one that fails says why.
                Waiting::Stream(s) => {
                    if let Err(e) = result {
                        let _ = s.send(Err(e));
                    }
                }
            }
        }
        FromServer::Defect { .. } | FromServer::Pong => {}
    }
}

/// Opens a new connection for a [`PeerClient::reopening`].
pub type Connector =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<End, String>> + Send>> + Send + Sync>;

/// A linked host's RPC client.
pub struct PeerClient {
    token: String,
    ids: AtomicI64,
    conn: tokio::sync::Mutex<Option<Conn>>,
    connector: Option<Connector>,
    /// Whether the first connection is still up (`over`'s clients).
    closed: watch::Receiver<bool>,
}

/// A stream's values, until it ends; dropping it interrupts the stream.
pub struct PeerStream {
    rx: mpsc::UnboundedReceiver<Result<Value, CallError>>,
    id: i64,
    out: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<i64, Waiting>>>,
}

impl PeerStream {
    /// The next value; none once the stream ended well. An error ends it.
    pub async fn next(&mut self) -> Option<Result<Value, CallError>> {
        self.rx.recv().await
    }
}

impl Drop for PeerStream {
    fn drop(&mut self) {
        if self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id)
            .is_some()
        {
            let _ = self.out.send(format!(
                "{{\"_tag\":\"Interrupt\",\"requestId\":{}}}\n",
                self.id
            ));
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "_tag")]
enum Out<'a> {
    Request {
        id: i64,
        tag: &'a str,
        payload: &'a Value,
        headers: Vec<(&'a str, String)>,
    },
}

impl PeerClient {
    /// A client over `end`, which ends with it; `token` goes on each request.
    pub fn over(end: End, token: &str) -> PeerClient {
        let conn = Conn::start(end);
        let closed = conn.closed.clone();
        PeerClient {
            token: token.to_owned(),
            ids: AtomicI64::new(0),
            conn: tokio::sync::Mutex::new(Some(conn)),
            connector: None,
            closed,
        }
    }

    /// A client that opens a connection with `connector` whenever a call finds none.
    pub fn reopening(connector: Connector, token: &str) -> PeerClient {
        let (_, closed) = watch::channel(false);
        PeerClient {
            token: token.to_owned(),
            ids: AtomicI64::new(0),
            conn: tokio::sync::Mutex::new(None),
            connector: Some(connector),
            closed,
        }
    }

    /// Resolves once the connection of an `over` client has ended (never for a reopening one).
    pub async fn closed(&self) {
        let mut closed = self.closed.clone();
        if self.connector.is_some() {
            return std::future::pending().await;
        }
        let _ = closed.wait_for(|c| *c).await;
    }

    /// The live connection's sender and table, connecting first if this client reopens.
    async fn conn(
        &self,
    ) -> Result<
        (
            mpsc::UnboundedSender<String>,
            Arc<Mutex<HashMap<i64, Waiting>>>,
        ),
        CallError,
    > {
        let mut conn = self.conn.lock().await;
        if conn.as_ref().is_some_and(Conn::is_closed) && self.connector.is_some() {
            *conn = None;
        }
        if conn.is_none() {
            let Some(connector) = &self.connector else {
                return Err(CallError::Disconnected("not connected".into()));
            };
            let end = connector().await.map_err(CallError::Disconnected)?;
            *conn = Some(Conn::start(end));
        }
        let c = conn.as_ref().expect("connected");
        if c.is_closed() {
            return Err(CallError::Disconnected("the connection went".into()));
        }
        Ok((c.out.clone(), c.pending.clone()))
    }

    fn line(&self, id: i64, tag: &str, payload: &Value) -> String {
        let headers = if self.token.is_empty() {
            vec![]
        } else {
            vec![("authorization", format!("Bearer {}", self.token))]
        };
        let mut line = serde_json::to_string(&Out::Request {
            id,
            tag,
            payload,
            headers,
        })
        .expect("a request encodes");
        line.push('\n');
        line
    }

    /// Calls `tag` with `payload`: its value.
    pub async fn call_value(&self, tag: &str, payload: Value) -> Result<Value, CallError> {
        let (out, pending) = self.conn().await?;
        let id = self.ids.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, Waiting::Exit(tx));
        if out.send(self.line(id, tag, &payload)).is_err() {
            pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            return Err(CallError::Disconnected("the connection went".into()));
        }
        rx.await
            .unwrap_or_else(|_| Err(CallError::Disconnected("the connection went".into())))
    }

    /// Calls `tag` with `payload`, decoding its answer.
    pub async fn call<P: Serialize, A: DeserializeOwned>(
        &self,
        tag: &str,
        payload: &P,
    ) -> Result<A, CallError> {
        let payload =
            serde_json::to_value(payload).map_err(|e| CallError::Decode(e.to_string()))?;
        let value = self.call_value(tag, payload).await?;
        serde_json::from_value(value).map_err(|e| CallError::Decode(e.to_string()))
    }

    /// Opens the stream `tag` with `payload`.
    pub async fn stream<P: Serialize>(
        &self,
        tag: &str,
        payload: &P,
    ) -> Result<PeerStream, CallError> {
        let payload =
            serde_json::to_value(payload).map_err(|e| CallError::Decode(e.to_string()))?;
        let (out, pending) = self.conn().await?;
        let id = self.ids.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::unbounded_channel();
        pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, Waiting::Stream(tx));
        if out.send(self.line(id, tag, &payload)).is_err() {
            return Err(CallError::Disconnected("the connection went".into()));
        }
        Ok(PeerStream {
            rx,
            id,
            out,
            pending,
        })
    }

    /// Ends the connection now (a dialled link's `drop`).
    pub async fn close(&self) {
        if let Some(conn) = self.conn.lock().await.take() {
            conn.stop.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_protocol::json_text;

    /// A client end whose frames come out of `sent` and whose incoming frames go in through `reply`.
    fn in_memory() -> (
        End,
        mpsc::UnboundedReceiver<Frame>,
        mpsc::UnboundedSender<Frame>,
    ) {
        let (sent_tx, sent) = mpsc::unbounded_channel::<Frame>();
        let (reply, incoming) = mpsc::unbounded_channel::<Frame>();
        let tx = futures_util::sink::unfold(sent_tx, |s, frame: Frame| async move {
            s.send(frame).map_err(|e| e.to_string())?;
            Ok::<_, String>(s)
        });
        let rx = futures_util::stream::unfold(incoming, |mut r| async move {
            r.recv().await.map(|f| (Ok(f), r))
        });
        (End::new(Box::pin(tx), Box::pin(rx)), sent, reply)
    }

    #[tokio::test]
    async fn an_answer_nested_a_thousand_objects_deep_decodes() {
        // A TypeScript host answers with what it stored as it is: a tool input 1,000 objects deep. Its line is read
        // and converted to a FromServer on a grown stack, not on this test's 2 MiB one (a debug build overflowed it).
        let levels = 1000;
        let deep = format!("{}1{}", r#"{"a":"#.repeat(levels), "}".repeat(levels));
        let (end, mut sent, reply) = in_memory();
        let client = PeerClient::over(end, "");
        let answer = tokio::spawn(async move {
            let Some(Frame::Text(request)) = sent.recv().await else {
                panic!("no request");
            };
            let request: Value = serde_json::from_str(request.trim_end()).unwrap();
            let id = match &request["id"] {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let line = format!(
                r#"{{"_tag":"Exit","requestId":"{id}","exit":{{"_tag":"Success","value":{deep}}}}}"#
            );
            reply.send(Frame::Text(line + "\n")).unwrap();
            (sent, reply)
        });
        let value = client.call_value("tasks.get", Value::Null).await.unwrap();
        assert_eq!(json_text::depth_of(&value), levels);
        // Dropped on a grown stack too, as a caller holding a value this deep must.
        json_text::on_stack_for(levels, move || drop(value));
        let _ends = answer.await.unwrap();
        client.close().await;
    }
}

//! The line to the plugin host (apps/plugin-host/src/wire.ts, its other end): one JSON message a line, both ways. Either
//! side asks with `{ id, method, params }` and is answered `{ id, ok }` or `{ id, err: { reason, message } }`, under its
//! own numbering: a message with a `method` is a question, one without the answer to one of the reader's own.
//!
//! [`Peer::over`] runs it over any reader and writer (a test's in-memory pipe); [`Peer::spawn`] over a child's stdout and
//! stdin. The host's questions go to a [`Answer`]; each is answered on a task of its own, so a question asked while the
//! host waits for one of ours is answered.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

/// Why a question failed: a `PluginError`'s reason (`not_found`, `invalid`, `conflict`, `unavailable`, `forbidden`,
/// `failed`) and its message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub reason: String,
    pub message: String,
    /// It died rather than failing with a `PluginError` (a bug of the plugin's): answered as a defect.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub defect: bool,
}

impl Failure {
    pub fn new(reason: &str, message: impl Into<String>) -> Failure {
        Failure {
            reason: reason.to_owned(),
            message: message.into(),
            defect: false,
        }
    }

    pub fn failed(message: impl Into<String>) -> Failure {
        Failure::new("failed", message)
    }

    pub fn not_found(message: impl Into<String>) -> Failure {
        Failure::new("not_found", message)
    }
}

/// What answers the host's questions: the board's services (`PluginHost`).
pub trait Answer: Send + Sync + 'static {
    fn answer(&self, method: String, params: Value) -> BoxFuture<'static, Result<Value, Failure>>;
}

type Waiting = oneshot::Sender<Result<Value, Failure>>;

/// One end of the line.
pub struct Peer {
    out: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<i64, Waiting>>>,
    next: AtomicI64,
    closed: Arc<AtomicBool>,
}

#[derive(Deserialize)]
struct Incoming {
    id: i64,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    ok: Option<Value>,
    #[serde(default)]
    err: Option<Failure>,
}

impl Peer {
    /// Over `reader` (the host's messages) and `writer` (ours), the host's questions answered by `answer`. The line is
    /// closed when `reader` ends: what's waiting fails with "the plugin host stopped", and so does every later question.
    pub fn over<R, W>(reader: R, writer: W, answer: Arc<dyn Answer>) -> Arc<Peer>
    where
        R: AsyncBufRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (out, mut lines) = mpsc::unbounded_channel::<String>();
        let pending: Arc<Mutex<HashMap<i64, Waiting>>> = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        let peer = Arc::new(Peer {
            out: out.clone(),
            pending: pending.clone(),
            next: AtomicI64::new(0),
            closed: closed.clone(),
        });
        tokio::spawn(async move {
            let mut writer = writer;
            while let Some(line) = lines.recv().await {
                if writer.write_all(line.as_bytes()).await.is_err()
                    || writer.write_all(b"\n").await.is_err()
                    || writer.flush().await.is_err()
                {
                    break;
                }
            }
        });
        tokio::spawn(async move {
            let mut reader = reader.lines();
            while let Ok(Some(line)) = reader.next_line().await {
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(message) = serde_json::from_str::<Incoming>(&line) else {
                    tracing::error!(
                        module = "plugins",
                        "the plugin host sent what isn't a message: {line}"
                    );
                    continue;
                };
                match message.method {
                    Some(method) => {
                        let answer = answer.clone();
                        let out = out.clone();
                        tokio::spawn(async move {
                            let reply = match answer.answer(method, message.params).await {
                                Ok(ok) => json!({ "id": message.id, "ok": ok }),
                                Err(err) => json!({ "id": message.id, "err": err }),
                            };
                            let _ = out.send(reply.to_string());
                        });
                    }
                    None => {
                        let waiting = pending
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&message.id);
                        if let Some(w) = waiting {
                            let _ = w.send(match message.err {
                                Some(err) => Err(err),
                                None => Ok(message.ok.unwrap_or(Value::Null)),
                            });
                        }
                    }
                }
            }
            // The host has gone: nothing it was asked will be answered. Dropping the senders fails their questions.
            closed.store(true, Ordering::SeqCst);
            pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
            drop(out);
        });
        peer
    }

    /// Asks the host `method` with `params`.
    pub async fn ask(&self, method: &str, params: Value) -> Result<Value, Failure> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tx);
        let line = json!({ "id": id, "method": method, "params": params }).to_string();
        if self.closed.load(Ordering::SeqCst) || self.out.send(line).is_err() {
            self.pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            return Err(stopped());
        }
        rx.await.unwrap_or_else(|_| Err(stopped()))
    }
}

fn stopped() -> Failure {
    Failure::new("unavailable", "the plugin host stopped")
}

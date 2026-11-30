//! A JSON-RPC client for `codex app-server` (apps/server/src/agents/codex/rpc.ts): one process, spoken to in JSON lines
//! with no `jsonrpc` field. Requests are `{id, method, params}` and answered `{id, result}` or `{id, error: {message}}`;
//! what the server sends of its own (notifications `{method, params}` and requests `{id, method, params}`) comes out of
//! [`AppServer::next`], in order. The adapter (`huntaway-rs codex-run`) and the board's one-off queries (models,
//! skills, rate limits, titles) both use it. The process lives as long as the [`AppServer`], and is killed (SIGKILL)
//! when that is dropped. It is not detached: in a run it is in the adapter's process group, which ia-shim's kill
//! reaches.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::json::unreadable_response_id;

/// A request to the app-server failed: it answered with an error, or it exited (or never started: `method` is "").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppServerError {
    /// The request's method (or "" for what failed, such as starting it).
    pub method: String,
    pub reason: String,
}

impl AppServerError {
    fn new(method: &str, reason: impl Into<String>) -> AppServerError {
        AppServerError {
            method: method.to_owned(),
            reason: reason.into(),
        }
    }
}

/// An error as the old server's `err_str` said it: `<method>: <reason>`, or the reason alone when it is not a
/// request's.
pub fn error_text(e: &AppServerError) -> String {
    if e.method.is_empty() {
        e.reason.clone()
    } else {
        format!("{}: {}", e.method, e.reason)
    }
}

impl std::fmt::Display for AppServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&error_text(self))
    }
}

impl std::error::Error for AppServerError {}

/// How to start it.
#[derive(Debug, Clone, Default)]
pub struct AppServerOptions {
    /// The program (`codex`, or `$HUNTAWAY_CODEX_BIN`).
    pub program: String,
    /// Config overrides (`-c key=value` each), such as a run's telemetry's.
    pub overrides: Vec<String>,
    pub cwd: String,
    /// Added to the environment this process has (`CODEX_HOME`, say).
    pub env: Vec<(String, String)>,
    /// Taken out of the environment this process has (the server's own settings).
    pub env_remove: Vec<String>,
    /// Its stderr is this process's own (the adapter's, the run's `err.log`), else dropped.
    pub inherit_stderr: bool,
}

type Pending = HashMap<u64, (String, oneshot::Sender<Result<Value, AppServerError>>)>;

struct Shared {
    pending: Mutex<Pending>,
    gone: std::sync::atomic::AtomicBool,
}

/// A running `codex app-server`.
pub struct AppServer {
    writes: mpsc::UnboundedSender<String>,
    incoming: tokio::sync::Mutex<mpsc::UnboundedReceiver<Value>>,
    shared: Arc<Shared>,
    next_id: AtomicU64,
    status: watch::Receiver<Option<String>>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for AppServer {
    fn drop(&mut self) {
        // The process goes with its watcher (`kill_on_drop`), and nothing more is read.
        for t in &self.tasks {
            t.abort();
        }
    }
}

/// A signal's name, as Node says it (`SIGKILL`).
fn signal_name(n: i32) -> String {
    match n {
        1 => "SIGHUP".into(),
        2 => "SIGINT".into(),
        3 => "SIGQUIT".into(),
        6 => "SIGABRT".into(),
        9 => "SIGKILL".into(),
        11 => "SIGSEGV".into(),
        13 => "SIGPIPE".into(),
        15 => "SIGTERM".into(),
        n => format!("{n}"),
    }
}

impl AppServer {
    /// Start `codex [-c k=v …] app-server`. Fails if it can't be started.
    pub fn start(options: &AppServerOptions) -> Result<AppServer, AppServerError> {
        let mut args: Vec<String> = vec![];
        for o in &options.overrides {
            args.push("-c".into());
            args.push(o.clone());
        }
        args.push("app-server".into());
        let mut cmd = Command::new(&options.program);
        cmd.args(&args)
            .current_dir(Path::new(&options.cwd))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(if options.inherit_stderr {
                Stdio::inherit()
            } else {
                Stdio::null()
            })
            .kill_on_drop(true);
        for k in &options.env_remove {
            cmd.env_remove(k);
        }
        for (k, v) in &options.env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().map_err(|e| {
            AppServerError::new(
                "",
                format!("failed to start {} app-server: {e}", options.program),
            )
        })?;
        let mut stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let shared = Arc::new(Shared {
            pending: Mutex::new(HashMap::new()),
            gone: false.into(),
        });
        let (writes, mut to_write) = mpsc::unbounded_channel::<String>();
        let (incoming_tx, incoming) = mpsc::unbounded_channel::<Value>();
        let (status_tx, status) = watch::channel(None);
        let writer = tokio::spawn(async move {
            while let Some(line) = to_write.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                    return;
                }
            }
            // Dropped: its stdin ends.
        });
        let reading = shared.clone();
        let reader = tokio::spawn(async move {
            // As text, invalid UTF-8 replaced (as the TypeScript's `decodeText`), so such a line doesn't end the reading.
            let mut out = BufReader::new(stdout);
            let mut buf = vec![];
            while let Ok(n) = out.read_until(b'\n', &mut buf).await
                && n > 0
            {
                if buf.last() == Some(&b'\n') {
                    buf.pop();
                    if buf.last() == Some(&b'\r') {
                        buf.pop();
                    }
                }
                on_line(&reading, &incoming_tx, &String::from_utf8_lossy(&buf));
                buf.clear();
            }
            // The process is gone: whatever still waits fails, and `next` ends.
            reading.gone.store(true, Ordering::SeqCst);
            let waiting: Pending =
                std::mem::take(&mut *reading.pending.lock().unwrap_or_else(|e| e.into_inner()));
            for (_, (method, done)) in waiting {
                let _ = done.send(Err(AppServerError::new(
                    "",
                    format!("codex app-server exited during {method}"),
                )));
            }
            drop(incoming_tx);
        });
        let watcher = tokio::spawn(async move {
            let said = match child.wait().await {
                Ok(s) => match (s.code(), std::os::unix::process::ExitStatusExt::signal(&s)) {
                    (Some(c), _) => format!("exit status: {c}"),
                    (None, Some(sig)) => format!("signal: {}", signal_name(sig)),
                    _ => "exited".into(),
                },
                Err(e) => e.to_string(),
            };
            let _ = status_tx.send(Some(said));
            // Kept until it's dropped, so `exited` sees the status.
            std::future::pending::<()>().await;
        });
        Ok(AppServer {
            writes,
            incoming: tokio::sync::Mutex::new(incoming),
            shared,
            next_id: AtomicU64::new(1),
            status,
            tasks: vec![writer, reader, watcher],
        })
    }

    fn write(&self, value: &Value) -> bool {
        if self.shared.gone.load(Ordering::SeqCst) {
            return false;
        }
        self.writes.send(format!("{value}\n")).is_ok()
    }

    /// Send a request and wait for its result. Fails with the app-server's error message, or once it has exited.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, AppServerError> {
        let (done, wait) = oneshot::channel();
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        if self.shared.gone.load(Ordering::SeqCst) {
            return Err(AppServerError::new("", "codex app-server exited"));
        }
        self.shared
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, (method.to_owned(), done));
        self.write(&json!({ "id": id, "method": method, "params": params }));
        match wait.await {
            Ok(r) => r,
            Err(_) => Err(AppServerError::new(
                "",
                format!("codex app-server exited during {method}"),
            )),
        }
    }

    /// Send a notification (`{method}`, with `params` if given).
    pub fn notify(&self, method: &str, params: Option<Value>) {
        match params {
            None => self.write(&json!({ "method": method })),
            Some(p) => self.write(&json!({ "method": method, "params": p })),
        };
    }

    /// The handshake every client starts with: `initialize` (as huntaway, with the experimental API), then
    /// `initialized`.
    pub async fn initialize(&self, version: &str) -> Result<Value, AppServerError> {
        let r = self
            .request(
                "initialize",
                json!({ "clientInfo": { "name": "huntaway", "title": "Huntaway", "version": version }, "capabilities": { "experimentalApi": true } }),
            )
            .await?;
        self.notify("initialized", None);
        Ok(r)
    }

    /// The next notification or request from the app-server, in order; None once it has exited and all were taken.
    pub async fn next(&self) -> Option<Value> {
        self.incoming.lock().await.recv().await
    }

    /// Answer the app-server's request `id` with `result`.
    pub fn respond(&self, id: &Value, result: Value) {
        self.write(&json!({ "id": id, "result": result }));
    }

    /// Answer the app-server's request `id` with an error (code -32601).
    pub fn respond_error(&self, id: &Value, message: &str) {
        self.write(&json!({ "id": id, "error": { "code": -32601, "message": message } }));
    }

    /// How it exited (`exit status: 1`, `signal: SIGKILL`), once it has; None before.
    pub fn exit_status(&self) -> Option<String> {
        self.status.borrow().clone()
    }

    /// Waits until it has exited, and says how.
    pub async fn exited(&self) -> String {
        let mut status = self.status.clone();
        loop {
            if let Some(s) = status.borrow().clone() {
                return s;
            }
            if status.changed().await.is_err() {
                return "exited".into();
            }
        }
    }
}

/// One line of its stdout, read as `JSON.parse` reads it. A response that still doesn't read fails its request (the
/// TypeScript's drops it, and the request waits for ever); any other line that doesn't is skipped.
fn on_line(shared: &Shared, incoming: &mpsc::UnboundedSender<Value>, line: &str) {
    let take = |id: u64| {
        shared
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id)
    };
    // The read, the clone of a response's result and the drop of what's left on a stack grown for a deep line.
    let read = huntaway_store::json_text::from_str_then(line, |v| on_value(incoming, &take, v));
    if let Err(e) = read
        && let Some((method, done)) = unreadable_response_id(line).and_then(take)
    {
        let reason = format!("its answer didn't read as JSON: {e}");
        let _ = done.send(Err(AppServerError::new(&method, reason)));
    }
}

/// A line of its stdout that read: a notification or request of its own is handed on, a response answers ours.
fn on_value(
    incoming: &mpsc::UnboundedSender<Value>,
    take: &impl Fn(u64) -> Option<(String, oneshot::Sender<Result<Value, AppServerError>>)>,
    v: Value,
) {
    let Some(o) = v.as_object() else { return };
    if o.contains_key("method") {
        let _ = incoming.send(v);
        return;
    }
    // A response to one of ours.
    let Some(id) = o.get("id").and_then(Value::as_u64) else {
        return;
    };
    let Some((method, done)) = take(id) else {
        return;
    };
    let answer = match o.get("error") {
        Some(error) => {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("request failed");
            Err(AppServerError::new(&method, message))
        }
        None => Ok(o.get("result").cloned().unwrap_or(Value::Null)),
    };
    let _ = done.send(answer);
}

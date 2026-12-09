//! One running `cua-driver mcp` (apps/server/src/desktop/driverProcess.ts): a child of this server spoken MCP to over
//! its stdio, in newline-delimited JSON-RPC. [`DriverProcess::close`] ends its stdin, which ends the driver's runtime
//! cleanly; [`DriverProcess::kill`] SIGKILLs it (and dropping the last handle does). Its own requests and its
//! notifications are dropped (it has none the board takes).

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_mcp::js;
use huntaway_platform::lines::TextLines;
use huntaway_protocol::json_text;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, watch};

use super::cua::Env;

/// The driver failed a request: it answered with an error, didn't answer in time, or isn't running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverError {
    pub reason: String,
}

impl std::fmt::Display for DriverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

impl DriverError {
    pub fn new(reason: impl Into<String>) -> DriverError {
        DriverError {
            reason: reason.into(),
        }
    }
}

type Pending = HashMap<i64, oneshot::Sender<Result<Value, DriverError>>>;

struct Shared {
    pending: Mutex<Pending>,
    /// How it exited, once it has.
    status: Mutex<Option<String>>,
    /// The last of what it wrote to stderr (at most 4,000 characters).
    stderr: Mutex<String>,
    writes: Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>,
    /// Its pid has been reaped: it isn't to be signalled any more.
    reaped: AtomicBool,
}

/// A running driver.
pub struct DriverProcess {
    shared: Arc<Shared>,
    next_id: AtomicI64,
    exited: watch::Receiver<Option<String>>,
    pid: Option<u32>,
}

/// A short reason from the driver's last stderr lines, as the old one appended it.
fn with_stderr(why: &str, stderr: &str) -> String {
    let last = stderr.trim();
    if last.is_empty() {
        format!("Cua Driver {why}")
    } else {
        let lines: Vec<&str> = last.split('\n').collect();
        let tail = &lines[lines.len().saturating_sub(3)..];
        format!("Cua Driver {why}: {}", tail.join(" / "))
    }
}

/// A signal's name, as Node gives it in an exit.
fn signal_name(n: i32) -> String {
    match n {
        1 => "SIGHUP".into(),
        2 => "SIGINT".into(),
        3 => "SIGQUIT".into(),
        4 => "SIGILL".into(),
        6 => "SIGABRT".into(),
        9 => "SIGKILL".into(),
        11 => "SIGSEGV".into(),
        13 => "SIGPIPE".into(),
        15 => "SIGTERM".into(),
        other => format!("{other}"),
    }
}

/// The last `max` characters of `s`.
fn last_chars(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        s.to_owned()
    } else {
        s.chars().skip(n - max).collect()
    }
}

impl Shared {
    /// It is gone (`why`): whatever still waits fails, and nothing more is written.
    fn ended(&self, why: &str, exit: &watch::Sender<Option<String>>) {
        {
            let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
            if status.is_some() {
                return;
            }
            *status = Some(why.to_owned());
        }
        let said = with_stderr(why, &self.stderr.lock().unwrap_or_else(|e| e.into_inner()));
        let pending: Pending =
            std::mem::take(&mut *self.pending.lock().unwrap_or_else(|e| e.into_inner()));
        for (_, p) in pending {
            let _ = p.send(Err(DriverError::new(said.clone())));
        }
        self.writes.lock().unwrap_or_else(|e| e.into_inner()).take();
        let _ = exit.send(Some(why.to_owned()));
    }

    fn on_line(&self, line: &str) {
        // As JSON.parse: a window's text cut inside an emoji has half of it, which strict JSON refuses.
        let v = match json_text::from_str::<Value>(line) {
            Ok(Value::Object(v)) => v,
            Ok(_) => return,
            Err(e) => {
                let waiting = json_text::answer_id(line).and_then(|id| {
                    self.pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&id)
                });
                if let Some(p) = waiting {
                    let _ = p.send(Err(DriverError::new(format!(
                        "Cua Driver's answer can't be read: {e}"
                    ))));
                }
                return;
            }
        };
        // Its own requests and notifications are dropped.
        if v.contains_key("method") {
            return;
        }
        let Some(id) = v.get("id").and_then(Value::as_i64) else {
            return;
        };
        let Some(p) = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id)
        else {
            return;
        };
        match v.get("error") {
            Some(e) if !e.is_null() => {
                let message = match e.get("message") {
                    Some(Value::String(m)) if e.is_object() => m.clone(),
                    _ => js::stringify(e),
                };
                let _ = p.send(Err(DriverError::new(message)));
            }
            _ => {
                let _ = p.send(Ok(v.get("result").cloned().unwrap_or(Value::Null)));
            }
        }
    }
}

impl DriverProcess {
    /// Starts `<path> mcp` with `env` over the server's own environment.
    pub fn start(path: &str, env: &Env) -> DriverProcess {
        let (exit_tx, exit_rx) = watch::channel(None);
        let shared = Arc::new(Shared {
            pending: Mutex::new(HashMap::new()),
            status: Mutex::new(None),
            stderr: Mutex::new(String::new()),
            writes: Mutex::new(None),
            reaped: AtomicBool::new(false),
        });
        let mut cmd = tokio::process::Command::new(path);
        cmd.arg("mcp")
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let why = match e.kind() {
                    std::io::ErrorKind::NotFound => format!("couldn't start (spawn {path} ENOENT)"),
                    std::io::ErrorKind::PermissionDenied => {
                        format!("couldn't start (spawn {path} EACCES)")
                    }
                    _ => format!("couldn't start ({e})"),
                };
                shared.ended(&why, &exit_tx);
                return DriverProcess {
                    shared,
                    next_id: AtomicI64::new(1),
                    exited: exit_rx,
                    pid: None,
                };
            }
        };
        let pid = child.id();
        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
        *shared.writes.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        let mut stdin = child.stdin.take();
        tokio::spawn(async move {
            while let Some(bytes) = rx.recv().await {
                let Some(s) = stdin.as_mut() else { break };
                if s.write_all(&bytes).await.is_err() || s.flush().await.is_err() {
                    break;
                }
            }
            // Its stdin ends with the writes: the driver then exits on its own.
            drop(stdin);
        });
        let stdout = child.stdout.take();
        let reading = {
            let shared = shared.clone();
            tokio::spawn(async move {
                let Some(out) = stdout else { return };
                let mut lines = TextLines::new(BufReader::new(out));
                while let Some(line) = lines.next().await {
                    shared.on_line(&line);
                }
            })
        };
        let stderr = child.stderr.take();
        let errors = {
            let shared = shared.clone();
            tokio::spawn(async move {
                let Some(mut err) = stderr else { return };
                let mut buf = vec![0u8; 8192];
                loop {
                    match err.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => {
                            let chunk = String::from_utf8_lossy(&buf[..n]);
                            let mut all = shared.stderr.lock().unwrap_or_else(|e| e.into_inner());
                            let joined = format!("{all}{chunk}");
                            *all = last_chars(&joined, 4000);
                        }
                    }
                }
            })
        };
        {
            let shared = shared.clone();
            tokio::spawn(async move {
                let waited = child.wait().await;
                shared.reaped.store(true, Ordering::SeqCst);
                let why = match waited {
                    Ok(status) => {
                        use std::os::unix::process::ExitStatusExt;
                        match (status.code(), status.signal()) {
                            (Some(code), _) => format!("exited ({code})"),
                            (None, Some(sig)) => format!("stopped ({})", signal_name(sig)),
                            _ => "exited (0)".into(),
                        }
                    }
                    Err(e) => format!("stopped ({e})"),
                };
                // What it wrote last is read before it is said to have gone.
                let _ = reading.await;
                let _ = errors.await;
                shared.ended(&why, &exit_tx);
            });
        }
        DriverProcess {
            shared,
            next_id: AtomicI64::new(1),
            exited: exit_rx,
            pid,
        }
    }

    fn write(&self, value: &Value) {
        if self
            .shared
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            return;
        }
        if let Some(tx) = self
            .shared
            .writes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            let _ = tx.send(format!("{}\n", js::stringify(value)).into_bytes());
        }
    }

    /// Sends a request and waits at most `timeout` for its result. `what` names it in a timeout's message.
    pub async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        what: &str,
    ) -> Result<Value, DriverError> {
        let gone = self
            .shared
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(gone) = gone {
            return Err(DriverError::new(with_stderr(&gone, &self.stderr())));
        }
        let (tx, rx) = oneshot::channel();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.shared
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tx);
        self.write(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(DriverError::new(with_stderr(
                &self.exit_status().unwrap_or_else(|| "stopped".into()),
                &self.stderr(),
            ))),
            Err(_) => {
                self.shared
                    .pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                Err(DriverError::new(format!(
                    "Cua Driver didn't answer {what} within {}s",
                    timeout.as_secs_f64().round()
                )))
            }
        }
    }

    /// Sends a notification.
    pub fn notify(&self, method: &str) {
        self.write(&json!({"jsonrpc": "2.0", "method": method, "params": {}}));
    }

    /// Ends its stdin: the driver then exits on its own.
    pub fn close(&self) {
        self.shared
            .writes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }

    /// SIGKILLs it, if it hasn't exited.
    pub fn kill(&self) {
        if !self.shared.reaped.load(Ordering::SeqCst)
            && let Some(pid) = self.pid
        {
            // SAFETY: kill(2) on the child's pid, which it keeps until it is reaped by its waiter.
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
        }
    }

    /// The last of what it wrote to stderr.
    pub fn stderr(&self) -> String {
        self.shared
            .stderr
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// How it exited, once it has.
    pub fn exit_status(&self) -> Option<String> {
        self.shared
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Waits until it has exited, and says how: "exited (0)", "stopped (SIGKILL)", "couldn't start (…)".
    pub async fn exited(&self) -> String {
        let mut rx = self.exited.clone();
        loop {
            if let Some(why) = rx.borrow_and_update().clone() {
                return why;
            }
            if rx.changed().await.is_err() {
                return self.exit_status().unwrap_or_else(|| "stopped".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_answer_with_half_an_emoji_or_a_byte_that_isnt_utf8_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let driver = dir.path().join("driver");
        huntaway_platform::proc::write_executable(
            &driver,
            r#"#!/bin/bash
read -r _
echo '{"jsonrpc":"2.0","id":1,"result":{"title":"cut \ud83d"}}'
read -r _
printf '{"jsonrpc":"2.0","id":2,"result":{"title":"cut \xff"}}\n'
read -r _
deep=$(printf '[%.0s' {1..2000})$(printf ']%.0s' {1..2000})
echo "{\"jsonrpc\":\"2.0\",\"id\":3,\"result\":$deep}"
read -r _
"#,
        )
        .unwrap();
        let p = DriverProcess::start(&driver.to_string_lossy(), &Env::default());
        let ask = || p.request("tools/call", json!({}), Duration::from_secs(20), "it");
        assert_eq!(ask().await, Ok(json!({"title": "cut \u{fffd}"})));
        assert_eq!(ask().await, Ok(json!({"title": "cut \u{fffd}"})));
        // One deeper than is read fails its request then, not at its timeout.
        let why = ask().await.unwrap_err().reason;
        assert!(why.contains("can't be read"), "{why}");
        p.close();
        p.exited().await;
    }
}

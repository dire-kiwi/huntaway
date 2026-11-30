//! The ACP agent's process (apps/server/src/agents/acp/rpc.ts; the adapter's and `acp-run --list-models`' client):
//! JSON-RPC 2.0, one message to a line, on its stdin and stdout. A request's answer isn't awaited on its own: it comes
//! out of [`AcpAgent::next`] in the order the agent wrote it, after the session updates it wrote before it, so a turn's
//! last updates are taken in before the prompt's answer ends it. Lines that aren't JSON-RPC go to `on_stderr` with its
//! stderr's lines, the last of which are kept for saying why it stopped. [`AcpAgent::close`] ends its input and gives it
//! 3 seconds to exit before its process group is stopped (SIGTERM, then SIGKILL 2 seconds later).

use std::collections::VecDeque;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use super::js::stringify;
use crate::json::unreadable_response_id;

/// The agent couldn't be started, or a request of the adapter's failed (`code` the agent's JSON-RPC error code).
#[derive(Debug, Clone, PartialEq)]
pub struct AcpError {
    pub method: String,
    pub code: Option<f64>,
    pub reason: String,
}

impl AcpError {
    /// The error as the adapter says it: `<method>: <reason>` (`errorText`).
    pub fn text(&self) -> String {
        if self.method.is_empty() {
            self.reason.clone()
        } else {
            format!("{}: {}", self.method, self.reason)
        }
    }
}

/// What the agent sent: a notification or request of its own, or the answer to one of the adapter's requests.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentMessage {
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Response {
        id: f64,
        result: Value,
        /// Its code (None if it isn't a number) and message.
        error: Option<(Option<f64>, String)>,
    },
}

/// A JSON-RPC line, read as `JSON.parse` reads it, or None for one that isn't. A response that still doesn't read is
/// its request's failure (the TypeScript's drops it, and the request waits for ever).
///
/// The read, the clones of its params or result and the drop of what's left are on a stack grown for a deep line.
pub fn message_of(line: &str) -> Option<AgentMessage> {
    match huntaway_store::json_text::from_str_then(line, message_from) {
        Ok(message) => message,
        Err(e) => unreadable_response_id(line).map(|id| AgentMessage::Response {
            id: id as f64,
            result: Value::Null,
            error: Some((None, format!("its answer didn't read as JSON: {e}"))),
        }),
    }
}

fn message_from(v: Value) -> Option<AgentMessage> {
    let o = v.as_object()?;
    let params = || o.get("params").cloned().unwrap_or(Value::Null);
    if let Some(method) = o.get("method").and_then(Value::as_str) {
        return Some(match o.get("id") {
            Some(id) if !id.is_null() => AgentMessage::Request {
                id: id.clone(),
                method: method.into(),
                params: params(),
            },
            _ => AgentMessage::Notification {
                method: method.into(),
                params: params(),
            },
        });
    }
    let id = o.get("id")?.as_f64()?;
    match o.get("error") {
        Some(e) if !e.is_null() => {
            let code = e.get("code").and_then(Value::as_f64);
            let message = e
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("request failed");
            Some(AgentMessage::Response {
                id,
                result: Value::Null,
                error: Some((code, message.into())),
            })
        }
        _ => Some(AgentMessage::Response {
            id,
            result: o.get("result").cloned().unwrap_or(Value::Null),
            error: None,
        }),
    }
}

/// A line of the agent's stderr (or of its stdout that isn't JSON-RPC).
pub type OnStderr = Arc<dyn Fn(&str) + Send + Sync>;

pub struct AcpAgentOptions {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: String,
    /// Added to the environment this process has.
    pub env: Vec<(String, String)>,
    pub on_stderr: OnStderr,
}

/// How the agent is started: `sh -c LAUNCH <program> <args…>`. A watchdog in its process group kills the group once
/// its fd 3 closes, which the kernel does however the adapter goes, so the agent and what it started don't outlive the
/// run; then the agent is exec'd. The watchdog has no stdout or stderr of the agent's, so they end when the agent's do.
pub const LAUNCH: &str =
    r#"(read -r _ <&3; kill -KILL 0) </dev/null >/dev/null 2>&1 & exec 3<&-; exec "$0" "$@""#;

/// How long the agent has to exit once its input ends, at the adapter's end.
const EXIT_GRACE: Duration = Duration::from_secs(3);
/// How long after SIGTERM its group is killed.
const KILL_AFTER: Duration = Duration::from_secs(2);
/// How many of its stderr's last lines are kept.
const TAIL_LINES: usize = 20;

/// JSON-RPC's code for a method the client doesn't have.
pub const METHOD_NOT_FOUND: f64 = -32601.0;
pub const INVALID_PARAMS: f64 = -32602.0;

/// The agent's process, for as long as the adapter needs it ([`AcpAgent::close`] at the end).
pub struct AcpAgent {
    writes: Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>,
    incoming: mpsc::UnboundedReceiver<AgentMessage>,
    next_id: AtomicU64,
    gone: Arc<AtomicBool>,
    tail: Arc<Mutex<VecDeque<String>>>,
    exit: watch::Receiver<Option<String>>,
    pid: Option<i32>,
    /// The watchdog's pipe: never written; closed at the end (or by the kernel however this process ends).
    watchdog: Option<OwnedFd>,
    readers: Vec<JoinHandle<()>>,
    /// True once its stderr has ended.
    stderr_ended: watch::Receiver<bool>,
}

fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: `fds` has room for the two descriptors pipe2 writes.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: pipe2 just made them, and nothing else owns them.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// Lines of `r`, as text (invalid UTF-8 replaced), without their `\n` (or `\r\n`).
async fn each_line(r: impl AsyncRead + Unpin, mut f: impl FnMut(String)) {
    let mut r = BufReader::new(r);
    let mut buf = vec![];
    loop {
        buf.clear();
        match r.read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                if buf.last() == Some(&b'\n') {
                    buf.pop();
                    if buf.last() == Some(&b'\r') {
                        buf.pop();
                    }
                }
                f(String::from_utf8_lossy(&buf).into_owned());
            }
        }
    }
}

fn signal_name(n: i32) -> String {
    let name = match n {
        libc::SIGHUP => "SIGHUP",
        libc::SIGINT => "SIGINT",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGILL => "SIGILL",
        libc::SIGTRAP => "SIGTRAP",
        libc::SIGABRT => "SIGABRT",
        libc::SIGBUS => "SIGBUS",
        libc::SIGFPE => "SIGFPE",
        libc::SIGKILL => "SIGKILL",
        libc::SIGUSR1 => "SIGUSR1",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGUSR2 => "SIGUSR2",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGALRM => "SIGALRM",
        libc::SIGTERM => "SIGTERM",
        _ => return format!("{n}"),
    };
    name.into()
}

impl AcpAgent {
    /// Starts the agent. Fails if it can't be started.
    pub fn start(options: AcpAgentOptions) -> Result<AcpAgent, AcpError> {
        let failed = |e: std::io::Error| AcpError {
            method: String::new(),
            code: None,
            reason: format!("failed to start {}: {e}", options.program),
        };
        let (read, write) = pipe().map_err(failed)?;
        let fd = read.as_raw_fd();
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(LAUNCH)
            .arg(&options.program)
            .args(&options.args)
            .current_dir(&options.cwd)
            .envs(options.env.iter().map(|(k, v)| (k, v)))
            // A process group of its own, so what the agent starts (its tools' commands) is stopped with it.
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // SAFETY: only async-signal-safe calls (dup2, fcntl) between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if fd == 3 {
                    // Already fd 3: only its close-on-exec flag is to go.
                    if libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                } else if libc::dup2(fd, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().map_err(failed)?;
        drop(read);
        let pid = child.id().map(|p| p as i32);
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let tail = Arc::new(Mutex::new(VecDeque::new()));
        let stderr_line = {
            let tail = tail.clone();
            let on = options.on_stderr.clone();
            move |line: &str| {
                {
                    let mut t = tail.lock().expect("the tail");
                    t.push_back(line.to_owned());
                    while t.len() > TAIL_LINES {
                        t.pop_front();
                    }
                }
                on(line);
            }
        };

        let (writes, mut queue) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            let Some(mut stdin) = stdin else { return };
            while let Some(bytes) = queue.recv().await {
                if stdin.write_all(&bytes).await.is_err() || stdin.flush().await.is_err() {
                    return;
                }
            }
            // Its input ends here.
        });

        let gone = Arc::new(AtomicBool::new(false));
        let (offer, incoming) = mpsc::unbounded_channel();
        let mut readers = vec![];
        {
            let gone = gone.clone();
            let line = stderr_line.clone();
            readers.push(tokio::spawn(async move {
                if let Some(out) = stdout {
                    each_line(out, |l| match message_of(&l) {
                        Some(m) => {
                            let _ = offer.send(m);
                        }
                        None if l.trim().is_empty() => {}
                        None => line(&l),
                    })
                    .await;
                }
                gone.store(true, Ordering::SeqCst);
                // `offer` drops here: `next` gives None once all are taken.
            }));
        }
        let (ended, stderr_ended) = watch::channel(false);
        readers.push(tokio::spawn(async move {
            if let Some(err) = stderr {
                each_line(err, move |l| stderr_line(&l)).await;
            }
            let _ = ended.send(true);
        }));
        let (exited, exit) = watch::channel(None);
        tokio::spawn(async move {
            use std::os::unix::process::ExitStatusExt;
            let said = match child.wait().await {
                Ok(s) => match (s.code(), s.signal()) {
                    (Some(c), _) => format!("exit status: {c}"),
                    (None, Some(n)) => format!("signal: {}", signal_name(n)),
                    _ => s.to_string(),
                },
                Err(e) => e.to_string(),
            };
            let _ = exited.send(Some(said));
        });
        Ok(AcpAgent {
            writes: Mutex::new(Some(writes)),
            incoming,
            next_id: AtomicU64::new(1),
            gone,
            tail,
            exit,
            pid,
            watchdog: Some(write),
            readers,
            stderr_ended,
        })
    }

    fn write(&self, value: Value) {
        if self.gone.load(Ordering::SeqCst) {
            return;
        }
        if let Some(w) = self.writes.lock().expect("the writes").as_ref() {
            let _ = w.send(format!("{}\n", stringify(&value)).into_bytes());
        }
    }

    fn message(id: Option<Value>, rest: Value) -> Value {
        let mut o = Map::new();
        o.insert("jsonrpc".into(), "2.0".into());
        if let Some(id) = id {
            o.insert("id".into(), id);
        }
        if let Value::Object(rest) = rest {
            o.extend(rest);
        }
        Value::Object(o)
    }

    /// Sends request `method`; its id, whose answer comes out of `next`.
    pub fn send(&self, method: &str, params: Value) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.write(Self::message(
            Some(id.into()),
            json!({"method": method, "params": params}),
        ));
        id
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.write(Self::message(
            None,
            json!({"method": method, "params": params}),
        ));
    }

    pub fn respond(&self, id: &Value, result: Value) {
        self.write(Self::message(Some(id.clone()), json!({"result": result})));
    }

    pub fn respond_error(&self, id: &Value, code: f64, message: &str) {
        self.write(Self::message(
            Some(id.clone()),
            json!({"error": {"code": crate::json::js_value(code), "message": message}}),
        ));
    }

    /// The next message from the agent, in order; None once it has exited and all were taken. Cancel-safe.
    pub async fn next(&mut self) -> Option<AgentMessage> {
        self.incoming.recv().await
    }

    /// The last lines of its stderr.
    pub fn stderr_tail(&self) -> String {
        let t = self.tail.lock().expect("the tail");
        t.iter().cloned().collect::<Vec<_>>().join("\n")
    }

    /// Waits until its stderr has ended (what it said last is in the tail then).
    pub async fn stderr_ended(&self) {
        let mut ended = self.stderr_ended.clone();
        let _ = ended.wait_for(|e| *e).await;
    }

    /// Waits until it has exited, and says how.
    pub async fn exited(&self) -> String {
        let mut exit = self.exit.clone();
        match exit.wait_for(Option::is_some).await {
            Ok(s) => s.clone().unwrap_or_default(),
            Err(_) => "gone".into(),
        }
    }

    fn signal_group(&self, signal: i32) {
        if let Some(pid) = self.pid.filter(|p| *p > 0) {
            // SAFETY: a signal to the agent's own process group (it leads it).
            unsafe {
                libc::kill(-pid, signal);
            }
        }
    }

    /// Kills it and its process group (SIGKILL) now.
    pub fn kill(&self) {
        self.signal_group(libc::SIGKILL);
    }

    /// The end of it: its input ends, and it has a moment to exit by itself (Antigravity saves its session for the next
    /// run's resume), before its group is stopped (SIGTERM, then SIGKILL) and the readers with it.
    pub async fn close(mut self) {
        self.writes.lock().expect("the writes").take();
        if tokio::time::timeout(EXIT_GRACE, self.exited())
            .await
            .is_err()
        {
            self.signal_group(libc::SIGTERM);
            if tokio::time::timeout(KILL_AFTER, self.exited())
                .await
                .is_err()
            {
                self.kill();
            }
        }
        for r in self.readers.drain(..) {
            r.abort();
        }
        // What it left in its group goes with the watchdog, as when the adapter exits.
        self.watchdog.take();
    }
}

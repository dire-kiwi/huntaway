//! An ACP agent's process, and the messages it is spoken with: JSON-RPC in lines.

use std::os::fd::AsRawFd;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::agents::adapter::{Out, Process, Tail};
use crate::platform::json;

pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const AUTH_REQUIRED: i64 = -32000;

/// Runs a program beside one that ends their group when we are gone, however we went: that closes our end of a pipe.
const LAUNCH: &str = r#"(read -r _ <&3; kill -KILL 0) </dev/null >/dev/null 2>&1 & exec 3<&-; exec "$0" "$@""#;

#[derive(Debug)]
pub enum Message {
    Note { method: String, params: Value },
    Request { id: Value, method: String, params: Value },
    Response { id: i64, result: Result<Value, (Option<i64>, String)> },
}
fn message_of(line: &str) -> Option<Message> {
    let v: Value = json::from_str(line).ok()?;
    if let Some(method) = v["method"].as_str().map(str::to_owned) {
        let params = v["params"].clone();
        return Some(if v["id"].is_null() { Message::Note { method, params } } else { Message::Request { id: v["id"].clone(), method, params } });
    }
    let (id, error) = (v["id"].as_i64()?, &v["error"]);
    let why = || (error["code"].as_i64(), error["message"].as_str().unwrap_or("request failed").to_owned());
    Some(Message::Response { id, result: if error.is_null() { Ok(v["result"].clone()) } else { Err(why()) } })
}

pub struct Agent {
    process: Process,
    /// What the agent's group ends with when it is closed.
    _alive: std::io::PipeWriter,
    incoming: UnboundedReceiver<Message>,
    tail: Tail,
    sent: i64,
}
impl Agent {
    /// Starts it, with what it says that is no message going to `out`'s warnings.
    pub fn start(program: &str, args: &[String], cwd: &str, out: &Out) -> Result<Self, String> {
        let why = |e: std::io::Error| format!("failed to start {program}: {e}");
        let (reader, alive) = std::io::pipe().map_err(why)?;
        let mut command = Command::new("sh");
        // Nothing it does may open a browser here.
        command.args(["-c", LAUNCH, program]).args(args).current_dir(cwd).env("BROWSER", "true");
        // SAFETY: only what may be done between a fork and an exec: the reader's descriptor is made the child's third.
        unsafe {
            command.pre_exec(move || {
                let fd = reader.as_raw_fd();
                let done = if fd == 3 { libc::fcntl(3, libc::F_SETFD, 0) } else { libc::dup2(fd, 3) };
                if done < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
            });
        }
        let (send, incoming) = unbounded_channel();
        let tail = Tail::default();
        let noted = |tail: Tail, out: Out| {
            move |line: &str| {
                tail.add(line);
                out.warn(line);
            }
        };
        let (other, err) = (noted(tail.clone(), out.clone()), noted(tail.clone(), out.clone()));
        let line = move |line: String| match message_of(&line) {
            Some(message) => drop(send.send(message)),
            None if line.trim().is_empty() => {}
            None => other(&line),
        };
        let process = Process::start(command, true, Box::new(line), Some(Box::new(move |l| err(&l)))).map_err(why)?;
        Ok(Self { process, _alive: alive, incoming, tail, sent: 0 })
    }
    pub fn send(&mut self, method: &str, params: &Value) -> i64 {
        self.sent += 1;
        self.process.send(&json!({"jsonrpc": "2.0", "id": self.sent, "method": method, "params": params}));
        self.sent
    }
    pub fn notify(&self, method: &str, params: &Value) {
        self.process.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }
    pub fn respond(&self, id: &Value, result: &Value) {
        self.process.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }
    pub fn respond_error(&self, id: &Value, code: i64, message: &str) {
        self.process.send(&json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
    }
    /// The next of its messages, or none once it is gone.
    pub async fn next(&mut self) -> Option<Message> {
        self.incoming.recv().await
    }
    /// Says that it is gone, with why, as far as that is known.
    pub async fn gone(&self, what: &str) -> String {
        let status = self.process.exited(Duration::from_secs(1)).await.map(|s| format!(" ({s})")).unwrap_or_default();
        let tail = self.tail.text();
        let tail = if tail.trim().is_empty() { String::new() } else { format!(":\n{}", tail.trim()) };
        format!("the agent exited{status} {what}{tail}")
    }
    pub fn kill(&self) {
        self.process.kill(libc::SIGKILL);
    }
    /// Ends it: it has a while to write down its session.
    pub async fn end(mut self) {
        self.process.close_input();
        if self.process.exited(Duration::from_secs(3)).await.is_none() {
            self.process.kill(libc::SIGTERM);
            self.process.exited(Duration::from_secs(2)).await;
        }
    }
}

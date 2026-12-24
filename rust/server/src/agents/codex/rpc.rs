//! Codex's app-server: a process that answers requests, and says and asks things of its own meanwhile.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use crate::agents::adapter::Process;
use crate::platform::json;
use crate::platform::lock::held;

type Waiting = Arc<Mutex<Option<HashMap<u64, (String, oneshot::Sender<Result<Value, String>>)>>>>;

pub struct AppServer {
    process: Process,
    waiting: Waiting,
    next: AtomicU64,
}

/// What it says and asks by itself, until it ends.
pub type Incoming = mpsc::UnboundedReceiver<Value>;

/// Lets go of what still waits for an answer once the last line was read.
struct AtEnd(Waiting);
impl Drop for AtEnd {
    fn drop(&mut self) {
        for (method, waits) in held(&self.0).take().into_iter().flat_map(HashMap::into_values) {
            let _ = waits.send(Err(format!("codex app-server exited during {method}")));
        }
    }
}

impl AppServer {
    /// Starts `codex app-server` by a command that has its folder and environment, and its errors go nowhere if `quiet`.
    pub fn start(program: &str, mut command: Command, overrides: &[String], quiet: bool) -> Result<(Self, Incoming), String> {
        command.args(overrides.iter().flat_map(|o| ["-c", o])).arg("app-server");
        let waiting: Waiting = Arc::new(Mutex::new(Some(HashMap::new())));
        let (send, incoming) = mpsc::unbounded_channel();
        let end = AtEnd(waiting.clone());
        let line = move |line: String| {
            let Ok(v) = json::from_str::<Value>(&line) else { return };
            if v.get("method").is_some() {
                let _ = send.send(v);
                return;
            }
            let of = v["id"].as_u64().and_then(|id| held(&end.0).as_mut()?.remove(&id));
            let Some((method, waits)) = of else { return };
            let _ = waits.send(match v.get("error") {
                Some(e) => Err(format!("{method}: {}", e["message"].as_str().unwrap_or("request failed"))),
                None => Ok(v["result"].clone()),
            });
        };
        let errors: Option<Box<dyn FnMut(String) + Send>> = quiet.then(|| Box::new(|_| {}) as _);
        let process = Process::start(command, false, Box::new(line), errors).map_err(|e| format!("failed to start {program} app-server: {e}"))?;
        Ok((Self { process, waiting, next: AtomicU64::new(1) }, incoming))
    }

    pub async fn request(&self, method: &str, params: &Value) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (send, answer) = oneshot::channel();
        match held(&self.waiting).as_mut() {
            Some(all) => all.insert(id, (method.to_owned(), send)),
            None => return Err("codex app-server exited".into()),
        };
        self.process.send(&json!({"id": id, "method": method, "params": params}));
        answer.await.unwrap_or_else(|_| Err("codex app-server exited".into()))
    }
    pub async fn initialize(&self, version: &str) -> Result<(), String> {
        let client = json!({"name": "huntaway", "title": "Huntaway", "version": version});
        self.request("initialize", &json!({"clientInfo": client, "capabilities": {"experimentalApi": true}})).await?;
        self.process.send(&json!({"method": "initialized"}));
        Ok(())
    }
    pub fn respond(&self, id: &Value, result: &Value) {
        self.process.send(&json!({"id": id, "result": result}));
    }
    pub fn respond_error(&self, id: &Value, message: &str) {
        self.process.send(&json!({"id": id, "error": {"code": -32601, "message": message}}));
    }
    pub async fn exited(&self) -> Option<String> {
        self.process.exited(Duration::from_secs(1)).await
    }
}

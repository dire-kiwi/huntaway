//! What a run's agent asks the board on its output (apps/server/src/runs/AgentRequests.ts; docs/plan/07-agents.md, As
//! built in 2.5; inventory 01, section 5): permission prompts (`can_use_tool`) and calls to the board's in-process MCP
//! server (`mcp_message`), and their cancellations. The areas that answer them are above the runs area in the crate
//! order (huntaway-mcp depends on this crate), so they register here when the composition root builds them, and the
//! line handler hands each request to whoever registered for its kind. Likewise what the launch needs of the board's
//! MCP servers ([`BoardServers`]).
//!
//! **Permission prompts.** `can_use_tool` requests go to the handler set with [`AgentRequests::set_permissions`]: the
//! server's is `crate::permissions::Permissions` (R4.2: `spawn_control`, `on_cancel`, `resume`, `ended`). With none
//! set, [`NoPermissions`] answers as the TypeScript `AgentRequests` does when no area has registered for them: at once,
//! with `{subtype: "error", request_id, error: "the board doesn't handle \"can_use_tool\" requests"}`, so the agent
//! is never left waiting.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};

use huntaway_agents::claude::launch::{ServedServers, control_response};
use huntaway_agents::claude::lines::{ControlRequest, ControlRequestLine};
use huntaway_agents::codex::requests::{Classified, CodexRequest, classify, codex_response};
use serde_json::{Map, Value, json};
use tokio::task::JoinSet;

use crate::Run;
use crate::dir::RunDir;

pub type BoxFuture<T = ()> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

fn done() -> BoxFuture {
    Box::pin(async {})
}

/// An area's answerer for one kind of request (`AgentRequestHandler`).
pub trait AgentRequestHandler: Send + Sync + 'static {
    /// A request on `run`'s output, run in the background: it may wait as long as it needs, and answers on the run's
    /// input itself ([`AgentRequests::respond`]). It may be read again after a restart, and must then find what it did
    /// the first time. Called in the output's order: what a `cancel` on the next line must find is in place when this
    /// returns, not once its future has begun.
    fn handle(&self, run: Run, request: ControlRequestLine) -> BoxFuture;
    /// A `control_cancel_request`: every handler hears of it.
    fn cancel(&self, run: Run, request_id: String) -> BoxFuture;
    /// After a restart, before the run's output is read again: the requests of `run` still open taken up again.
    fn resume(&self, _run: Run) -> BoxFuture {
        done()
    }
    /// `run` has ended (`idle`: no later run has started on its task): what it asked can't be answered now.
    fn ended(&self, _run: Run, _idle: bool) -> BoxFuture {
        done()
    }
}

/// An area's answerer for one kind of Codex request (R6.1: `CodexRequestHandler`): approvals and questions
/// ([`CodexKind::Prompt`], the permissions area's), the board's tools ([`CodexKind::Tool`], the MCP area's). In the
/// background, and in order, as [`AgentRequestHandler::handle`]: it answers on the run's input itself ([`AgentRequests::respond_codex`]).
pub trait CodexRequestHandler: Send + Sync + 'static {
    fn handle(&self, run: Run, request: CodexRequest, classified: Classified) -> BoxFuture;
}

/// The kinds of Codex request an area answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexKind {
    Prompt,
    Tool,
}

/// A permission prompt with no permissions area: answered at once with the TypeScript's error.
pub struct NoPermissions {
    dir: Arc<RunDir>,
}

impl NoPermissions {
    pub fn new(dir: Arc<RunDir>) -> NoPermissions {
        NoPermissions { dir }
    }
}

impl AgentRequestHandler for NoPermissions {
    fn handle(&self, run: Run, request: ControlRequestLine) -> BoxFuture {
        respond_in(&self.dir, &run.id, &unhandled(&request));
        done()
    }

    fn cancel(&self, _run: Run, _request_id: String) -> BoxFuture {
        done()
    }
}

/// What the launch is told of the board's MCP servers (`BoardServersProvider`).
pub trait BoardServers: Send + Sync + 'static {
    /// The board server's handshake for the `initialize` line: the tools a thread of `audience` is offered
    /// (`thread`, `review` or `learning`, as `mcp-run.json` records it).
    fn manifest(&self, task: &huntaway_store::rows::task::TaskRow) -> Value;
    /// Which of the board's HTTP servers (gh, desktop, spaces, browser, the plugins') this server serves.
    fn served(&self) -> BoxFuture<ServedServers>;
}

/// Until the board's tools are registered: no tools, and no HTTP server but the board's own (`noBoardServers`).
pub struct NoBoardServers;

impl BoardServers for NoBoardServers {
    fn manifest(&self, _task: &huntaway_store::rows::task::TaskRow) -> Value {
        json!({
            "initializeResult": {"protocolVersion": "2025-11-25", "capabilities": {"tools": {}}, "serverInfo": {"name": "huntaway", "version": "0"}},
            "toolsListResult": {"tools": []},
        })
    }

    fn served(&self) -> BoxFuture<ServedServers> {
        Box::pin(async { ServedServers::default() })
    }
}

/// The answer to a request nobody handles.
fn unhandled(request: &ControlRequestLine) -> Value {
    let subtype = match &request.request {
        ControlRequest::CanUseTool(_) => "can_use_tool".to_owned(),
        ControlRequest::McpMessage(m) => m.subtype.clone(),
        ControlRequest::Other { subtype } => subtype.clone(),
    };
    json!({
        "subtype": "error",
        "request_id": request.request_id,
        "error": format!("the board doesn't handle {} requests", Value::String(subtype)),
    })
}

/// Writes a `control_response` to the run's input: false when the agent takes no input any more.
fn respond_in(dir: &RunDir, run: &str, response: &Value) -> bool {
    match dir.folder(run).append_input(&control_response(response)) {
        Ok(true) => true,
        Ok(false) => {
            tracing::warn!(
                module = "runs",
                "run={run} the agent no longer takes input, so a request of its wasn't answered"
            );
            false
        }
        Err(e) => {
            tracing::warn!(module = "runs", "run={run} answering the agent: {e}");
            tracing::warn!(
                module = "runs",
                "run={run} the agent no longer takes input, so a request of its wasn't answered"
            );
            false
        }
    }
}

pub struct AgentRequests {
    dir: Arc<RunDir>,
    permissions: RwLock<Arc<dyn AgentRequestHandler>>,
    mcp: RwLock<Option<Arc<dyn AgentRequestHandler>>>,
    servers: RwLock<Arc<dyn BoardServers>>,
    codex_prompts: RwLock<Option<Arc<dyn CodexRequestHandler>>>,
    codex_tools: RwLock<Option<Arc<dyn CodexRequestHandler>>>,
    working: Mutex<JoinSet<()>>,
}

impl AgentRequests {
    pub fn new(dir: Arc<RunDir>) -> AgentRequests {
        AgentRequests {
            permissions: RwLock::new(Arc::new(NoPermissions::new(dir.clone()))),
            dir,
            mcp: RwLock::new(None),
            servers: RwLock::new(Arc::new(NoBoardServers)),
            codex_prompts: RwLock::new(None),
            codex_tools: RwLock::new(None),
            working: Mutex::new(JoinSet::new()),
        }
    }

    /// The permissions area answers `can_use_tool` from now on (R4.2).
    pub fn set_permissions(&self, p: Arc<dyn AgentRequestHandler>) {
        *self.permissions.write().unwrap_or_else(|e| e.into_inner()) = p;
    }

    pub fn permissions(&self) -> Arc<dyn AgentRequestHandler> {
        self.permissions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The MCP area answers `mcp_message` from now on (`McpControlRegistered`).
    pub fn register_mcp(&self, h: Arc<dyn AgentRequestHandler>) {
        *self.mcp.write().unwrap_or_else(|e| e.into_inner()) = Some(h);
    }

    /// The board's MCP servers are described by `provider` from now on.
    pub fn provide_servers(&self, provider: Arc<dyn BoardServers>) {
        *self.servers.write().unwrap_or_else(|e| e.into_inner()) = provider;
    }

    fn handlers(&self) -> Vec<Arc<dyn AgentRequestHandler>> {
        let mut out: Vec<Arc<dyn AgentRequestHandler>> = vec![];
        // In the TypeScript's order of registration: the MCP area's, then the permissions'.
        if let Some(m) = self.mcp.read().unwrap_or_else(|e| e.into_inner()).clone() {
            out.push(m);
        }
        out.push(self.permissions());
        out
    }

    /// Answer a request on the run's input (`control_response`). False when the agent takes no input any more.
    pub fn respond(&self, run: &str, response: &Value) -> bool {
        respond_in(&self.dir, run, response)
    }

    /// A control request on `run`'s output: handed to the area for its kind, in the background. One nobody answers is
    /// answered with an error at once, so the agent is never left waiting.
    pub fn handle(&self, run: &Run, request: &ControlRequestLine) {
        let handler: Option<Arc<dyn AgentRequestHandler>> = match &request.request {
            ControlRequest::CanUseTool(_) => Some(self.permissions()),
            ControlRequest::McpMessage(_) => {
                self.mcp.read().unwrap_or_else(|e| e.into_inner()).clone()
            }
            ControlRequest::Other { .. } => None,
        };
        let Some(handler) = handler else {
            self.respond(&run.id, &unhandled(request));
            return;
        };
        let work = handler.handle(run.clone(), request.clone());
        let mut working = self.working.lock().unwrap_or_else(|e| e.into_inner());
        // Those done are let go as new ones come.
        while working.try_join_next().is_some() {}
        working.spawn(work);
    }

    /// An area answers this kind of Codex request from now on (R6.1: `registerCodex`).
    pub fn register_codex(&self, kind: CodexKind, handler: Arc<dyn CodexRequestHandler>) {
        let slot = match kind {
            CodexKind::Prompt => &self.codex_prompts,
            CodexKind::Tool => &self.codex_tools,
        };
        *slot.write().unwrap_or_else(|e| e.into_inner()) = Some(handler);
    }

    /// Answer Codex's request `id` on the run's input (`codex_response`): `answer` is `{result}` or `{error}`. False
    /// when the agent takes no input any more.
    pub fn respond_codex(&self, run: &str, id: &Value, answer: &Map<String, Value>) -> bool {
        let sent = match self
            .dir
            .folder(run)
            .append_input(&codex_response(id, answer))
        {
            Ok(sent) => sent,
            Err(e) => {
                tracing::warn!(module = "runs", "run={run} answering Codex: {e}");
                false
            }
        };
        if !sent {
            tracing::warn!(
                module = "runs",
                "run={run} the agent no longer takes input, so Codex's request {id} wasn't answered"
            );
        }
        sent
    }

    /// A request on a Codex run's output (`handleCodex`): one the board answers at once (a method it doesn't handle, a
    /// tool it doesn't have) is answered now; an approval or question goes to the permissions area, a board tool's call
    /// to the MCP area, in the background.
    pub fn handle_codex(&self, run: &Run, request: &CodexRequest) {
        let classified = classify(request);
        let (slot, what) = match &classified {
            Classified::Answer(answer) => {
                self.respond_codex(&run.id, &request.id, answer);
                return;
            }
            Classified::Prompt { .. } => (&self.codex_prompts, "approvals"),
            Classified::Tool { .. } => (&self.codex_tools, "the board's tools"),
        };
        let handler = slot.read().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(handler) = handler else {
            let mut refused = Map::new();
            refused.insert(
                "error".into(),
                json!({ "code": -32601, "message": format!("the board doesn't handle {what} yet") }),
            );
            self.respond_codex(&run.id, &request.id, &refused);
            return;
        };
        let work = handler.handle(run.clone(), request.clone(), classified);
        let mut working = self.working.lock().unwrap_or_else(|e| e.into_inner());
        while working.try_join_next().is_some() {}
        working.spawn(work);
    }

    /// A `control_cancel_request` on `run`'s output: every handler hears of it.
    pub async fn cancel(&self, run: &Run, request_id: &str) {
        for h in self.handlers() {
            h.cancel(run.clone(), request_id.to_owned()).await;
        }
    }

    /// After a restart, before `run` is followed again: every handler takes up its open requests.
    pub async fn resume(&self, run: &Run) {
        for h in self.handlers() {
            h.resume(run.clone()).await;
        }
    }

    /// `run` has ended (`idle`: no later run has started): every handler lets its open requests go.
    pub async fn ended(&self, run: &Run, idle: bool) {
        for h in self.handlers() {
            h.ended(run.clone(), idle).await;
        }
    }

    pub fn manifest(&self, task: &huntaway_store::rows::task::TaskRow) -> Value {
        self.servers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .manifest(task)
    }

    pub async fn served(&self) -> ServedServers {
        let servers = self
            .servers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        servers.served().await
    }

    /// Waits for the requests being answered in the background (tests).
    pub async fn settled(&self) {
        loop {
            let next = {
                let mut working = self.working.lock().unwrap_or_else(|e| e.into_inner());
                if working.is_empty() {
                    return;
                }
                working.try_join_next()
            };
            if next.is_none() {
                tokio::task::yield_now().await;
            }
        }
    }
}

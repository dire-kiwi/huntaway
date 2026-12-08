//! The board's MCP server in process for Claude runs (mcp/transport/control.ts; docs/plan/inventory/03-mcp.md 2.1):
//! the `initialize` control request that starts a run's input registers it with its handshake's results, and Claude
//! Code then sends each MCP message as an `mcp_message` control request on the run's output, answered on its input
//! with a `control_response` whose `mcp_response` is the JSON-RPC answer. A `tools/call` is a board call like any
//! other (`ToolCalls`), recorded as `stdio:<run id>:<request id>` with what answering it again takes, so a line read
//! again finds the same call and a restart takes it up again. Claude Code gives up on a call with a
//! `notifications/cancelled` naming its JSON-RPC id, and on a prompt with a `control_cancel_request`.
//!
//! The run's line handler (R3.2's driver) hands [`McpControl::handle`] each `mcp_message` request it reads, and
//! [`McpControl::cancel`] each `control_cancel_request`; the launch takes [`McpControl::initialize_line`].

use std::sync::Arc;

use serde_json::{Value, json};

use crate::Run;
use crate::calls::{CallInput, ControlAnswer, ToolCalls, control_call_id};
use crate::jsonrpc::{
    Incoming, METHOD_NOT_FOUND, call_params, cancelled_id, mcp_response_line, read_message,
    rpc_error, rpc_result,
};
use crate::tool::{Audience, BOARD_SERVER};

/// The MCP version the launch's manifest says (agents/claude/launch.ts `MCP_PROTOCOL`).
pub const MANIFEST_PROTOCOL: &str = "2025-11-25";
/// The request id of a run's `initialize` is this and the run's id.
pub const INIT_PREFIX: &str = "huntaway-init-";
/// Claude Code's per-server `timeout` (ms) for the board's server.
pub const BOARD_TIMEOUT_MS: i64 = 86_400_000;

/// An `mcp_message` control request: its id, the in-process server it is for, and the JSON-RPC message.
#[derive(Debug, Clone)]
pub struct McpMessage {
    pub request_id: String,
    pub server_name: Value,
    pub message: Value,
}

#[derive(Clone)]
pub struct McpControl {
    calls: Arc<ToolCalls>,
}

impl McpControl {
    pub fn new(calls: Arc<ToolCalls>) -> McpControl {
        McpControl { calls }
    }

    fn answer(&self, run: &Run, request_id: &str, response: Value) {
        let line = mcp_response_line(request_id, response);
        match self.calls.dirs().folder(&run.id).append_input(&line) {
            Ok(true) => {}
            Ok(false) => tracing::warn!(
                "run={} the agent no longer takes input, so its {request_id} wasn't answered",
                run.id
            ),
            Err(e) => tracing::warn!("run={} answering its {request_id}: {e}", run.id),
        }
    }

    /// The tools the run is offered: as its launch recorded it, else by its task.
    fn audience(&self, run: &Run) -> Audience {
        if let Some(settings) = self.calls.dirs().folder(&run.id).mcp_run() {
            return Audience::recorded(&settings);
        }
        self.calls
            .runs()
            .db()
            .read(|c| huntaway_store::rows::task::get(c, &run.task_id))
            .ok()
            .flatten()
            .map(|t| Audience::of(&t))
            .unwrap_or(Audience::Thread)
    }

    /// Claude Code gave up on the board call it sent with JSON-RPC id `id`: found by the id its answer would go back
    /// with.
    async fn cancelled(&self, run: &Run, id: &Value) {
        for call in self.calls.sent_as(&run.id, id) {
            self.calls.cancel(&run.id, &call).await;
        }
    }

    /// An `mcp_message` request on the run's output. A call runs in the dispatcher's own task, from when this returns
    /// (so that a cancellation on the next line finds it), and is answered on the input when it is done; everything
    /// else is answered by what this returns.
    pub fn handle(
        &self,
        run: &Run,
        request: McpMessage,
    ) -> impl Future<Output = ()> + Send + use<> {
        let message = read_message(&request.message);
        let here = request.server_name == Value::String(BOARD_SERVER.into());
        let rest = match message {
            Incoming::Request { id, method, params } if here && method == "tools/call" => {
                let p = call_params(&params);
                self.calls.deliver(CallInput {
                    call_id: control_call_id(&run.id, &request.request_id),
                    run: run.id.clone(),
                    server: BOARD_SERVER.into(),
                    tool: p.name,
                    args: p.args,
                    answer: Some(ControlAnswer {
                        request_id: request.request_id.clone(),
                        rpc_id: id,
                        codex: false,
                    }),
                });
                None
            }
            message => Some((self.clone(), run.clone(), message)),
        };
        async move {
            if let Some((control, run, message)) = rest {
                control.answer_now(&run, &request, here, message).await;
            }
        }
    }

    /// A message other than a call of the board's tools.
    async fn answer_now(&self, run: &Run, request: &McpMessage, here: bool, message: Incoming) {
        if !here {
            let name = crate::js::stringify(&request.server_name);
            let id = match &message {
                Incoming::Request { id, .. } => id.clone(),
                _ => json!(0),
            };
            let text = format!("there's no MCP server {name} in process");
            return self.answer(
                run,
                &request.request_id,
                rpc_error(&id, METHOD_NOT_FOUND, &text),
            );
        }
        match message {
            // A notification: Claude Code still waits for its control response.
            Incoming::Notification { method, params } => {
                if method == "notifications/cancelled"
                    && let Some(id) = cancelled_id(&params)
                {
                    self.cancelled(run, &id).await;
                }
                self.answer(run, &request.request_id, rpc_result(&json!(0), json!({})));
            }
            Incoming::Invalid => {
                self.answer(run, &request.request_id, rpc_result(&json!(0), json!({})))
            }
            // The handshake, and pings: they call nothing.
            Incoming::Request { id, method, params } => {
                let audience = self.audience(run);
                let answer = self.calls.servers().answer(
                    BOARD_SERVER,
                    audience,
                    &id,
                    &method,
                    &params,
                    None,
                );
                self.answer(run, &request.request_id, answer);
            }
        }
    }

    /// Claude Code gave up on control request `request_id` (a `control_cancel_request`).
    pub async fn cancel(&self, run: &Run, request_id: &str) {
        self.calls
            .cancel(&run.id, &control_call_id(&run.id, request_id))
            .await;
    }

    /// The board server's handshake for a run offered `audience`'s tools (`BoardManifest`): what Claude Code would
    /// ask for, given with the `initialize` that starts the run's input.
    pub fn manifest(&self, audience: Audience) -> Value {
        let servers = self.calls.servers();
        json!({
            "initializeResult": servers.initialize_result(BOARD_SERVER, MANIFEST_PROTOCOL, None),
            "toolsListResult": { "tools": servers.tools(BOARD_SERVER, audience) },
        })
    }

    /// The `initialize` control request that starts the input of a run that calls the board's tools on its output
    /// (agents/claude/launch.ts `initializeLine`).
    pub fn initialize_line(&self, run: &str, audience: Audience) -> String {
        let manifest = self.manifest(audience);
        crate::js::stringify(&json!({
            "type": "control_request",
            "request_id": format!("{INIT_PREFIX}{run}"),
            "request": {
                "subtype": "initialize",
                "sdkMcpServers": [BOARD_SERVER],
                "sdkMcpServerConfigs": { BOARD_SERVER: { "timeout": BOARD_TIMEOUT_MS, "disableAutoBackground": true } },
                "sdkMcpServerManifests": { BOARD_SERVER: manifest },
            },
        }))
    }

    /// Whether a control response answers a run's `initialize`.
    pub fn is_initialize_response(request_id: &str) -> bool {
        request_id.starts_with(INIT_PREFIX)
    }
}

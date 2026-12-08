//! The board's tools for Codex runs (mcp/transport/codex.ts; docs/plan/07-agents.md, Board tools: Dispatch): a Codex
//! thread is given them as dynamic tools, and Codex calls each with an `item/tool/call` request, which the adapter
//! writes to the run's output. Each is a board call like any other, recorded as `stdio:<run id>:codex:<id>` with what
//! answering it again takes (the request's id, `codex: true`), and answered on the run's input with a
//! `codex_response` before it is recorded done. Codex gives up on a call with `serverRequest/resolved`, which the line
//! handler (R3.x's Codex driver) hands to [`crate::transport::control::McpControl::cancel`] as request
//! `codex:<id>`.

use serde_json::Value;

use crate::calls::{CallInput, ControlAnswer, ToolCalls, control_call_id};
use crate::tool::BOARD_SERVER;

/// The request id a Codex request is known by (agents/codex/requests.ts `requestId`): `codex:<id>`, a string id as
/// JSON.
pub fn request_id(id: &Value) -> String {
    format!("codex:{}", crate::js::stringify(id))
}

/// A Codex `item/tool/call` of the board's tool `tool`, request `id` of run `run`: run, and answered on the run's
/// input. It is running when this returns, so that Codex giving up on it on the next line finds it; what is returned
/// ends with it.
pub fn handle(
    calls: &ToolCalls,
    run: &str,
    id: &Value,
    tool: &str,
    args: Value,
) -> impl Future<Output = ()> + Send + use<> {
    let request = request_id(id);
    let mut result = calls.deliver(CallInput {
        call_id: control_call_id(run, &request),
        run: run.to_owned(),
        server: BOARD_SERVER.into(),
        tool: tool.to_owned(),
        args,
        answer: Some(ControlAnswer {
            request_id: request,
            rpc_id: id.clone(),
            codex: true,
        }),
    });
    async move {
        let _ = result.wait_for(Option::is_some).await;
    }
}

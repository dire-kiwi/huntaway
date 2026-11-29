//! Codex's approvals and questions (R6.1: `Permissions.onCodex`, registered by `Permissions.registered`): each request
//! the Codex line handler hands `AgentRequests` that is a prompt is asked as a `can_use_tool` is, as
//! `stdio:<run>:codex:<id>`, in the background; and the board's decision answered as Codex takes it
//! (`promptAnswer`, written by the runs area's `RunLink::respond_codex`).

use std::sync::Arc;

use huntaway_agents::codex::requests::{Classified, CodexRequest, prompt_answer, request_id};
use serde_json::{Map, Value};

use super::{Decision, Permissions, ToolUse};
use crate::Run;
use crate::requests::{BoxFuture, CodexRequestHandler};

/// The permissions area's answerer for Codex's prompts.
pub struct CodexPrompts {
    pub permissions: Arc<Permissions>,
}

impl CodexRequestHandler for CodexPrompts {
    fn handle(&self, run: Run, request: CodexRequest, classified: Classified) -> BoxFuture {
        let permissions = self.permissions.clone();
        Box::pin(async move {
            let Classified::Prompt {
                tool_name,
                input,
                tool_use_id,
                ask,
            } = classified
            else {
                return;
            };
            let u = ToolUse {
                tool_name,
                input,
                tool_use_id,
                codex: Some(ask),
                acp: false,
            };
            if let Err(e) = permissions
                .on_codex(&run, &request_id(&request.id), u)
                .await
            {
                tracing::error!(
                    module = "permissions",
                    "run={} a Codex prompt failed: {e:?}",
                    run.id
                );
            }
        })
    }
}

/// The answer to Codex's request `ask` (`{id, method, permissions?}`) for `decision`: its JSON-RPC id, and
/// `{result: …}` as Codex takes it.
pub fn codex_answer(ask: &Value, decision: &Decision) -> (Value, Map<String, Value>) {
    let updated = match decision {
        Decision::Allow { updated_input, .. } => Some(updated_input),
        Decision::Deny { .. } => None,
    };
    let mut answer = Map::new();
    answer.insert(
        "result".into(),
        prompt_answer(ask, decision.is_allow(), updated),
    );
    (ask.get("id").cloned().unwrap_or(Value::Null), answer)
}

//! The board's own tools as Claude Code calls them: over a run's output, answered on its input. So a call is not lost
//! when the board restarts, and the agent's CLI needs no other way to reach it.

use serde_json::{Value, json};

use super::calls::{self, Answer, Call, control_id};
use super::{Audience, METHOD_NOT_FOUND, Message, answer, message, result, rpc_error};
use crate::agents::access::BOARD_SERVER;
use crate::app::App;
use crate::error::Res;
use crate::runs::run::Run;
use crate::tasks::repo;
use crate::warn;

/// The answer to a request of Claude Code's, with what the server says in it.
pub fn line(request: &str, response: &Value) -> String {
    json!({"type": "control_response", "response": {"subtype": "success", "request_id": request, "response": {"mcp_response": response}}}).to_string()
}
/// The answer to a call of Codex's.
pub fn codex_answer(id: &Value, said: &Value) -> String {
    let parts: Vec<&str> = said["content"].as_array().into_iter().flatten().map(|c| c["text"].as_str().unwrap_or_default()).collect();
    let answer = json!({"contentItems": [{"type": "inputText", "text": parts.join("\n")}], "success": said["isError"] != true});
    json!({"type": "codex_response", "id": id, "result": answer}).to_string()
}

fn tell(app: &App, run: &Run, request: &str, response: &Value) {
    if !app.run_dir(&run.id).append_input(&line(request, response)) {
        warn!("mcp", "run={} the agent no longer takes input, so its {request} wasn't answered", run.id);
    }
}

/// Lets go of a call that the client gave up, by the id it knows it by.
fn cancelled(app: &App, run: &Run, id: &Value) -> Res<()> {
    for one in app.read(|t| calls::open(t, Some(&run.id)))? {
        let (one, saved) = one.take();
        if saved["rpc_id"] == *id && saved["codex"] != true {
            calls::cancel(app, &run.id, &one.id)?;
        }
    }
    Ok(())
}

/// Takes up a message to the board's server, which came in a request of the run's CLI.
pub fn handle(app: &App, run: &Run, request: &str, asked: &Value) {
    let said = message(&asked["message"]);
    if asked["server_name"] != BOARD_SERVER {
        let id = if let Message::Request { id, .. } = said { id } else { &json!(0) };
        return tell(app, run, request, &rpc_error(id, METHOD_NOT_FOUND, &format!("there's no MCP server {} in process", asked["server_name"])));
    }
    let (id, method, params) = match said {
        Message::Request { id, method, params } => (id, method, params),
        Message::Note { method, params } => {
            if method == "notifications/cancelled"
                && let Err(e) = cancelled(app, run, &params["requestId"])
            {
                warn!("mcp", "run={} letting go of a call: {e}", run.id);
            }
            return tell(app, run, request, &result(&json!(0), json!({})));
        }
    };
    if method == "tools/call" {
        let call = Call {
            id: control_id(&run.id, request),
            run: run.id.clone(),
            server: BOARD_SERVER.into(),
            tool: params["name"].as_str().unwrap_or_default().into(),
            args: params["arguments"].clone(),
            answer: Some(Answer { request_id: request.into(), rpc_id: id.clone(), codex: false }),
            from: None,
        };
        let app = app.clone();
        tokio::spawn(async move { calls::call(&app, call).await.map(drop) });
        return;
    }
    let recorded = app.run_dir(&run.id).mcp_run().map(|r| Audience::recorded(&r));
    let audience = recorded.or_else(|| app.read(|t| repo::get(t, &run.task_id)).ok()?.map(|t| Audience::of(&t))).unwrap_or(Audience::Thread);
    tell(app, run, request, &answer(app, &run.id, BOARD_SERVER, audience, (id, method, params), None));
}

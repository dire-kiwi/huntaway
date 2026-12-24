//! What a run's agent asks the board over its output, and the answers it is given on its input.

use serde_json::{Value, json};

use super::prompts::EXPIRED;
use super::repo::{self, Scope};
use super::{Asker, Use, decide, expire};
use crate::agents::access::BOARD_SERVER;
use crate::agents::codex::requests::{Class, classify, prompt_answer, request_id, response};
use crate::app::{App, spawn};
use crate::error::Res;
use crate::mcp::calls::{Answer, Call, call as call_tool, control_id};
use crate::platform::json;
use crate::platform::lock::held;
use crate::runs::run::Run;
use crate::threads::store::request;

/// Answers a request of Claude Code's; false when its agent takes no more input.
pub fn respond(app: &App, run: &str, response: &Value) -> bool {
    let sent = app.run_dir(run).append_input(&json!({"type": "control_response", "response": response}).to_string());
    if !sent {
        crate::warn!("runs", "run={run} the agent no longer takes input, so a request of its wasn't answered");
    }
    sent
}
fn refuse(app: &App, run: &str, id: &str, why: &str) {
    respond(app, run, &json!({"subtype": "error", "request_id": id, "error": why}));
}

/// Answers a request of Codex's, in its words.
fn respond_codex(app: &App, run: &str, id: &Value, answer: &Value) -> bool {
    let sent = app.run_dir(run).append_input(&response(id, answer));
    if !sent {
        crate::warn!("runs", "run={run} the agent no longer takes input, so Codex's request {id} wasn't answered");
    }
    sent
}

/// Whether the agent of an ACP run was allowed beforehand to use the tool it asks about.
fn allowed_before(app: &App, run: &str, asked: &Value) -> bool {
    let p = &asked["params"];
    let (Some(server), Some(tool)) = (p["server"].as_str(), p["server_tool"].as_str()) else { return false };
    let named = asked["method"] == "acp/requestPermission" && p["server_named"] == true;
    let spec = named.then(|| app.run_dir(run).read("acp.json")).flatten().and_then(|s| json::from_str::<Value>(&s).ok());
    let approved = spec.map(|s| s["approved_mcp"][server].clone()).unwrap_or_default();
    approved == "all" || approved.as_array().is_some_and(|all| all.iter().any(|t| t == tool))
}

/// Takes up a request of Codex's, or of an ACP agent's.
pub fn codex(app: &App, run: &Run, asked: &Value) {
    let id = &asked["id"];
    let control = request_id(id);
    match classify(asked) {
        Class::Answer(said) => {
            respond_codex(app, &run.id, id, &said);
        }
        Class::Prompt { tool, input, tool_use_id, ask } => {
            let acp = app.run_dir(&run.id).is_acp();
            let approved = acp && allowed_before(app, &run.id, asked);
            answer(app, run, control, Use { tool, input, tool_use_id, codex: Some(ask), acp, approved });
        }
        Class::Tool { tool, args } => {
            let to = Answer { request_id: control.clone(), rpc_id: id.clone(), codex: true };
            let call = Call { id: control_id(&run.id, &control), run: run.id.clone(), server: BOARD_SERVER.into(), tool, args, answer: Some(to), from: None };
            let app = app.clone();
            tokio::spawn(async move { call_tool(&app, call).await.map(drop) });
        }
    }
}

/// Takes up a request, in the background: its answer may wait for the user.
pub fn handle(app: &App, run: &Run, line: &Value) {
    let id = line["request_id"].as_str().unwrap_or_default().to_owned();
    let asked = &line["request"];
    match (asked["subtype"].as_str(), asked["tool_name"].as_str()) {
        (Some("mcp_message"), _) => crate::mcp::control::handle(app, run, &id, asked),
        (Some("can_use_tool"), Some(tool)) => {
            let usage =
                Use { tool: tool.into(), input: asked["input"].clone(), tool_use_id: asked["tool_use_id"].as_str().map(str::to_owned), ..Use::default() };
            answer(app, run, id, usage);
        }
        _ => refuse(app, &run.id, &id, &format!("the board doesn't handle {} requests", asked["subtype"])),
    }
}

/// Decides about a tool and tells the agent's CLI, once, however often it asks.
fn answer(app: &App, run: &Run, control: String, usage: Use) {
    let call = control_id(&run.id, &control);
    if !held(&app.asks.answering).insert(call.clone()) {
        return;
    }
    let (app, run) = (app.clone(), run.clone());
    spawn("permissions", async move {
        let done = answered(&app, &run, &control, &call, &usage).await;
        held(&app.asks.answering).remove(&call);
        held(&app.asks.cancelled).remove(&call);
        done
    });
}
async fn answered(app: &App, run: &Run, control: &str, call: &str, usage: &Use) -> Res<()> {
    if app.read(|t| repo::by_call(t, call, &usage.tool))?.is_some_and(|row| row.answered) {
        return Ok(());
    }
    let asker = Asker { run: run.clone(), call: call.into(), control: Some(control.into()) };
    let (decision, id) = match decide(app, &asker, usage).await {
        Ok(decided) => decided,
        Err(e) => {
            match &usage.codex {
                Some(ask) => {
                    let no = json!({"behavior": "deny", "message": EXPIRED, "interrupt": true});
                    respond_codex(app, &run.id, &ask["id"], &json!({"result": prompt_answer(ask, &no)}));
                }
                None => refuse(app, &run.id, control, EXPIRED),
            }
            return Err(e);
        }
    };
    if held(&app.asks.cancelled).contains(call) {
        return Ok(());
    }
    let sent = match &usage.codex {
        Some(ask) => respond_codex(app, &run.id, &ask["id"], &json!({"result": prompt_answer(ask, &decision)})),
        None => respond(app, &run.id, &json!({"subtype": "success", "request_id": control, "response": decision})),
    };
    match id {
        Some(id) if sent => app.tx(|t| repo::mark_answered(t, &id)),
        _ => Ok(()),
    }
}

/// The agent's CLI took a request back.
pub fn cancel(app: &App, run: &Run, control: &str) -> Res<()> {
    let call = control_id(&run.id, control);
    if !held(&app.asks.answering).contains(&call) {
        return crate::mcp::calls::cancel(app, &run.id, &call);
    }
    held(&app.asks.cancelled).insert(call.clone());
    expire(app, Scope::Call(&call))
}

/// Waits again for the answers that a run's agent still waits for, after a restart of the board.
pub fn resume(app: &App, run: &Run) -> Res<()> {
    for row in app.read(|t| repo::unanswered(t, &run.id))? {
        let Some(control) = row.control_id.clone() else { continue };
        crate::info!("permissions", "run={} waiting again on permission prompt {control}", run.id);
        let metadata = app.read(|t| request(t, &row.task_id, &row.id))?.map(|r| r["metadata"].clone()).unwrap_or_default();
        let usage = Use {
            input: row.input(),
            tool: row.tool_name,
            tool_use_id: metadata["tool_use_id"].as_str().map(str::to_owned),
            codex: metadata.get("codex").cloned(),
            acp: metadata["agent"] == "acp",
            ..Use::default()
        };
        answer(app, run, control, usage);
    }
    Ok(())
}

/// Lets go of what a run asked once it has ended; all of its task's when no other run took over.
pub fn ended(app: &App, run: &Run, idle: bool) -> Res<()> {
    expire(app, if idle { Scope::Task(&run.task_id) } else { Scope::Run(&run.id) })
}

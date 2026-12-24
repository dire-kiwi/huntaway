//! What a run's agent asks the board over its output, and the answers it is given on its input.

use serde_json::{Value, json};

use super::prompts::EXPIRED;
use super::repo::{self, Scope};
use super::{Asker, Use, decide, expire};
use crate::app::{App, spawn};
use crate::error::Res;
use crate::mcp::calls::control_id;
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
            refuse(app, &run.id, control, EXPIRED);
            return Err(e);
        }
    };
    if held(&app.asks.cancelled).contains(call) {
        return Ok(());
    }
    let sent = respond(app, &run.id, &json!({"subtype": "success", "request_id": control, "response": decision}));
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

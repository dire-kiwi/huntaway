//! The tools that are about the caller's own thread.

use serde_json::{Value, json};

use super::look;
use crate::app::App;
use crate::contract::types::TaskType;
use crate::mcp::{Caller, Told, no};
use crate::permissions::questions;
use crate::platform::row::Cols;
use crate::review::{model::Submitted, reviews};
use crate::runs::{background, run};
use crate::tasks::repo;
use crate::threads::store;
use crate::workflows::step;

pub fn request_user_input(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let (run, task) = caller.local("request_user_input")?;
    let args: questions::Args = serde_json::from_value(args.clone()).map_err(|e| no(e.to_string()))?;
    let card = questions::card(&args).map_err(no)?;
    app.tx(|t| {
        run::update(t, &run.id, &Cols::new().set("attention", &card.question))?;
        questions::ask(t, &task.id, &caller.call, &card)
    })?;
    let note = if card.options.is_empty() {
        "The user will be notified. End your turn now with your question."
    } else {
        "The user will be notified and shown your question with its options. End your turn now; their answer (the options they picked, or what they wrote) comes as their next message."
    };
    Ok(json!({"ok": true, "note": note}))
}

pub fn finish_work(app: &App, caller: &Caller) -> Told<Value> {
    let (run, _) = caller.local("finish_work")?;
    app.tx(|t| run::update(t, &run.id, &Cols::new().set("finished", true)))?;
    Ok(json!({"ok": true, "note": "Recorded that the work is done. End your turn now with a summary of what you did."}))
}

pub async fn submit_review(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let (run, task) = caller.local("submit_review")?;
    if task.task_type == Some(TaskType::Workflow) {
        let issues: Vec<String> = args["serious_issues"].as_array().into_iter().flatten().filter_map(|i| i.as_str().map(str::to_owned)).collect();
        let verdict = args["verdict"].as_str().unwrap_or_default();
        return Ok(step::submit(app, task, &run.id, verdict, args["summary"].as_str(), &issues)?);
    }
    let list = |name: &str| args[name].as_array().map(|l| l.iter().filter_map(|i| i.as_str().map(str::to_owned)).collect::<Vec<_>>());
    let given = Submitted {
        verdict: args["verdict"].as_str().unwrap_or_default().into(),
        summary: args["summary"].as_str().map(str::to_owned),
        serious_issues: list("serious_issues").unwrap_or_default(),
        minor_issues: list("minor_issues"),
    };
    Ok(reviews::submit(app, task, &run.id, &given).await?)
}

pub fn background_wait(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let (run, task) = caller.local("background_wait")?;
    let id = args["task_id"].as_str().unwrap_or_default().trim();
    let waiting = args["waiting"] != false;
    let work = look(app, |c| Ok(repo::get(c, &task.id)?))?.and_then(|t| t.background_work).filter(|w| w.run_id == run.id);
    let going = work.map(|w| w.tasks).unwrap_or_default();
    let is_going = |id: &str| going.iter().any(|t| t.id.as_deref() == Some(id));
    if !is_going(id) {
        let named = going.iter().filter_map(|t| {
            let what = t.description.clone().or_else(|| t.command.clone()).unwrap_or_else(|| json!(t.kind).as_str().unwrap_or_default().to_owned());
            Some(format!("{} ({what})", t.id.as_ref()?))
        });
        let named: Vec<String> = named.collect();
        let yours = if named.is_empty() { "; you have none going.".into() } else { format!("; yours are {}.", named.join(", ")) };
        return Err(no(format!(
            "You have no background task {} going. Pass the ID the Bash tool gave back when it started the command in the background{yours}",
            json!(id)
        )));
    }
    let dir = app.run_dir(&run.id);
    let mut waited: Vec<String> = dir.waited().into_iter().filter(|w| w != id && is_going(w)).collect();
    if waiting {
        waited.push(id.to_owned());
    }
    dir.set_waited(&waited);
    background::sync(app, &run.id)?;
    let note = if waiting {
        "The board shows this task as working while it runs. You're told when it ends; call background_wait with waiting=false if you stop waiting on it."
    } else {
        "The board no longer counts it as work you wait on: once your turn ends, the task shows as idle while it runs."
    };
    Ok(json!({"ok": true, "note": note}))
}

/// The blocks that the thread's agent has had drawn, which a new one may change.
fn earlier_blocks(app: &App, caller: &Caller) -> Told<Vec<String>> {
    let Some(task) = caller.task() else { return Ok(vec![]) };
    let entries = look(app, |c| Ok(store::entries(c, &task.id)?))?;
    let said = entries.iter().filter(|e| e.kind() == "assistant_message" && e.item["parent_id"].is_null());
    let blocks = said.flat_map(|e| huntaway_a2ui::message::segments(store::text(&e.item, "text")));
    Ok(blocks
        .filter_map(|s| match s {
            huntaway_a2ui::message::Segment::Block { source, closed: true, .. } => Some(source),
            _ => None,
        })
        .collect())
}
pub fn a2ui_check(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let before = earlier_blocks(app, caller)?;
    Ok(match huntaway_a2ui::check(args["text"].as_str().unwrap_or_default(), &before) {
        huntaway_a2ui::Checked::Drawn { blocks, surfaces } => json!({"ok": true, "blocks": blocks, "surfaces": surfaces}),
        huntaway_a2ui::Checked::Failed { block, error } => json!({"ok": false, "block": block, "error": error}),
    })
}

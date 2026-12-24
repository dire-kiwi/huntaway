//! `suggest_task_actions`: what the profile's assistant suggests doing with tasks.

use serde_json::{Value, json};

use super::reach::Reach;
use super::{assistant_of, look};
use crate::app::App;
use crate::assistant::suggestions;
use crate::contract::types::{TaskSuggestion, TaskSuggestions};
use crate::mcp::{Caller, Told, no};
use crate::platform::time;
use crate::profiles;

const POSTED: &str = "The board shows your suggestions as a card in the assistant's thread; the user picks on each task when they're ready, and the board does it. You aren't told what they pick. End your turn now with a short summary of what you suggested.";

pub fn post(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let (_, own) = caller.local("suggest_task_actions")?;
    let (assistant, rows) = look(app, |c| {
        let assistant = assistant_of(c, own)?;
        let assistant = assistant.ok_or_else(|| no("suggest_task_actions is the profile's assistant's: only it and its routines' threads can use it."))?;
        let reach = Reach::of(c, app, caller);
        let mut rows: Vec<TaskSuggestion> = vec![];
        for given in args["suggestions"].as_array().into_iter().flatten() {
            let name = given["task"].as_str().unwrap_or_default();
            let task = reach.task(name.trim(), None).map_err(|e| match e.not_found {
                true => no(format!("task {name}: not on a board on this host you can use (suggestions are for this host's tasks)")),
                false => no(format!("task {name}: {}", e.message)),
            })?;
            if rows.iter().any(|r| r.task_id == task.id) {
                return Err(no(format!("task {name} is suggested twice: give it one row")));
            }
            let board = profiles::get(c, &task.profile_id)?.filter(|b| !caller.is_own(b));
            let text = |k: &str| given[k].as_str().map(str::to_owned);
            let row = TaskSuggestion {
                key: board.map_or_else(|| task.key.clone(), |b| format!("{}:{}", b.name, task.key)),
                task_id: task.id,
                title: task.title,
                reason: text("reason").unwrap_or_default(),
                actions: serde_json::from_value(given["actions"].clone()).unwrap_or_default(),
                remind_at: text("remind_at"),
                message: text("message"),
                outcome: None,
            };
            rows.push(suggestions::row(row, time::now_ms()).map_err(no)?);
        }
        Ok((assistant, rows))
    })?;
    let count = rows.len();
    let card = TaskSuggestions { title: suggestions::title(args["title"].as_str()), suggestions: rows };
    app.tx(|t| suggestions::post(t, &assistant, &card))?;
    Ok(json!({"ok": true, "count": count, "note": POSTED}))
}

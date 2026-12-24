//! `request_connection`: what the profile's assistant asks the user to connect.

use serde_json::{Value, json};

use super::{assistant_of, trimmed};
use crate::app::App;
use crate::assistant::connections as cards;
use crate::mcp::{Caller, Told, no};
use crate::platform::row::Cols;
use crate::runs::run;
use crate::threads::readers;

pub async fn request(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let (run, task) = caller.local("request_connection")?;
    if app.read(|t| assistant_of(t, task))?.is_none() {
        return Err(no("request_connection is the profile's assistant's: only it and its routines' threads can use it."));
    }
    let reason = trimmed(args, "reason").ok_or_else(|| no("request_connection needs a reason"))?;
    let kind = args["connection"].as_str().unwrap_or(cards::GOOGLE);
    let now = cards::state(app, &task.profile_id).await;
    if now.connected {
        let note = cards::already_connected(kind, now.account.as_deref());
        return Ok(json!({"ok": true, "connected": true, "account": now.account, "note": note}));
    }
    let asked = app.read(|t| run.write_no.map_or(Ok(None), |n| readers::user_message(t, &task.id, n)))?;
    if asked.is_some_and(|m| m.meta.routine) {
        let note = cards::unattended(kind, now.problem.as_deref());
        return Ok(json!({"ok": false, "connected": false, "problem": now.problem, "note": note}));
    }
    app.tx(|t| {
        run::update(t, &run.id, &Cols::new().set("attention", cards::attention_of(kind)))?;
        cards::ask(t, &task.id, &caller.call, kind, &reason, now.problem.as_deref())
    })?;
    Ok(json!({"ok": true, "connected": false, "problem": now.problem, "note": cards::ASKED}))
}

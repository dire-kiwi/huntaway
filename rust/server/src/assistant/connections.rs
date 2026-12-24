//! What the assistant asks the user to connect: a card in its thread, settled when it is connected or skipped.

use std::collections::HashMap;

use rusqlite::Connection;
use serde_json::{Value, json};

use super::google;
use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::error::{Error, Res, conflict, not_found};
use crate::permissions::questions::{self, How, QUESTION_ID};
use crate::platform::db::Tx;
use crate::platform::row::Rows;
use crate::platform::text::secs;
use crate::runs;
use crate::runs::queue::Outgoing;
use crate::tasks::repo;
use crate::threads::{self, store};
use crate::warn;

/// There is one kind for now.
pub const GOOGLE: &str = "google";
fn label(kind: &str) -> &str {
    if kind == GOOGLE { "Google" } else { kind }
}

/// Whether it is connected now, which asks Google.
pub async fn state(app: &Inner, profile: &str) -> ConnectionState {
    match google::status(app, profile, true).await {
        Ok(st) => {
            let connected = st.connected && st.verified != Some(false);
            let problem = st.problem.or(st.verify_error).filter(|_| !connected);
            ConnectionState { connected, account: st.account.filter(|_| connected), problem }
        }
        Err(Error::Conflict { detail, .. }) => ConnectionState { problem: Some(detail), ..ConnectionState::default() },
        Err(_) => ConnectionState { problem: Some("this profile isn't on this host".into()), ..ConnectionState::default() },
    }
}

pub fn attention_of(kind: &str) -> String {
    format!("Connect {}", label(kind))
}
/// Puts the card in the thread, once for a call.
pub fn ask(t: &Tx<'_>, task: &str, call: &str, kind: &str, reason: &str, problem: Option<&str>) -> Res<()> {
    if store::asked_in(t, task, call)? {
        return Ok(());
    }
    let question = json!({"id": QUESTION_ID, "question": attention_of(kind), "options": [{"label": "Skip"}], "multi_select": false, "allow_other": false});
    let metadata = json!({"connection": kind, "reason": reason, "problem": problem, "call_id": call});
    threads::open_request(t, task, json!({"type": "question", "questions": [question], "metadata": metadata})).map(drop)
}

/// How a card is settled, and what the agent is told.
struct Settled {
    resolution: Value,
    text: String,
}
fn connected(kind: &str, account: Option<&str>) -> Settled {
    let mut answers = json!({QUESTION_ID: ["connected"]});
    if let Some(account) = account {
        answers["account"] = json!([account]);
    }
    let message = account.map_or_else(|| "Connected".into(), |a| format!("Connected as {a}"));
    let who = account.map(|a| format!(" (as {a})")).unwrap_or_default();
    let text = format!("{} is connected now{who}. Carry on with what you were doing.", label(kind));
    Settled { resolution: json!({"outcome": "answer", "answers": answers, "message": message}), text }
}
fn skipped(kind: &str) -> Settled {
    let text = format!("The user skipped connecting {}. Carry on without it.", label(kind));
    Settled { resolution: json!({"outcome": "answer", "answers": {QUESTION_ID: ["skipped"]}, "message": "Skipped"}), text }
}

fn closed() -> Error {
    conflict(ConflictReason::NotPending, "this card has been settled already")
}
fn has_moved_on(c: &Connection, task: &str, id: &str) -> Res<bool> {
    let asked = c.one::<i64>("SELECT write_no FROM thread_requests WHERE task_id = ? AND id = ?", [task, id])?;
    asked.map_or(Ok(false), |n| store::moved_on(c, task, n))
}
fn check_open(c: &Connection, task: &str, card: &Value) -> Res<()> {
    if !store::is_open(card) {
        return Err(closed());
    }
    if has_moved_on(c, task, card["id"].as_str().unwrap_or_default())? {
        return Err(conflict(ConflictReason::MovedOn, "the conversation has moved on since this was asked"));
    }
    Ok(())
}
fn open_card(app: &Inner, task: &str, id: &str) -> Res<(Task, String, Value)> {
    app.read(|t| {
        let of = repo::need(t, task)?;
        let card = store::request(t, task, id)?.filter(|r| r["type"] == "question");
        let kind = card.as_ref().and_then(|c| c["metadata"]["connection"].as_str()).filter(|k| *k == GOOGLE).map(str::to_owned);
        let (card, kind) = card.zip(kind).ok_or_else(|| not_found("connection card", id))?;
        check_open(t, task, &card)?;
        Ok((of, kind, card))
    })
}
async fn settle(app: &App, task: &str, card: &Value, how: Settled) -> Res<Task> {
    let id = card["id"].as_str().unwrap_or_default();
    if !app.tx(|t| threads::resolve_request(t, task, id, &how.resolution))? {
        return Err(closed());
    }
    match runs::send(app, task, Outgoing { text: how.text, source: "board", ..Outgoing::default() }).await {
        Ok(sent) => {
            app.tx(|t| questions::settle(t, task, How::Replied))?;
            Ok(sent)
        }
        Err(e) => {
            // It can be settled again.
            app.tx(|t| threads::open_request(t, task, card.clone()))?;
            Err(e)
        }
    }
}

/// Looks again whether it is connected, and settles the card when it is.
pub async fn check(app: &App, task: &str, id: &str) -> Res<ConnectionState> {
    let (of, kind, card) = open_card(app, task, id)?;
    let now = state(app, &of.profile_id).await;
    if now.connected {
        settle(app, task, &card, connected(&kind, now.account.as_deref())).await?;
    }
    Ok(now)
}
pub async fn skip(app: &App, task: &str, id: &str) -> Res<Task> {
    let (_, kind, card) = open_card(app, task, id)?;
    settle(app, task, &card, skipped(&kind)).await
}

/// Settles the open cards of what is connected by now; how many.
pub async fn sweep(app: &App) -> Res<usize> {
    let open = app.read(|t| store::open_connections(t))?;
    let mut known: HashMap<String, ConnectionState> = HashMap::new();
    let mut settled = 0;
    for (task, card) in open {
        let Some(profile) = app.read(|t| repo::get(t, &task))?.map(|t| t.profile_id) else { continue };
        let id = card["id"].as_str().unwrap_or_default();
        if app.read(|t| has_moved_on(t, &task, id))? {
            let gone = json!({"outcome": "cancel", "message": "Expired: the conversation moved on before it was settled"});
            app.tx(|t| threads::resolve_request(t, &task, id, &gone))?;
            continue;
        }
        if !known.contains_key(&profile) {
            known.insert(profile.clone(), state(app, &profile).await);
        }
        let Some(now) = known.get(&profile).filter(|s| s.connected) else { continue };
        if app.read(|t| check_open(t, &task, &card)).is_ok() && settle(app, &task, &card, connected(GOOGLE, now.account.as_deref())).await.is_ok() {
            settled += 1;
        }
    }
    Ok(settled)
}
pub async fn sweeping(app: App) -> Res<()> {
    loop {
        if let Err(e) = sweep(&app).await {
            warn!("assistant", "checking connections failed: {e}");
        }
        tokio::time::sleep(secs(30)).await;
    }
}

/// What `request_connection` answers its agent.
pub const ASKED: &str = "The user is shown a card asking them to connect it, with your reason. End your turn now, saying briefly what you need it for; \
you'll get a message when it's connected (carry on then) or when they skip it (carry on without it).";
pub fn already_connected(kind: &str, account: Option<&str>) -> String {
    let who = account.map(|a| format!(" as {a}")).unwrap_or_default();
    format!(
        "{} is connected{who}: no card was needed. If one of its tools failed, try it again; if it fails the same way, tell the user what it said.",
        label(kind)
    )
}
pub fn unattended(kind: &str, problem: Option<&str>) -> String {
    let (what, why) = (label(kind), problem.map(|p| format!(" ({p})")).unwrap_or_default());
    format!(
        "{what} isn't connected{why}, and nobody is there to connect it during a routine's run, so no card was put up. Carry on without it, \
         and say in your report that {what} isn't connected and that the user can set it up in Settings → Assistant → {what}."
    )
}

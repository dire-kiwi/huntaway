//! Threads (docs/plan/08-threads.md): what is said and done in a task, by whom, and who is told of it. What writes to a
//! thread runs in a transaction, and is told once that is committed.

pub mod keyless;
pub mod live;
pub mod readers;
pub mod store;

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::app::App;
use crate::contract::types::{Agent, PermissionMode, Task, Todo, TodoStatus};
use crate::error::{Error, Res, not_found};
use crate::platform::db::Tx;
use crate::platform::{text::secs, time};
use crate::rpc::{Answer, stream};
use crate::tasks::repo::{self, Edit, put};
use store::{Meta, Metas, Written, text, write_id};

/// A thread's todos after these items: none when the last list is all done, nothing when none of them is a list.
fn todos_after(items: &[Value]) -> Option<Vec<Todo>> {
    let list =
        items.iter().rfind(|i| text(i, "type") == "tool_call" && text(i, "kind") == "todo" && text(i, "status") == "completed" && i["parent_id"].is_null())?;
    let todos: Vec<Todo> = serde_json::from_value(list["todos"].clone()).unwrap_or_default();
    Some(if todos.iter().all(|t| t.status == TodoStatus::Completed) { vec![] } else { todos })
}

fn after(t: &Tx<'_>, task: &str, saved: &[Value], at: &str) -> Res<()> {
    let mut touched = vec![];
    for e in saved {
        match text(e, "type") {
            "item.added" => touched.push(e["item"].clone()),
            "item.updated" if e["patch"].get("todos").is_some() || e["patch"].get("status").is_some() => {
                touched.extend(store::item(t, task, text(e, "item_id"))?.map(|e| e.item));
            }
            _ => {}
        }
    }
    if let Some(todos) = todos_after(&touched)
        && let Some(before) = repo::get(t, task)?
        && before.todos != todos
    {
        let mut edit = Edit::of(&before);
        put!(edit.todos = todos);
        repo::commit(t, task, &edit, at)?;
    }
    t.say(task, saved);
    Ok(())
}

fn keyless(t: &Tx<'_>, task: &str, written: &mut Written) -> Res<()> {
    let mut calls: HashMap<String, Value> = HashMap::new();
    for e in &mut written.events {
        match text(e, "type") {
            "item.added" if text(&e["item"], "type") == "tool_call" => {
                let item = &e["item"];
                let call = json!({"name": item["name"], "server": item.get("server")});
                calls.insert(text(item, "id").to_owned(), call.clone());
                if keyless::holds(&call) {
                    keyless::without(text(&call, "name"), &mut e["item"]);
                }
            }
            "item.updated" if e["patch"].get("input").is_some() || e["patch"].get("result").is_some() => {
                let id = text(e, "item_id").to_owned();
                if !calls.contains_key(&id)
                    && let Some(found) = store::item(t, task, &id)?.filter(|e| e.kind() == "tool_call")
                {
                    calls.insert(id.clone(), json!({"name": found.item["name"], "server": found.item.get("server")}));
                }
                if let Some(call) = calls.get(&id).filter(|c| keyless::holds(c)) {
                    keyless::without(text(call, "name"), &mut e["patch"]);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn commit(t: &Tx<'_>, task: &str, mut written: Written, at: &str, write_no: Option<i64>) -> Res<Vec<Value>> {
    keyless(t, task, &mut written)?;
    let saved = store::append(t, task, &written, at, write_no)?;
    if !saved.is_empty() {
        after(t, task, &saved, at)?;
    }
    Ok(saved)
}

fn check(t: &Tx<'_>, task: &str) -> Res<()> {
    if repo::exists(t, task)? { Ok(()) } else { Err(not_found("task", task)) }
}

/// Writes to the thread under a number of its own, which `make` is given with the time.
pub fn write(t: &Tx<'_>, task: &str, make: impl FnOnce(i64, &str) -> Written) -> Res<(i64, Vec<Value>)> {
    check(t, task)?;
    let n = store::next_write_no(t)?;
    let at = time::now();
    let saved = commit(t, task, make(n, &at), &at, Some(n))?;
    Ok((n, saved))
}

/// Adds what an agent did, with no number.
pub fn append(t: &Tx<'_>, task: &str, written: Written) -> Res<Vec<Value>> {
    check(t, task)?;
    commit(t, task, written, &time::now(), None)
}

pub fn user_message(t: &Tx<'_>, task: &str, said: &str, meta: Meta, steered: bool) -> Res<i64> {
    let (n, _) = write(t, task, |n, at| {
        let mut item = json!({"id": write_id(n), "type": "user_message", "text": said, "created_at": at});
        if steered {
            item["steered"] = json!(true);
        }
        if meta.auto {
            item["metadata"] = json!({"auto": true});
        }
        let mut out = Written::default();
        out.add(item);
        if meta != Meta::default() {
            out.metas = Metas::from([(write_id(n), meta)]);
        }
        out
    })?;
    Ok(n)
}

fn note(t: &Tx<'_>, task: &str, level: &str, said: &str, more: &[(&str, Value)]) -> Res<i64> {
    let (n, _) = write(t, task, |n, at| {
        let mut item = json!({"id": write_id(n), "type": "notice", "level": level, "text": said, "created_at": at});
        for (k, v) in more {
            item[*k] = v.clone();
        }
        let mut out = Written::default();
        out.add(item);
        out
    })?;
    Ok(n)
}

/// A line of the board's own: `level` is `info`, `warning` or `error`.
pub fn notice(t: &Tx<'_>, task: &str, level: &str, said: &str) -> Res<i64> {
    note(t, task, level, said, &[])
}
pub fn notice_with(t: &Tx<'_>, task: &str, level: &str, said: &str, detail: &str) -> Res<i64> {
    note(t, task, level, said, &[("detail", json!(detail))])
}
/// A routine's report, unread until it is marked read.
pub fn report(t: &Tx<'_>, task: &str, level: &str, said: &str, metadata: Value) -> Res<i64> {
    note(t, task, level, said, &[("code", json!("routine_report")), ("metadata", metadata)])
}
/// A card the board draws from its metadata; answers the item's id.
pub fn card(t: &Tx<'_>, task: &str, code: &str, said: &str, metadata: Value) -> Res<String> {
    note(t, task, "info", said, &[("code", json!(code)), ("metadata", metadata)]).map(write_id)
}

pub fn update_item(t: &Tx<'_>, task: &str, id: &str, patch: Value) -> Res<()> {
    check(t, task)?;
    if store::item(t, task, id)?.is_some() {
        let mut out = Written::default();
        out.change(id, patch);
        commit(t, task, out, &time::now(), None)?;
    }
    Ok(())
}

/// Asks the user something: `request` without its id, unless it has one already.
pub fn open_request(t: &Tx<'_>, task: &str, mut request: Value) -> Res<i64> {
    let (n, _) = write(t, task, |n, at| {
        if request["id"].is_null() {
            request["id"] = json!(write_id(n));
        }
        if request["created_at"].is_null() {
            request["created_at"] = json!(at);
        }
        vec![json!({"type": "request.opened", "request": request})].into()
    })?;
    Ok(n)
}

pub fn not_open(task: &str, request: &str) -> Error {
    Error::Tagged(json!({"_tag": "RequestNotOpen", "task_id": task, "request_id": request, "reason": "this request is no longer open"}))
}
/// Answers false when it was closed already, or isn't there.
pub fn resolve_request(t: &Tx<'_>, task: &str, id: &str, resolution: &Value) -> Res<bool> {
    check(t, task)?;
    if !store::request(t, task, id)?.as_ref().is_some_and(store::is_open) {
        return Ok(false);
    }
    let event = json!({"type": "request.resolved", "request_id": id, "resolution": resolution});
    commit(t, task, vec![event].into(), &time::now(), None)?;
    Ok(true)
}

fn config_agent(t: &Tx<'_>, id: &str) -> Res<Option<Agent>> {
    Ok(crate::profiles::configs::get(t, id)?.map(|c| c.agent))
}
/// Which agent a thread's is: its config's, or the first its project or profile has.
pub fn agent_of(t: &Tx<'_>, task: &Task) -> Res<Agent> {
    if let Some(own) = &task.claude_config_id {
        if let Some(agent) = config_agent(t, own)? {
            return Ok(agent);
        }
    } else if task.session_id.is_some() {
        return Ok(Agent::Claude);
    }
    let first = repo::configs(t, &task.profile_id, task.project_id.as_deref())?.into_iter().next();
    Ok(match first {
        Some(id) => config_agent(t, &id)?.unwrap_or(Agent::Claude),
        None => Agent::Claude,
    })
}

/// A permission mode as the threads have it, which is each agent's.
pub fn mode_name(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Default => "default",
        PermissionMode::AcceptEdits => "accept_edits",
        PermissionMode::Auto => "auto",
        PermissionMode::Plan => "plan",
        PermissionMode::DontAsk => "dont_ask",
        PermissionMode::BypassPermissions => "bypass",
    }
}

fn thread_of(t: &Tx<'_>, task: &Task, asks: bool) -> Res<Value> {
    let status = if !task.running {
        "idle"
    } else if asks {
        "waiting"
    } else {
        "running"
    };
    let mut out = json!({
        "id": task.id, "harness": agent_of(t, task)?, "status": status, "title": task.title, "created_at": task.created_at, "updated_at": task.updated_at,
    });
    let mut given = |key: &str, value: Value| {
        if !value.is_null() {
            out[key] = value;
        }
    };
    given("model", json!(task.model));
    given("effort", json!(task.effort));
    given("permission_mode", json!(task.permission_mode.map(mode_name)));
    given("cwd", json!(task.worktree_path));
    given("session_id", json!(task.session_id));
    Ok(out)
}

/// What someone who starts to watch is told first, and up to where that goes.
fn head(app: &App, id: &str, limit: i64, since: Option<i64>) -> Res<(Vec<Value>, i64)> {
    app.read(|t| {
        let task = repo::need(t, id)?;
        let preview = app.live.preview_of(id);
        let seq = store::seq(t, id)?;
        if let Some(since) = since.filter(|s| *s <= seq)
            && let Some(mut replay) = store::events_after(t, id, since)?
        {
            if let Some(p) = preview {
                replay.push(json!({"type": "preview", "thread_id": id, "seq": seq, "item_id": p.item_id, "offset": 0, "text": p.text}));
            }
            return Ok((replay, seq));
        }
        let mut state = store::window(t, id, limit)?;
        let asks = state["requests"].as_array().is_some_and(|all| all.iter().any(store::is_open));
        state.insert("type".into(), json!("snapshot"));
        state.insert("thread".into(), thread_of(t, &task, asks)?);
        state.insert("preview".into(), json!(preview.map(|p| p.wire())));
        Ok((vec![Value::Object(state)], seq))
    })
}

pub fn watch(app: &App, id: String, limit: i64, since: Option<i64>) -> Answer {
    let app = app.clone();
    stream(async move |out| {
        let mut live = app.live.watch(&id);
        let (first, mut seq) = match head(&app, &id, limit, since) {
            Ok(head) => head,
            Err(e) => {
                let _ = out.send(Err(e)).await;
                return;
            }
        };
        for message in first {
            if out.send(Ok(message)).await.is_err() {
                return;
            }
        }
        while let Some(message) = live.recv().await {
            let mut new = vec![];
            let mut next = Some(message);
            while let Some(message) = next.take() {
                let at = message["seq"].as_i64().unwrap_or_default();
                if text(&message, "type") == "preview" {
                    new.push(message);
                } else if at > seq {
                    seq = at;
                    new.push(message);
                }
                next = live.try_recv().ok();
            }
            for message in live::joined(new) {
                if out.send(Ok(message)).await.is_err() {
                    return;
                }
            }
        }
    })
}

pub fn page(app: &App, id: &str, before: i64, limit: i64) -> Res<Value> {
    app.read(|t| {
        check(t, id)?;
        store::page(t, id, before, limit)
    })
}

/// More of what the thread's agent is writing, for those who watch it.
pub fn preview(app: &App, task: &str, more: &str) {
    if more.is_empty() {
        return;
    }
    let seq = if app.live.watchers(task) == 0 { 0 } else { app.read(|t| store::seq(t, task)).unwrap_or_default() };
    app.live.preview(&app.events.boot, task, more, || seq);
}

/// Forgets events that are too old to come back to, now and every hour.
pub async fn pruning(app: App) -> Res<()> {
    loop {
        app.tx(|t| store::prune(t, &store::keep_from(&time::now())))?;
        tokio::time::sleep(secs(3600)).await;
    }
}

#[cfg(test)]
mod tests;

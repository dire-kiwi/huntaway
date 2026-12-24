//! The assistant's tools for what it keeps track of for the user.

use serde_json::{Map, Value, json};

use super::reach::Reach;
use super::{agent, assistant_of, look, trimmed};
use crate::app::App;
use crate::assistant::tracked::{self, Change, Link};
use crate::contract::types::{Status, TrackedItem};
use crate::mcp::{Caller, Told, ToolError, across, missing, no};
use crate::platform::text::uuid;
use crate::platform::time;
use crate::profiles;
use crate::tasks::lanes::is_merged;
use crate::tasks::repo::{Edit, put};
use crate::tasks::{self, repo};

const NOT_THE_ASSISTANT: &str =
    "Tracked work is the profile's assistant's: only it and its routines' threads can use track_work, untrack_work and list_tracked_work.";

fn owner(app: &App, caller: &Caller) -> Told<String> {
    let (_, own) = caller.local("track_work")?;
    look(app, |c| assistant_of(c, own)?.ok_or_else(|| no(NOT_THE_ASSISTANT)))
}
/// A task on another host's board, as that host tells of it.
async fn elsewhere(app: &App, caller: &Caller, name: &str, here: ToolError) -> Told<Value> {
    let found = across::run(app, caller, "get_task", json!({"task_id": name}), None, false, async |_| Err(here)).await?;
    let is_task = ["id", "key", "title", "status"].iter().all(|k| found[*k].is_string());
    if is_task { Ok(found) } else { Err(no(format!("task {name}: not a task"))) }
}
/// The task an item follows, as it is now.
async fn followed(app: &App, caller: &Caller, id: &str) -> Told<Value> {
    let here = look(app, |c| {
        let Some(task) = repo::get(c, id)? else { return Ok(None) };
        let reach = Reach::of(c, app, caller);
        let mine = reach.boards()?.iter().any(|b| b.id == task.profile_id);
        let told = || json!({"key": task.key, "title": task.title, "status": task.status, "resolution": task.resolution, "merged": is_merged(&task), "pr_url": task.pr_url});
        Ok(Some(if mine { told() } else { Value::Null }))
    })?;
    if let Some(here) = here {
        return Ok(here);
    }
    let there = elsewhere(app, caller, id, missing(format!("task {id}"))).await;
    Ok(there
        .map_or(Value::Null, |v| json!({"key": v["key"], "title": v["title"], "status": v["status"], "resolution": v["resolution"], "pr_url": v["pr_url"]})))
}
async fn told(app: &App, caller: &Caller, item: &TrackedItem) -> Told<Value> {
    let mut out: Map<String, Value> = serde_json::to_value(item).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default();
    let linked = match &item.task_id {
        Some(id) => Some(followed(app, caller, id).await?),
        None => None,
    };
    let status = tracked::effective(item.status, linked.as_ref().and_then(|l| Status::read(l["status"].as_str()?)));
    if status != item.status {
        out.insert("own_status".into(), json!(item.status));
    }
    out.insert("status".into(), json!(status));
    if let Some(linked) = linked {
        out.insert("task".into(), linked);
    }
    Ok(out.into())
}
fn items(app: &App, assistant: &str) -> Told<Vec<TrackedItem>> {
    look(app, |c| Ok(repo::get(c, assistant)?.map(|t| t.tracked).unwrap_or_default()))
}

async fn link(app: &App, caller: &Caller, name: &str) -> Told<Option<Link>> {
    if name.is_empty() {
        return Ok(None);
    }
    let here = look(app, |c| {
        let task = Reach::of(c, app, caller).task(name, None)?;
        let board = profiles::get(c, &task.profile_id)?.filter(|b| !caller.is_own(b));
        Ok(Link { task_key: board.map_or_else(|| task.key.clone(), |b| format!("{}:{}", b.name, task.key)), task_id: task.id })
    });
    let of = |e: ToolError| no(format!("task {name}: {}", e.message));
    let here = match here {
        Err(e) if e.not_found => e,
        done => return done.map(Some).map_err(of),
    };
    let there = elsewhere(app, caller, name, here).await.map_err(of)?;
    let text = |k: &str| there[k].as_str().unwrap_or_default().to_owned();
    let board = there["profile"].as_str().filter(|p| *p != caller.profile);
    Ok(Some(Link { task_id: text("id"), task_key: board.map_or_else(|| text("key"), |b| format!("{b}:{}", text("key"))) }))
}

/// Changes the list, unless its change says why not.
async fn change<T>(app: &App, caller: &Caller, assistant: &str, f: impl FnOnce(&mut Vec<TrackedItem>) -> Result<T, String>) -> Told<T> {
    let mut outcome = Err("the assistant is gone".to_owned());
    let done = tasks::change(app, assistant, agent(caller), |t| {
        let mut list = t.tracked.clone();
        outcome = f(&mut list);
        let mut edit = Edit::of(t);
        if outcome.is_ok() && list != t.tracked {
            put!(edit.tracked = list);
        }
        Some(edit).filter(|e| !e.is_empty())
    });
    tasks::unless_gone(done.await)?;
    outcome.map_err(no)
}

pub async fn track(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let assistant = owner(app, caller)?;
    let text = |k: &str| args[k].as_str().map(str::to_owned);
    let link = match args["task"].as_str() {
        Some(name) => Some(link(app, caller, name.trim()).await?),
        None => None,
    };
    let status = serde_json::from_value(args["status"].clone()).ok();
    let wanted = Change { id: trimmed(args, "id"), title: text("title"), note: text("note"), status, url: text("url"), link };
    let item = change(app, caller, &assistant, |list| tracked::track(list, &wanted, &uuid()[..8], &time::now())).await?;
    let item = told(app, caller, &item).await?;
    Ok(json!({"item": item, "note": "The board shows it in the assistant's details. Keep it up to date with track_work and its id."}))
}

pub async fn untrack(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let assistant = owner(app, caller)?;
    let mut ids: Vec<String> = args["ids"].as_array().into_iter().flatten().filter_map(|i| i.as_str().map(str::to_owned)).collect();
    if args["done"] == true {
        for item in items(app, &assistant)? {
            if told(app, caller, &item).await?["status"] == "done" {
                ids.push(item.id);
            }
        }
    } else if ids.is_empty() {
        return Err(no("give the ids of the items to remove, or done: true for the done ones"));
    }
    let removed = change(app, caller, &assistant, |list| {
        let before = list.len();
        list.retain(|i| !ids.contains(&i.id));
        Ok(before - list.len())
    });
    let removed = removed.await?;
    Ok(json!({"removed": removed, "left": items(app, &assistant)?.len()}))
}

pub async fn list(app: &App, caller: &Caller) -> Told<Value> {
    let mut out = vec![];
    for item in items(app, &owner(app, caller)?)? {
        out.push(told(app, caller, &item).await?);
    }
    Ok(json!({"items": out}))
}

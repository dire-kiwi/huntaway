//! The tools about the board's tasks.

use std::collections::HashSet;

use jiff::tz::TimeZone;
use serde_json::{Map, Value, json};

use super::reach::Reach;
use super::task_json::{FIELD_LIMIT, Teller, field, overview};
use super::task_model::{self, Existing, Target};
use super::{agent, asker, given, held_by_hops, held_by_own, look, next_hops, too_many_hops};
use crate::app::App;
use crate::contract::types::*;
use crate::error::Error;
use crate::mcp::{Caller, Told, missing, no};
use crate::permissions::changes::{self, Deletion};
use crate::platform::time;
use crate::profiles::configs;
use crate::projects;
use crate::runs::queue::Outgoing;
use crate::runs::{self, run};
use crate::tasks::lanes::{is_merged, reaching};
use crate::tasks::{self, checks, kind, pens, reminders, repo};

const NOT_STARTED: &str = "The task wasn't started: this host can't run agents (it has no claude or codex CLI, or no ia-shim).";

fn is_number(v: &Value) -> Option<usize> {
    v.as_u64().and_then(|n| usize::try_from(n).ok()).or_else(|| v.as_f64().map(|n| n as usize))
}
fn summarize(app: &App, caller: &Caller, t: &Task) -> Told<Map<String, Value>> {
    look(app, |c| Ok(Teller::new(&Reach::of(c, app, caller)).summarize(t)?))
}

fn not_a_subproject(reach: &Reach<'_>, name: &str, profile: Option<&str>) -> Told<Value> {
    reach.task(name, profile)?;
    Err(no(format!("{name} is not a subproject")))
}
/// The pen whose thread calls, when it names no other board.
fn own_pen(reach: &Reach<'_>, profile: Option<&str>) -> Told<Option<Pen>> {
    let thread = reach.caller.task().filter(|t| profile.is_none() && t.task_type == Some(TaskType::Pen));
    let Some(thread) = thread else { return Ok(None) };
    Ok(pens::all(reach.c)?.into_iter().find(|p| p.thread_id.as_ref() == Some(&thread.id)))
}

pub fn list(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    look(app, |c| {
        let reach = &Reach::of(c, app, caller);
        let (profile, project, sub) = (given(args, "profile"), given(args, "project_id"), given(args, "subproject"));
        if let Some(sub) = sub.filter(|s| *s != "all" && *s != "none") {
            return not_a_subproject(reach, sub, profile);
        }
        let own = own_pen(reach, profile)?.filter(|_| project.is_none() && sub.is_none()).map(|p| p.id);
        let pen = given(args, "pen").or(own.as_deref());
        let own_project = caller.task().and_then(|t| t.project_id.as_deref()).filter(|_| pen.is_none() && profile.is_none());
        let mut found: Vec<Task> = vec![];
        match project.or(own_project).filter(|p| *p != "all") {
            Some(project) => found = repo::project_tasks(c, &reach.project(project, profile)?.id)?,
            None => {
                for b in reach.own_boards(profile)? {
                    let archived: HashSet<String> =
                        projects::repo::of_profile(c, &b.id)?.into_iter().filter(|p| p.archived_at.is_some()).map(|p| p.id).collect();
                    let include_assistant = Some(args["include_assistant"] == true && caller.is_own(&b));
                    let all = repo::list(c, &TaskFilter::ByProfile { profile_id: b.id, include_assistant })?;
                    found.extend(all.into_iter().filter(|t| t.project_id.as_ref().is_none_or(|p| !archived.contains(p))));
                }
            }
        }
        match pen {
            None => {}
            Some(pen) if pen.eq_ignore_ascii_case("none") => found.retain(|t| t.pen_id.is_none()),
            Some(pen) => {
                let mut ids = HashSet::new();
                for b in reach.pick_boards(profile)? {
                    let named = pens::get(c, pen)?.map_or_else(|| pens::by_name(c, &b.id, pen), |p| Ok(Some(p)))?;
                    ids.extend(named.filter(|p| p.profile_id == b.id).map(|p| p.id));
                }
                if ids.is_empty() {
                    return Err(missing(format!("pen {pen}")));
                }
                found.retain(|t| t.pen_id.as_ref().is_some_and(|p| ids.contains(p)));
            }
        }
        if let Some(status) = given(args, "status") {
            found.retain(|t| t.status.as_str() == status);
        }
        let teller = Teller::new(reach);
        Ok(found.iter().map(|t| teller.summarize(t).map(Value::from)).collect::<crate::error::Res<Value>>()?)
    })
}

fn details(app: &App, caller: &Caller, args: &Value) -> Told<Map<String, Value>> {
    look(app, |c| {
        let reach = &Reach::of(c, app, caller);
        let task = reach.task(args["task_id"].as_str().unwrap_or_default(), given(args, "profile"))?;
        Ok(Teller::new(reach).details(&task)?)
    })
}
pub fn get(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    Ok(overview(&details(app, caller, args)?))
}
pub fn get_field(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let (offset, limit) = (is_number(&args["offset"]).unwrap_or(0), is_number(&args["limit"]).unwrap_or(FIELD_LIMIT));
    field(&details(app, caller, args)?, args["field"].as_str().unwrap_or_default(), offset, limit)
}

/// The star and the reminder a call gives, as the change they are.
fn marks(args: &Value) -> Told<Map<String, Value>> {
    let mut marks = Map::new();
    for name in ["starred", "reminder"] {
        if !args[name].is_null() {
            marks.insert(name.into(), args[name].clone());
        }
    }
    if let Some(at) = args["remind_at"].as_str() {
        let at = reminders::time_of(at, time::now_ms(), &TimeZone::system()).ok_or_else(|| no(reminders::BAD))?;
        marks.insert("remind_at".into(), at.into());
    }
    Ok(marks)
}
fn read<T: serde::de::DeserializeOwned>(fields: Map<String, Value>) -> Told<T> {
    serde_json::from_value(fields.into()).map_err(|e| no(format!("those arguments don't read: {e}")))
}
fn copy(args: &Value, names: &[&str], to: &mut Map<String, Value>) {
    for name in names.iter().filter(|n| !args[**n].is_null()) {
        to.insert((*name).into(), args[*name].clone());
    }
}
/// The tasks and the target that a call names, by their ids.
fn links(reach: &Reach<'_>, args: &Value, profile: Option<&str>, to: &mut Map<String, Value>) -> Told<()> {
    if let Some(list) = args["depends_on"].as_array() {
        let ids = list.iter().map(|d| Ok(Value::from(reach.task(d.as_str().unwrap_or_default(), profile)?.id))).collect::<Told<Vec<_>>>()?;
        to.insert("depends_on".into(), ids.into());
    }
    if let Some(into) = args["merges_into"].as_str().map(str::trim) {
        let id = if into.is_empty() { None } else { Some(reach.task(into, profile)?.id) };
        to.insert("merges_into".into(), json!(id));
    }
    Ok(())
}
/// Starts a task's agent for another: what the board says instead, when it doesn't.
async fn start(app: &App, caller: &Caller, task: &mut Task, held: &str, refused: impl FnOnce(&Error) -> Option<String>) -> Told<Option<String>> {
    if look(app, |c| Ok(held_by_hops(c, caller, task)?))? {
        return Ok(Some(too_many_hops(held)));
    }
    match runs::send(app, &task.id, Outgoing { source: "agent", hops: next_hops(caller), ..Outgoing::default() }).await {
        Ok(now) => {
            *task = now;
            Ok(None)
        }
        Err(e) => refused(&e).map(Some).ok_or_else(|| e.into()),
    }
}

/// Where a new task goes: its fields so far, the configs it may have, and whether its profile's.
fn placed(reach: &Reach<'_>, args: &Value) -> Told<(Map<String, Value>, Vec<AgentConfig>)> {
    let (c, profile, sub, project) = (reach.c, given(args, "profile"), given(args, "subproject"), given(args, "project_id"));
    let mut new = Map::new();
    let is_top = sub.is_none_or(|s| s == "none");
    if args["type"] == "scratch" && project.is_none() && is_top {
        let board = reach.pick_boards(profile)?.into_iter().next().ok_or_else(|| missing("your profile's board"))?;
        let configs = task_model::available(c, &board.id, None)?;
        new.extend([("profile_id".into(), board.id.into()), ("task_type".into(), "scratch".into())]);
        return Ok((new, configs));
    }
    if let Some(sub) = sub.filter(|_| !is_top) {
        not_a_subproject(reach, sub, profile)?;
    }
    let project = reach.project_or_own(project, profile)?;
    links(reach, args, profile, &mut new)?;
    copy(args, &["use_worktree", "start_from"], &mut new);
    if !args["type"].is_null() {
        new.insert("task_type".into(), args["type"].clone());
    }
    let configs = task_model::available(c, &project.profile_id, Some(&project.id))?;
    new.insert("project_id".into(), project.id.into());
    Ok((new, configs))
}

pub async fn create(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let starts = args["start"].as_bool().unwrap_or_else(|| matches!(args["status"].as_str(), None | Some("todo" | "in_progress")));
    let marks = marks(args)?;
    checks::reminder(args["reminder"].as_str().map(str::to_owned).as_ref(), given(args, "remind_at").is_some())?;
    let pen = given(args, "pen").map(pens::check_name).transpose()?;
    let (mut new, available) = look(app, |c| placed(&Reach::of(c, app, caller), args))?;
    copy(args, &["title", "description", "effort", "status", "resolution", "labels", "also_in"], &mut new);
    if let Some(pen) = &pen {
        new.insert("pen".into(), pen.clone().into());
    }
    let target = Target { available, caller_config: caller.task().and_then(|t| t.claude_config_id.as_deref()), existing: None };
    let picked = task_model::resolve(app, &target, args["claude_config_id"].as_str(), args["model"].as_str()).await?;
    new.insert("model".into(), json!(picked.model.flatten()));
    if let Some(config) = picked.config {
        new.insert("claude_config_id".into(), config.into());
    }
    let mut task = tasks::create(app, &read(new)?, &agent(caller)).await?;
    if !marks.is_empty() {
        task = tasks::update(app, &task.id, &read(marks)?, &agent(caller)).await?;
    }
    if args["pen"].is_null() && args["also_in"].as_array().is_none_or(Vec::is_empty) {
        let own = look(app, |c| own_pen(&Reach::of(c, app, caller), given(args, "profile")))?;
        if let Some(own) = own.filter(|p| p.profile_id == task.profile_id) {
            let patch = TaskPatch { pen_id: Some(Some(own.id)), ..TaskPatch::default() };
            task = tasks::update(app, &task.id, &patch, &agent(caller)).await?;
        }
    }
    let mut note = None;
    if starts {
        let refused = |e: &Error| match e {
            Error::Unavailable { what, .. } if what == "agents" => Some(NOT_STARTED.to_owned()),
            Error::Conflict { detail, .. } => Some(format!("The task was made, but not started: {detail}")),
            _ => None,
        };
        note = start(app, caller, &mut task, "The task was made, but its agent wasn't started", refused).await?;
    }
    let mut told = summarize(app, caller, &task)?;
    if let Some(note) = note {
        told.insert("note".into(), note.into());
    }
    Ok(told.into())
}

pub async fn update(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let profile = given(args, "profile");
    let mut patch = marks(args)?;
    copy(args, &["title", "description", "pr_url", "preview_url", "start_from", "pen", "status", "resolution", "remerge", "labels"], &mut patch);
    let (found, existing_config, available, busy) = look(app, |c| {
        let reach = &Reach::of(c, app, caller);
        let found = reach.task(args["task_id"].as_str().unwrap_or_default(), profile)?;
        links(reach, args, profile, &mut patch)?;
        let config = found.claude_config_id.as_deref().map_or(Ok(None), |id| configs::get(c, id))?;
        let available = task_model::available(c, &found.profile_id, found.project_id.as_deref())?;
        let busy = found.running || run::has_active(c, &found.id)?;
        Ok((found, config, available, busy))
    })?;
    let existing = Existing { task: &found, config: existing_config, can_switch: found.session_id.is_none() && !busy };
    let caller_config = caller.task().and_then(|t| t.claude_config_id.as_deref());
    let target = Target { available, caller_config, existing: Some(existing) };
    let picked = task_model::resolve(app, &target, args["claude_config_id"].as_str(), args["model"].as_str()).await?;
    if let Some(config) = picked.config {
        patch.insert("claude_config_id".into(), config.into());
    }
    if let Some(model) = picked.model {
        patch.insert("model".into(), json!(model));
    }
    if let Some(effort) = args["effort"].as_str() {
        patch.insert("effort".into(), json!(Some(effort).filter(|e| !e.is_empty())));
    }
    let mut task = tasks::update(app, &found.id, &read(patch)?, &agent(caller)).await?;
    let starts = args["status"] == "in_progress"
        && matches!(found.status, Status::Todo | Status::Backlog)
        && task.kind == TaskKind::Task
        && !kind::of(&task).lasts()
        && task.session_id.is_none()
        && task.status == Status::InProgress
        && !task.waiting
        && caller.task().is_none_or(|own| own.id != task.id)
        && !look(app, |c| Ok(run::has_active(c, &task.id)?))?;
    let mut note = None;
    if starts {
        // On a host that runs no agents the move is all there is to do.
        let refused = |e: &Error| matches!(e, Error::Unavailable { what, .. } if what == "agents").then(String::new);
        note = start(app, caller, &mut task, "It's in in_progress, but its agent wasn't started", refused).await?.filter(|n| !n.is_empty());
    }
    let mut told = summarize(app, caller, &task)?;
    if let Some(project) = task.project_id.as_ref().filter(|_| task.status == Status::Done && !is_merged(&task)) {
        let rows = look(app, |c| Ok(repo::project_tasks(c, project)?))?;
        let waiting: Vec<&str> = reaching(&rows, &task.id).into_iter().map(|t| t.key.as_str()).collect();
        if !waiting.is_empty() {
            note = Some(format!(
                "Tasks merge into this one and aren't done: {}. Their merges wait until the user says where they go now (where this task was going, one of them in its place, or closed too): ask the user with request_user_input, then set merges_into on each with update_task, or leave it to them on the board.",
                waiting.join(", ")
            ));
        }
    }
    if let Some(note) = note {
        told.insert("note".into(), note.into());
    }
    Ok(told.into())
}

pub async fn send(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let too_many = || no(too_many_hops("The message wasn't sent"));
    if held_by_own(caller) {
        return Err(too_many());
    }
    let found = look(app, |c| {
        let found = Reach::of(c, app, caller).task(args["task_id"].as_str().unwrap_or_default(), given(args, "profile"))?;
        if caller.task().is_some_and(|own| own.id == found.id) {
            return Err(no("cannot send a message to your own task"));
        }
        if held_by_hops(c, caller, &found)? { Err(too_many()) } else { Ok(found) }
    })?;
    let text = args["message"].as_str().unwrap_or_default().to_owned();
    let task = runs::send(app, &found.id, Outgoing { text, source: "agent", hops: next_hops(caller), ..Outgoing::default() }).await?;
    Ok(summarize(app, caller, &task)?.into())
}

pub async fn delete(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let wanted = || {
        look(app, |c| {
            let task = Reach::of(c, app, caller).task(args["task_id"].as_str().unwrap_or_default(), given(args, "profile"))?;
            Ok(Deletion { task, delete_branch: args["delete_branch"] == true, reason: given(args, "reason").map(str::to_owned) })
        })
    };
    changes::delete_task(app, asker(caller).as_ref(), wanted).await
}

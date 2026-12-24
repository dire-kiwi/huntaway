//! What the board's tools do. What each is told as and takes is in `../tools.json`.

mod automations;
mod connections;
mod gh;
mod images;
mod learning;
mod pens;
mod projects;
pub mod reach;
mod settings;
mod suggestions;
mod task_json;
mod task_model;
mod tasks;
mod thread;
mod tracking;
pub mod wait;
mod workflows;

use rusqlite::Connection;
use serde_json::{Value, json};

use super::{Caller, IMAGES_SERVER, SERVERS, Told, Tool, no, schema};
use crate::agents::access::{BOARD_SERVER, BROWSER_SERVER, DESKTOP_SERVER, GH_SERVER, SPACES_SERVER};
use crate::agents::claude::launch::SETTINGS_SERVER;
use crate::app::App;
use crate::contract::types::{Task, TaskKind, TaskType};
use crate::error::Res;
use crate::permissions::Asker;
use crate::platform::changes::Actor;
use crate::platform::text::some;
use crate::tasks::repo;

/// The arguments whose null says something of its own; elsewhere a null is as if it wasn't given.
const NULLABLE: [&str; 6] = ["reviewers", "summarizer", "summarizers", "claude_config_ids", "merge_approval", "require_pr_approval"];

/// The same of an automation's.
const GUARDS: [&str; 3] = ["active_hours", "precheck", "budget_usd"];

/// The arguments as the tool reads them: agents give some in a shorter way than they are asked to.
fn prepared(server: &str, tool: &str, mut args: Value) -> Value {
    let Some(given) = args.as_object_mut() else { return json!({}) };
    if (server == BOARD_SERVER && tool != "get_task_field") || server == SETTINGS_SERVER {
        let kept: &[&str] = match tool {
            "update_project" => &NULLABLE,
            "update_profile" => &["reviewers", "summarizers"],
            "set_agent_tool_switch" => &["enabled"],
            "create_automation" | "update_automation" => &GUARDS,
            _ => &[],
        };
        given.retain(|k, v| !v.is_null() || kept.contains(&k.as_str()));
    }
    let list = |v: &mut Value| {
        if let Some(one) = v.as_str() {
            *v = if one.trim().is_empty() { json!([]) } else { json!([one]) };
        }
    };
    match tool {
        "request_user_input" => {
            for option in given.get_mut("options").and_then(Value::as_array_mut).into_iter().flatten().filter(|o| o.is_string()) {
                *option = json!({"label": option});
            }
        }
        "submit_review" => {
            for name in ["serious_issues", "minor_issues"] {
                given.get_mut(name).into_iter().for_each(list);
            }
        }
        _ => {}
    }
    args
}

pub async fn run(app: &App, server: &str, tool: &Tool, args: Value, caller: &Caller) -> Told<Value> {
    if !SERVERS.contains_key(server) {
        return crate::plugins::run_tool(app, server, &tool.name, args, caller).await;
    }
    let args = prepared(server, &tool.name, args);
    schema::check(tool, &args)?;
    if server == GH_SERVER {
        return gh::run(app, tool, &args, caller).await;
    }
    if server == SETTINGS_SERVER {
        return settings::run(app, tool, args, caller).await;
    }
    if server == BROWSER_SERVER {
        return crate::browser::tools::run(app, &tool.name, &args, caller).await;
    }
    if server == DESKTOP_SERVER {
        return crate::desktop::tools::run(app, &tool.name, &args, caller).await;
    }
    if server == SPACES_SERVER {
        return Box::pin(crate::spaces::tools::run(app, &tool.name, &args, caller)).await;
    }
    if server == IMAGES_SERVER {
        return images::run(app, tool, &args, caller).await;
    }
    match tool.name.as_str() {
        "list_projects" => projects::list(app, caller, &args),
        "get_project" => projects::get(app, caller, &args),
        "list_tasks" => tasks::list(app, caller, &args),
        "get_task" => tasks::get(app, caller, &args),
        "get_task_field" => tasks::get_field(app, caller, &args),
        "create_task" => tasks::create(app, caller, &args).await,
        "update_task" => tasks::update(app, caller, &args).await,
        "send_to_task" => tasks::send(app, caller, &args).await,
        "delete_task" => tasks::delete(app, caller, &args).await,
        "list_pens" => pens::list(app, caller, &args),
        "create_pen" => pens::create(app, caller, &args),
        "update_pen" => pens::update(app, caller, &args).await,
        "delete_pen" => pens::delete(app, caller, &args).await,
        "request_user_input" => thread::request_user_input(app, caller, &args),
        "finish_work" => thread::finish_work(app, caller),
        "submit_review" => thread::submit_review(app, caller, &args).await,
        "background_wait" => thread::background_wait(app, caller, &args),
        "a2ui_rules" => Ok(huntaway_a2ui::rules().into()),
        "a2ui_check" => thread::a2ui_check(app, caller, &args),
        "wait" => wait::wait(app, caller, &args).await,
        "track_work" => tracking::track(app, caller, &args).await,
        "untrack_work" => tracking::untrack(app, caller, &args).await,
        "list_tracked_work" => tracking::list(app, caller).await,
        "list_workflows" => workflows::list(app, caller, &args),
        "create_workflow" => workflows::create(app, caller, &args).await,
        "update_workflow" => workflows::update(app, caller, &args).await,
        "delete_workflow" => workflows::delete(app, caller, &args).await,
        "run_workflow" => workflows::run(app, caller, &args).await,
        "list_automations" => automations::list(app, caller, &args),
        "create_automation" => automations::create(app, caller, &args).await,
        "update_automation" => automations::update(app, caller, &args).await,
        "delete_automation" => automations::delete(app, caller, &args).await,
        "run_automation" => automations::run(app, caller, &args).await,
        name @ ("html_preview" | "html_render") => crate::browser::html::run(app, name, &args).await,
        "request_connection" => connections::request(app, caller, &args).await,
        "suggest_task_actions" => suggestions::post(app, caller, &args),
        name if learning::TOOLS.contains(&name) => learning::run(app, caller, name, args),
        name => Err(no(format!("{name} can't be used on this host yet"))),
    }
}

/// What a text argument says, if anything.
fn given<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args[name].as_str().filter(|s| !s.is_empty())
}
/// Reads something of the board's while nothing changes it.
fn look<T>(app: &App, read: impl FnOnce(&Connection) -> Told<T>) -> Told<T> {
    app.read(|t| Ok(read(t)))?
}
fn agent(caller: &Caller) -> Actor {
    Actor::Agent(caller.task().map(|t| t.id.clone()))
}
fn asker(caller: &Caller) -> Option<Asker> {
    caller.run().map(|run| Asker { run: run.clone(), call: caller.call.clone(), control: None })
}

/// The assistant whose thread this is, or a routine's of its own.
fn assistant_of(c: &Connection, task: &Task) -> Res<Option<String>> {
    let is_assistant = |t: &Task| t.kind == TaskKind::Task && t.task_type == Some(TaskType::Assistant);
    if is_assistant(task) {
        return Ok(Some(task.id.clone()));
    }
    let (Some(TaskType::Routine), Some(parent)) = (task.task_type, &task.parent_id) else { return Ok(None) };
    Ok(repo::get(c, parent)?.filter(|p| is_assistant(p) && p.work_dir == task.work_dir).map(|p| p.id))
}

/// How many times in a row agents may wake one another without the user.
const MAX_HOPS: i64 = 3;
fn next_hops(caller: &Caller) -> i64 {
    caller.hops + 1
}
/// Whether the user turned the limit off in a task's project, or in the one it is the assistant of. A task in none keeps it.
pub fn unlimited_hops(c: &Connection, task: &Task) -> Res<bool> {
    let project = task.project_id.as_deref().or(task.assistant_project_id.as_deref());
    let project = project.map_or(Ok(None), |p| crate::projects::repo::get(c, p))?;
    Ok(project.is_some_and(|p| p.unlimited_agent_messages == Some(true)))
}
/// Past the limit in a project that keeps it: whoever is to be woken, they aren't.
fn held_by_own(caller: &Caller) -> bool {
    next_hops(caller) > MAX_HOPS && !caller.unlimited_hops
}
/// Whether the limit keeps a caller from waking a task's agent: both their projects may have it off.
fn held_by_hops(c: &Connection, caller: &Caller, task: &Task) -> Res<bool> {
    Ok(held_by_own(caller) || (next_hops(caller) > MAX_HOPS && !unlimited_hops(c, task)?))
}
fn too_many_hops(what: &str) -> String {
    format!(
        "{what}: agents have been waking one another without the user (by messages or tasks they start) {MAX_HOPS} times in a row, as many as the board lets go. Stop messaging other tasks' agents and report to the user instead: say what you'd have sent and to whom, with request_user_input if you need their answer."
    )
}
fn trimmed(args: &Value, name: &str) -> Option<String> {
    args[name].as_str().and_then(some)
}

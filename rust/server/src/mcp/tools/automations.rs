//! The assistant's tools about a project's automations and its own routines.

use rusqlite::Connection;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::reach::Reach;
use super::{asker, assistant_of, given, look};
use crate::app::{App, Inner};
use crate::automations::approvals::{self, Creation, Deletion, Edited, Of};
use crate::automations::store::{self, Stored};
use crate::automations::{run_now, schedule, zone};
use crate::contract::types::*;
use crate::mcp::{Caller, Told, missing, no};
use crate::permissions::Asker;
use crate::platform::time;
use crate::profiles;

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}
fn own_profile(c: &Connection, caller: &Caller, tool: &str) -> Told<Profile> {
    let id = &caller.local(tool)?.1.profile_id;
    profiles::get(c, id)?.ok_or_else(|| missing(format!("profile {id}")))
}
/// Whose automations a call is about.
fn owner(c: &Connection, app: &Inner, caller: &Caller, tool: &str, args: &Value) -> Told<Of> {
    let (_, task) = caller.local(tool)?;
    let named = given(args, "project_id").is_none() && assistant_of(c, task)?.is_some();
    if args["routines"] != true && args["action"]["kind"] != "message_assistant" && !named {
        return Ok(Of::Project(Box::new(Reach::of(c, app, caller).project_or_own(given(args, "project_id"), given(args, "profile"))?)));
    }
    let own = own_profile(c, caller, tool)?;
    if given(args, "profile").is_some_and(|p| !same(p, &own.name) && p != own.id) {
        return Err(no(format!("an agent can only use its own profile's routines ({})", own.name)));
    }
    Ok(Of::Profile(Box::new(own)))
}
fn all(c: &Connection, of: &Of) -> Told<Vec<Stored>> {
    Ok(match of {
        Of::Project(p) => store::of_project(c, &p.id)?,
        Of::Profile(p) => store::routines(c, &p.id)?,
    })
}
/// The automation a tool names, by its id or its name.
fn find(c: &Connection, app: &Inner, caller: &Caller, tool: &str, args: &Value) -> Told<(Stored, Of)> {
    let name = args["automation_id"].as_str().unwrap_or_default().trim();
    if let Some(a) = store::get(c, name)? {
        let gone = || missing(format!("automation {name}"));
        let of = match &a.project_id {
            Some(project) => Of::Project(Box::new(Reach::of(c, app, caller).project(project, None).map_err(|_| gone())?)),
            None if a.profile_id == caller.local(tool)?.1.profile_id => Of::Profile(Box::new(own_profile(c, caller, tool)?)),
            None => return Err(gone()),
        };
        return Ok((a, of));
    }
    let of = owner(c, app, caller, tool, args)?;
    let mut named = all(c, &of)?;
    named.retain(|a| same(&a.name, name));
    match (named.len(), named.pop()) {
        (1, Some(a)) => Ok((a, of)),
        (0, _) | (_, None) => Err(missing(match &of {
            Of::Profile(_) => format!("routine {name} (use list_automations with routines=true)"),
            Of::Project(p) => format!("automation {name} in {} (use list_automations)", p.key),
        })),
        _ => Err(no(match &of {
            Of::Profile(_) => format!("there are several routines named {name}; give its id (see list_automations)"),
            Of::Project(p) => format!("{} has several automations named {name}; give its id (see list_automations)", p.key),
        })),
    }
}

/// A trigger or an action, whose kind says which of its fields it needs.
fn read<T: DeserializeOwned>(args: &Value, what: &str) -> Told<T> {
    let needs: &[&str] = match args[what]["kind"].as_str().unwrap_or_default() {
        "interval" => &["every_minutes"],
        "daily" => &["time"],
        "cron" => &["expr"],
        "at" => &["at"],
        "create_task" => &["title"],
        "send_to_task" => &["task_id", "message"],
        "message_assistant" => &["message"],
        _ => &[],
    };
    if let Some(name) = needs.iter().find(|n| args[what][**n].is_null()) {
        return Err(no(format!("{what}: missing field `{name}`")));
    }
    serde_json::from_value(args[what].clone()).map_err(|e| no(format!("{what}: {e}")))
}
fn action(c: &Connection, app: &Inner, caller: &Caller, of: &Of, args: &Value) -> Told<ActionInput> {
    let mut action = read(args, "action")?;
    if let (ActionInput::SendToTask { task_id, .. }, Of::Project(project)) = (&mut action, of) {
        let found = Reach::of(c, app, caller).task(task_id.trim(), given(args, "profile"));
        *task_id = found.map_err(|e| if e.not_found { no(format!("task {task_id} not found in {}", project.key)) } else { e })?.id;
    }
    Ok(action)
}
/// A guard as it was given: null takes it away.
fn guard<T: DeserializeOwned>(args: &Value, name: &str) -> Told<Option<Option<T>>> {
    args.get(name).map(|v| serde_json::from_value(v.clone()).map_err(|e| no(format!("{name}: {e}")))).transpose()
}
fn own(caller: &Caller, tool: &str) -> Told<Asker> {
    caller.local(tool)?;
    asker(caller).ok_or_else(|| no(format!("{tool} needs a run")))
}
fn reason(args: &Value) -> Option<String> {
    given(args, "reason").map(str::to_owned)
}

pub fn list(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    look(app, |c| {
        let of = owner(c, app, caller, "list_automations", args)?;
        let all: Vec<Value> = all(c, &of)?.iter().map(|a| approvals::shown(app, c, a)).collect::<Result<_, _>>()?;
        let time_zone = schedule::time_zone(&zone(app), time::now_ms());
        Ok(match of {
            Of::Profile(p) => json!({"profile": p.name, "routines": all, "time_zone": time_zone}),
            Of::Project(p) => json!({"project": {"id": p.id, "key": p.key, "name": p.name}, "automations": all, "time_zone": time_zone}),
        })
    })
}

pub async fn create(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let asker = own(caller, "create_automation")?;
    let wanted = || {
        look(app, |c| {
            let of = owner(c, app, caller, "create_automation", args)?;
            let wanted = NewAutomation {
                name: args["name"].as_str().unwrap_or_default().into(),
                trigger: read(args, "trigger")?,
                action: action(c, app, caller, &of, args)?,
                enabled: args["enabled"].as_bool(),
                active_hours: guard(args, "active_hours")?.flatten(),
                precheck: guard(args, "precheck")?.flatten(),
                budget_usd: guard(args, "budget_usd")?.flatten(),
                ..NewAutomation::default()
            };
            Ok(Creation { of, wanted, generate_secret: args["generate_secret"] == true, reason: reason(args) })
        })
    };
    approvals::create(app, &asker, wanted).await
}

pub async fn update(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let asker = own(caller, "update_automation")?;
    let wanted = || {
        look(app, |c| {
            let (automation, of) = find(c, app, caller, "update_automation", args)?;
            let has = |name: &str| !args[name].is_null();
            let patch = AutomationPatch {
                name: args["name"].as_str().map(str::to_owned),
                trigger: if has("trigger") { Some(read(args, "trigger")?) } else { None },
                action: if has("action") { Some(action(c, app, caller, &of, args)?) } else { None },
                enabled: args["enabled"].as_bool(),
                rotate_token: args["rotate_url"].as_bool(),
                active_hours: guard(args, "active_hours")?,
                precheck: guard(args, "precheck")?,
                budget_usd: guard(args, "budget_usd")?,
                ..AutomationPatch::default()
            };
            let (generate_secret, remove_secret) = (args["generate_secret"] == true, args["remove_secret"] == true);
            Ok(Edited { automation, of, patch, generate_secret, remove_secret, reason: reason(args) })
        })
    };
    approvals::update(app, &asker, wanted).await
}

pub async fn delete(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let asker = own(caller, "delete_automation")?;
    let wanted = || {
        let (automation, of) = look(app, |c| find(c, app, caller, "delete_automation", args))?;
        Ok(Deletion { automation, of, reason: reason(args) })
    };
    approvals::delete(app, &asker, wanted).await
}

pub async fn run(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let (a, _) = look(app, |c| find(c, app, caller, "run_automation", args))?;
    let ran = run_now(app, &a.id, args.get("payload").cloned(), given(args, "event")).await?;
    Ok(serde_json::to_value(ran).map_err(crate::error::Error::from)?)
}

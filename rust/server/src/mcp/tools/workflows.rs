//! The assistant's tools about a project's workflows.

use rusqlite::Connection;
use serde_json::{Value, json};

use super::reach::Reach;
use super::{asker, given, held_by_hops, held_by_own, look, too_many_hops};
use crate::app::{App, Inner};
use crate::contract::types::{Project, Workflow, WorkflowGraph, WorkflowPatch};
use crate::mcp::{Caller, Told, missing, no};
use crate::permissions::Asker;
use crate::workflows::{approvals, engine, named, read::read_graph, store};

fn project(c: &Connection, app: &Inner, caller: &Caller, args: &Value) -> Told<Project> {
    Reach::of(c, app, caller).project_or_own(given(args, "project_id"), given(args, "profile"))
}
/// The workflow a tool names, by its id or its name in the project.
fn find(c: &Connection, app: &Inner, caller: &Caller, args: &Value) -> Told<(Workflow, Project)> {
    let name = args["workflow_id"].as_str().unwrap_or_default().trim();
    if let Some(w) = store::get(c, name)? {
        let p = Reach::of(c, app, caller).project(&w.project_id, None).map_err(|_| missing(format!("workflow {name}")))?;
        return Ok((w, p));
    }
    let p = project(c, app, caller, args)?;
    let all = store::list(c, &p.id)?;
    match named(&all, name)[..] {
        [] => Err(missing(format!("workflow {name} in {} (use list_workflows)", p.key))),
        [one] => Ok((one.clone(), p)),
        _ => Err(no(format!("{} has several workflows named {name}; give its id (see list_workflows)", p.key))),
    }
}
fn graph(args: &Value) -> Told<WorkflowGraph> {
    read_graph(&args["graph"]).map_err(|why| no(format!("graph: {why}")))
}
fn reason(args: &Value) -> Option<String> {
    given(args, "reason").map(str::to_owned)
}
fn own(caller: &Caller, tool: &str) -> Told<Asker> {
    caller.local(tool)?;
    asker(caller).ok_or_else(|| no(format!("{tool} needs a run")))
}
fn told(w: &Workflow) -> Told<Value> {
    Ok(serde_json::to_value(w).map_err(crate::error::Error::from)?)
}

pub fn list(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    look(app, |c| {
        let p = project(c, app, caller, args)?;
        Ok(json!({"project": {"id": p.id, "key": p.key, "name": p.name}, "workflows": store::list(c, &p.id)?}))
    })
}

pub async fn create(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let asker = own(caller, "create_workflow")?;
    let wanted = || {
        Ok(approvals::Creation {
            project: look(app, |c| project(c, app, caller, args))?,
            name: args["name"].as_str().unwrap_or_default().into(),
            graph: graph(args)?,
            enabled: args["enabled"].as_bool().unwrap_or(true),
            reason: reason(args),
        })
    };
    told(&approvals::create(app, &asker, wanted).await?)
}

pub async fn update(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let asker = own(caller, "update_workflow")?;
    let wanted = || {
        let (workflow, project) = look(app, |c| find(c, app, caller, args))?;
        let patch = WorkflowPatch {
            name: args["name"].as_str().map(str::to_owned),
            graph: if args["graph"].is_null() { None } else { Some(graph(args)?) },
            enabled: args["enabled"].as_bool(),
        };
        Ok(approvals::Edited { workflow, project, patch, reason: reason(args) })
    };
    told(&approvals::update(app, &asker, wanted).await?)
}

pub async fn delete(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let asker = own(caller, "delete_workflow")?;
    let wanted = || {
        let (workflow, project) = look(app, |c| find(c, app, caller, args))?;
        Ok(approvals::Deletion { workflow, project, reason: reason(args) })
    };
    approvals::delete(app, &asker, wanted).await
}

pub async fn run(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let too_many = || no(too_many_hops("The workflow wasn't run"));
    if held_by_own(caller) {
        return Err(too_many());
    }
    let name = args["task_id"].as_str().unwrap_or_default().trim();
    let (w, task) = look(app, |c| {
        let (w, p) = find(c, app, caller, args)?;
        let task = Reach::of(c, app, caller).task(name, given(args, "profile"));
        let task = task.map_err(|e| if e.not_found { no(format!("task {name} not found in {}", p.key)) } else { e })?;
        if task.project_id.as_ref() != Some(&p.id) {
            return Err(no(format!("task {name} isn't in {}, the workflow's project", p.key)));
        }
        if held_by_hops(c, caller, &task)? { Err(too_many()) } else { Ok((w, task)) }
    })?;
    let ran = engine::run(app, &w.id, &task.id).await?;
    Ok(serde_json::to_value(ran).map_err(crate::error::Error::from)?)
}

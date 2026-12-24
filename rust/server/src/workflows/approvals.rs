//! What agents ask of a project's workflows that the user has to approve: to add one, change or delete it.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{check, checked, store};
use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::error::invalid;
use crate::mcp::{Told, no};
use crate::permissions::changes::{approved, asked_by_thread, project_ref, saved};
use crate::permissions::{Asker, approve};
use crate::platform::db::Tx;
use crate::profiles::configs;

pub struct Creation {
    pub project: Project,
    pub name: String,
    pub graph: WorkflowGraph,
    pub enabled: bool,
    pub reason: Option<String>,
}
pub struct Edited {
    pub workflow: Workflow,
    pub project: Project,
    pub patch: WorkflowPatch,
    pub reason: Option<String>,
}
pub struct Deletion {
    pub workflow: Workflow,
    pub project: Project,
    pub reason: Option<String>,
}

/// What was approved.
#[derive(Deserialize)]
struct Saved {
    op: String,
    project: Id,
    workflow: Id,
    #[serde(default)]
    apply: WorkflowPatch,
}
#[derive(Deserialize)]
struct Id {
    id: String,
}

/// What an agent may do without asking: turning one off, and renaming it.
pub fn is_safe<'a>(mut changes: impl Iterator<Item = &'a str>, enabled: bool, was_enabled: bool) -> bool {
    changes.all(|k| k == "name" || k == "enabled") && (!enabled || was_enabled)
}
pub fn deleted_meanwhile(kind: &str, name: &str) -> String {
    format!("the {kind} \"{name}\" was deleted meanwhile, so nothing was changed")
}

/// A workflow as the user is shown it, with the names of the agents its steps have.
fn view(t: &Tx<'_>, w: &Workflow) -> crate::error::Res<Value> {
    let mut agents = vec![];
    for n in &w.graph.nodes {
        if let WorkflowNode::Agent { claude_config_id: Some(config), .. } = n
            && let Some(c) = configs::get(t, config)?
        {
            agents.push(json!({"node": n.id(), "id": c.id, "name": c.name, "agent": c.agent}));
        }
    }
    Ok(json!({"id": w.id, "name": w.name, "enabled": w.enabled, "graph": w.graph, "configs": agents}))
}

async fn ask(app: &App, asker: &Asker, op: &str, input: &Value) -> Told<Saved> {
    let name = input["workflow"]["name"].as_str().unwrap_or_default().to_owned();
    match approve(app, asker, "automation", &format!("{op}_workflow"), input).await? {
        Ok(input) => approved(input),
        Err(why) => {
            let (doing, nothing) = match op {
                "create" => ("creating", "created"),
                "update" => ("changing", "changed"),
                _ => ("deleting", "changed"),
            };
            let id = input["workflow"]["id"].as_str().unwrap_or_default();
            if op != "create" && app.read(|t| store::get(t, id))?.is_none() {
                return Err(no(deleted_meanwhile("workflow", &name)));
            }
            Err(no(format!("The user didn't approve {doing} the workflow \"{name}\", so nothing was {nothing}: {why}")))
        }
    }
}
async fn apply(app: &App, saved: Saved) -> Told<Workflow> {
    let Saved { op, project, workflow, apply } = saved;
    Ok(if op == "create" {
        super::create(app, &project.id, &apply.name.unwrap_or_default(), &apply.graph.unwrap_or_default(), apply.enabled.unwrap_or(true))?
    } else {
        super::update(app, &workflow.id, &apply).await?
    })
}
fn asked(app: &Inner, t: &Tx<'_>, asker: &Asker, op: &str, project: &Project, w: &Workflow, reason: Option<&String>) -> crate::error::Res<Value> {
    Ok(json!({
        "op": op, "project": project_ref(app, project), "task": asked_by_thread(t, asker)?, "workflow": view(t, w)?,
        "before": null, "changes": null, "reason": reason,
    }))
}

pub async fn create(app: &App, asker: &Asker, wanted: impl FnOnce() -> Told<Creation>) -> Told<Workflow> {
    let input = match saved(app, Some(asker))? {
        Some(before) => before,
        None => {
            let r = wanted()?;
            app.read(|t| {
                let (name, graph) = checked(t, &r.project, &r.name, &r.graph)?;
                let w = Workflow { name, graph, enabled: r.enabled, ..Workflow::default() };
                let mut input = asked(app, t, asker, "create", &r.project, &w, r.reason.as_ref())?;
                input["apply"] = json!({"name": w.name, "enabled": w.enabled, "graph": w.graph});
                Ok(input)
            })?
        }
    };
    apply(app, ask(app, asker, "create", &input).await?).await
}

pub async fn update(app: &App, asker: &Asker, wanted: impl FnOnce() -> Told<Edited>) -> Told<Workflow> {
    if let Some(before) = saved(app, Some(asker))? {
        return apply(app, ask(app, asker, "update", &before).await?).await;
    }
    let Edited { workflow: w, project, patch, reason } = wanted()?;
    let after = app.read(|t| {
        let mut after = w.clone();
        if let Some(name) = &patch.name {
            after.name = check::name(name).map_err(|why| invalid("name", why))?;
        }
        if let Some(graph) = &patch.graph {
            after.graph = checked(t, &project, &after.name, graph)?.1;
        }
        after.enabled = patch.enabled.unwrap_or(w.enabled);
        Ok(after)
    })?;
    let mut changes = Map::new();
    if after.enabled != w.enabled {
        changes.insert("enabled".into(), json!(after.enabled));
    }
    if after.graph != w.graph {
        changes.insert("graph".into(), json!(after.graph));
    }
    if after.name != w.name {
        changes.insert("name".into(), json!(after.name));
    }
    if changes.is_empty() {
        return Err(invalid("workflow", "nothing to change").into());
    }
    if is_safe(changes.keys().map(String::as_str), after.enabled, w.enabled) {
        return Ok(super::update(app, &w.id, &approved(Value::Object(changes))?).await?);
    }
    let input = app.read(|t| {
        let mut input = asked(app, t, asker, "update", &project, &after, reason.as_ref())?;
        input["before"] = view(t, &w)?;
        input["changes"] = changes.keys().cloned().collect();
        input["apply"] = Value::Object(changes);
        Ok(input)
    })?;
    apply(app, ask(app, asker, "update", &input).await?).await
}

pub async fn delete(app: &App, asker: &Asker, wanted: impl FnOnce() -> Told<Deletion>) -> Told<Value> {
    let input = match saved(app, Some(asker))? {
        Some(before) => before,
        None => {
            let r = wanted()?;
            app.read(|t| asked(app, t, asker, "delete", &r.project, &r.workflow, r.reason.as_ref()))?
        }
    };
    let Saved { workflow, .. } = ask(app, asker, "delete", &input).await?;
    let gone = super::delete(app, &workflow.id).await?;
    Ok(json!({"deleted": true, "id": gone.id, "name": gone.name}))
}

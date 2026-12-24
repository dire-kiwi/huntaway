//! Workflows: what the board does by itself as a task goes on (docs/plan/10-automation.md).

pub mod advance;
pub mod approvals;
pub mod check;
pub mod engine;
pub mod facts;
pub mod graph;
pub mod read;
pub mod start;
pub mod state;
pub mod step;
pub mod stop;
pub mod store;
#[cfg(test)]
mod tests;
pub mod values;

use serde_json::json;

use crate::app::App;
use crate::contract::types::*;
use crate::error::{Res, conflict, invalid};
use crate::permissions::{self, repo::Scope};
use crate::platform::db::Tx;
use crate::platform::text::{head, some, uuid};
use crate::platform::time;
use crate::review::model::{chosen, filled};
use crate::tasks::repo;
use crate::{info, projects, warn};
use check::{MAX_AGENTS, MAX_ROUNDS, MAX_SKILLS, MAX_TEXT, model_ok, skill_name};
use graph::status_label;

/// Checks a workflow's name and graph for a project: how they are kept.
pub fn checked(t: &Tx<'_>, project: &Project, name: &str, graph: &WorkflowGraph) -> Res<(String, WorkflowGraph)> {
    let name = check::name(name).map_err(|why| invalid("name", why))?;
    let configs = repo::configs(t, &project.profile_id, Some(&project.id))?;
    Ok((name, check::graph(graph, &configs).map_err(|why| invalid("graph", why))?))
}
/// Keeps a column where the agent works to one workflow that's on.
fn check_columns(t: &Tx<'_>, w: &Workflow) -> Res<()> {
    for other in store::list(t, &w.project_id)?.iter().filter(|o| o.id != w.id && o.enabled) {
        for (n, status) in w.graph.nodes.iter().filter_map(|n| Some((n, n.column()?))) {
            if let Some(theirs) = other.graph.column(status)
                && (w.graph.waits_at(n) || other.graph.waits_at(theirs))
            {
                let why = format!(
                    "the workflow \"{}\" has the column {} already, where the task's agent works: a column with the agent's work belongs to one workflow that's on",
                    other.name,
                    status_label(status)
                );
                return Err(conflict(ConflictReason::InUse, why));
            }
        }
    }
    Ok(())
}
fn changed(t: &Tx<'_>, w: &Workflow) {
    t.emit(json!({"type": "workflows_changed", "project_id": w.project_id, "workflow_id": w.id}));
}

pub fn list(app: &App, project: &str) -> Res<Vec<Workflow>> {
    app.read(|t| {
        projects::repo::need(t, project)?;
        store::list(t, project)
    })
}
pub fn get(app: &App, id: &str) -> Res<Workflow> {
    app.read(|t| store::need(t, id))
}
pub fn create(app: &App, project: &str, name: &str, graph: &WorkflowGraph, enabled: bool) -> Res<Workflow> {
    app.tx(|t| {
        let project = projects::repo::need(t, project)?;
        let (name, graph) = checked(t, &project, name, graph)?;
        let at = time::now();
        let w = Workflow { id: uuid(), project_id: project.id, name, enabled, graph, created_at: at.clone(), updated_at: at };
        if enabled {
            check_columns(t, &w)?;
        }
        store::insert(t, &w)?;
        changed(t, &w);
        Ok(w)
    })
}
pub async fn update(app: &App, id: &str, patch: &WorkflowPatch) -> Res<Workflow> {
    let (before, after) = app.tx(|t| {
        let before = store::need(t, id)?;
        let project = projects::repo::need(t, &before.project_id)?;
        let (name, graph) = checked(t, &project, patch.name.as_ref().unwrap_or(&before.name), patch.graph.as_ref().unwrap_or(&before.graph))?;
        let mut after = Workflow { enabled: patch.enabled.unwrap_or(before.enabled), updated_at: time::now(), ..before.clone() };
        // What isn't changed stays as it was written, even if it wouldn't be written so now.
        if patch.name.is_some() {
            after.name = name;
        }
        if patch.graph.is_some() {
            after.graph = graph;
        }
        if after.enabled && (patch.graph.is_some() || !before.enabled) {
            check_columns(t, &after)?;
        }
        store::update(t, &after)?;
        changed(t, &after);
        Ok((before, after))
    })?;
    if before.enabled && !after.enabled {
        engine::stop_waiting(app, id, "Stopped because the workflow was turned off.").await?;
    }
    Ok(after)
}
pub async fn delete(app: &App, id: &str) -> Res<Workflow> {
    let w = get(app, id)?;
    let tasks = engine::stop_workflow(app, id, "Stopped because the workflow was deleted.").await?;
    app.tx(|t| {
        store::delete(t, id)?;
        changed(t, &w);
        tasks.iter().for_each(|task| engine::runs_changed(t, task));
        Ok(())
    })?;
    permissions::expire(app, Scope::Workflow(id))?;
    Ok(w)
}

// The reviews a project had before it used workflows.

const SUMMARY_PROMPT: &str = "Summarise what the work on {{task.key}} changed, for someone deciding whether to merge it: what it does and how, what was tested, and anything to check or decide before it's merged. Keep it short, with headings and lists where they help.";

/// A graph that reviews and summarises as a project's settings do.
fn of_reviews(p: &Project, profile: Option<&Profile>, configs: &[String]) -> Option<WorkflowGraph> {
    if !p.auto_review {
        return None;
    }
    let mut reviewers = chosen(&p.reviewers, profile.map(|p| p.reviewers.as_slice()));
    reviewers.truncate(MAX_AGENTS);
    let mut summarizers = if p.auto_summary { chosen(&p.summarizers, profile.map(|p| p.summarizers.as_slice())) } else { vec![] };
    summarizers.truncate(MAX_AGENTS - reviewers.len());
    let several = reviewers.len() > 1;
    let place = |x: usize, y: usize| (f64::from(u32::try_from(x).unwrap_or(0)), f64::from(u32::try_from(y).unwrap_or(0)));
    let edge = |from: &str, port: &str, to: &str| WorkflowEdge { from: from.into(), port: port.into(), to: to.into(), input: None };
    let agent = |r: &Reviewer, id: &str, name: String, prompt: String, output: WorkflowOutput, (x, y): (f64, f64)| {
        let skills: Vec<String> = r.skills.iter().flatten().map(|s| skill_name(s)).filter(|s| !s.is_empty()).take(MAX_SKILLS).collect();
        let verdict = output == WorkflowOutput::Verdict;
        WorkflowNode::Agent {
            name,
            prompt,
            output,
            claude_config_id: r.claude_config_id.clone().filter(|c| configs.contains(c)),
            model: filled(r.model.as_ref()).filter(|m| model_ok(m)),
            effort: filled(r.effort.as_ref()).filter(|e| Effort::read(e).is_some()),
            skills: Some(skills).filter(|s| !s.is_empty()),
            disabled_mcp_servers: None,
            tab: Some(if verdict { "Review" } else { "Summary" }.into()),
            input_only: None,
            keep_conversation: None,
            id: id.into(),
            x,
            y,
            join: (!verdict && several).then_some(WorkflowJoin::All),
            label: None,
        }
    };
    let mut nodes = vec![
        WorkflowNode::Column {
            status: Status::InReview,
            prompt: String::new(),
            done_when: None,
            max_rounds: None,
            id: "start".into(),
            x: 20.0,
            y: 120.0,
            join: None,
            label: None,
        },
        WorkflowNode::Condition { check: WorkflowCheck::Changed, value: None, id: "changed".into(), x: 220.0, y: 120.0, join: None, label: None },
    ];
    let mut edges = vec![edge("start", "done", "changed")];
    let numbered = |one: &str, i: usize, many: bool| if many { format!("{one}{}", i + 1) } else { one.to_owned() };
    for (i, r) in reviewers.iter().enumerate() {
        let id = numbered("reviewer", i, several);
        let name = numbered(if several { "Reviewer " } else { "Reviewer" }, i, several);
        let prompt = head(r.prompt.as_deref().unwrap_or_default(), MAX_TEXT).to_owned();
        nodes.push(agent(r, &id, name, prompt, WorkflowOutput::Verdict, place(420, 40 + i * 120)));
        edges.extend([edge("changed", "yes", &id), edge(&id, "issues", "fix")]);
    }
    let max_rounds = p.review_rounds.clamp(0, MAX_ROUNDS);
    nodes.push(WorkflowNode::SendToTask { message: String::new(), max_rounds, id: "fix".into(), x: 640.0, y: 30.0, join: None, label: None });
    for (i, r) in summarizers.iter().enumerate() {
        let id = numbered("summary", i, summarizers.len() > 1);
        let name = r.name.as_deref().map(|n| n.trim().chars().take(60).collect::<String>()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Summary".into());
        let prompt = r.prompt.as_deref().filter(|p| !p.is_empty()).unwrap_or(SUMMARY_PROMPT);
        nodes.push(agent(r, &id, name, head(prompt, MAX_TEXT).to_owned(), WorkflowOutput::Text, place(640, 190 + i * 110)));
        edges.extend((0..reviewers.len()).map(|k| edge(&numbered("reviewer", k, several), "pass", &id)));
    }
    Some(WorkflowGraph { nodes, edges })
}
/// Makes a workflow of the reviews a project had, now that it uses workflows, unless one reviews already.
pub fn move_review_settings(app: &App, project: &Project) -> Res<()> {
    let (graph, reviews) = app.read(|t| {
        let configs = repo::configs(t, &project.profile_id, Some(&project.id))?;
        let graph = of_reviews(project, crate::profiles::get(t, &project.profile_id)?.as_ref(), &configs);
        let on = store::list(t, &project.id)?.into_iter().filter(|w| w.enabled);
        let reviews = on.map(|w| w.graph).any(|g| g.column(Status::InReview).is_some_and(|n| g.waits_at(n) || g.edges.iter().any(|e| e.from == n.id())));
        Ok((graph, reviews))
    })?;
    let Some(graph) = graph.filter(|_| !reviews) else { return Ok(()) };
    let name = if project.auto_summary { "Review and summarise" } else { "Review" };
    match create(app, &project.id, name, &graph, true) {
        Ok(_) => info!("workflows", "project {}: moved the Review tab's reviews into the workflow \"{name}\"", project.key),
        Err(e) => warn!("workflows", "project {}: moving the Review tab's reviews into a workflow: {e}", project.key),
    }
    Ok(())
}

/// A workflow, by its id or its name in a project.
pub fn named<'a>(all: &'a [Workflow], name: &str) -> Vec<&'a Workflow> {
    let wanted = some(name).unwrap_or_default().to_lowercase();
    all.iter().filter(|w| w.name.to_lowercase() == wanted).collect()
}

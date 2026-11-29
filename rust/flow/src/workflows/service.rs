//! Changing a project's workflows (apps/server/src/workflows/Workflows.ts): making one (checked against the project),
//! changing and deleting it, and the Review tab's automatic reviews moved into one when a project starts using
//! workflows.

use std::sync::Arc;

use huntaway_board::tasks::repo as tasks;
use huntaway_board::{Fail, new_id, now};
use huntaway_protocol::contracts::{
    ConflictReason, NewWorkflow, Workflow, WorkflowGraph, WorkflowNode, WorkflowPatch,
};
use huntaway_protocol::errors::RpcError;
use huntaway_runs::permissions::{ExpireScope, Permissions};
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::workflow as rows;
use rusqlite::Connection;

use super::check::{check_graph, check_name};
use super::engine::WorkflowEngine;
use super::graph::{column_node, column_works, status_label};
use super::review_settings::{has_review_step, review_settings_graph};
use super::store::{self, emit_runs_changed, emit_workflows_changed, workflow_row};
use crate::writes::{FlowError, R};

fn invalid(field: &str, reason: String) -> FlowError {
    FlowError::Board(Fail::Error(RpcError::invalid(field, reason)))
}

fn not_found(what: &str, id: &str) -> FlowError {
    FlowError::Board(Fail::Error(RpcError::not_found(what, id)))
}

pub struct Workflows {
    pub engine: Arc<WorkflowEngine>,
    /// Requests to change a deleted workflow expire (none in tests).
    pub permissions: Option<Arc<Permissions>>,
}

/// Refused when another workflow of the project that's on (but `except`) has a node for a column where `graph` or it
/// waits for the agent's work.
fn check_columns(
    c: &Connection,
    project: &str,
    except: Option<&str>,
    graph: &WorkflowGraph,
) -> R<()> {
    for w in store::list(c, project)? {
        if Some(w.id.as_str()) == except || !w.enabled {
            continue;
        }
        for n in &graph.nodes {
            let WorkflowNode::Column(n) = n else { continue };
            if let Some(other) = column_node(&w.graph, n.status)
                && (column_works(n, graph) || column_works(other, &w.graph))
            {
                return Err(FlowError::Board(Fail::Error(RpcError::Conflict {
                    reason: ConflictReason::InUse,
                    detail: format!(
                        "the workflow \"{}\" has the column {} already, where the task's agent works: a column with the agent's work belongs to one workflow that's on",
                        w.name,
                        status_label(n.status)
                    ),
                })));
            }
        }
    }
    Ok(())
}

impl Workflows {
    fn db(&self) -> &huntaway_platform::db::Db {
        &self.engine.p.areas.db
    }

    fn project_of(&self, id: &str) -> R<ProjectRow> {
        self.db()
            .read(|c| huntaway_store::rows::project::get(c, id))?
            .ok_or_else(|| not_found("project", id))
    }

    pub fn list(&self, project: &str) -> R<Vec<Workflow>> {
        self.project_of(project)?;
        Ok(self.db().read(|c| store::list(c, project))?)
    }

    pub fn get(&self, id: &str) -> R<Workflow> {
        self.db()
            .read(|c| store::get(c, id))?
            .ok_or_else(|| not_found("workflow", id))
    }

    /// The configs a project's workflow's steps may use.
    fn configs(&self, p: &ProjectRow) -> R<Vec<String>> {
        Ok(self.db().read(|c| -> Result<Vec<String>, Fail> {
            let facts = tasks::project(c, &p.id)?;
            tasks::configs(c, &p.profile_id, facts.as_ref())
        })?)
    }

    /// The name and graph as they would be kept, checked against the project (`Invalid` says why not).
    pub fn check(
        &self,
        p: &ProjectRow,
        name: &str,
        graph: &WorkflowGraph,
    ) -> R<(String, WorkflowGraph)> {
        let name = check_name(name).map_err(|r| invalid("name", r))?;
        let configs = self.configs(p)?;
        let graph = check_graph(graph, &configs).map_err(|r| invalid("graph", r))?;
        Ok((name, graph))
    }

    /// A new workflow, on unless `enabled` is false.
    pub fn create(&self, input: &NewWorkflow) -> R<Workflow> {
        let p = self.project_of(&input.project_id)?;
        let (name, graph) = self.check(&p, &input.name, &input.graph)?;
        let enabled = input.enabled.unwrap_or(true);
        let at = now();
        let w = Workflow {
            id: new_id(),
            project_id: p.id.clone(),
            name,
            enabled,
            graph,
            created_at: at.clone(),
            updated_at: at,
        };
        self.db().tx(|tx| -> R<()> {
            if enabled {
                check_columns(tx, &p.id, None, &w.graph)?;
            }
            rows::insert(tx, &workflow_row(&w))?;
            emit_workflows_changed(tx, &p.id, &w.id);
            Ok(())
        })?;
        Ok(w)
    }

    /// Changes any of its name, graph and whether it's on. Turned off, its runs waiting for a column's work stop.
    pub async fn update(&self, id: &str, patch: &WorkflowPatch) -> R<Workflow> {
        let before = self.get(id)?;
        let p = self.project_of(&before.project_id)?;
        let (checked_name, checked_graph) = self.check(
            &p,
            patch.name.as_deref().unwrap_or(&before.name),
            patch.graph.as_ref().unwrap_or(&before.graph),
        )?;
        let name = if patch.name.is_none() {
            before.name.clone()
        } else {
            checked_name
        };
        let graph = if patch.graph.is_none() {
            before.graph.clone()
        } else {
            checked_graph
        };
        let enabled = patch.enabled.unwrap_or(before.enabled);
        let after = Workflow {
            name,
            graph,
            enabled,
            updated_at: now(),
            ..before.clone()
        };
        self.db().tx(|tx| -> R<()> {
            if enabled && (patch.graph.is_some() || !before.enabled) {
                check_columns(tx, &p.id, Some(&before.id), &after.graph)?;
            }
            rows::update(tx, &workflow_row(&after))?;
            emit_workflows_changed(tx, &p.id, &before.id);
            Ok(())
        })?;
        if !enabled && before.enabled {
            self.engine
                .stop_waiting(&before.id, "Stopped because the workflow was turned off.")
                .await?;
        }
        Ok(after)
    }

    /// Deletes it, stopping its runs in progress; their threads stay with their tasks. The workflow as it was.
    pub async fn delete(&self, id: &str) -> R<Workflow> {
        let w = self.get(id)?;
        let tasks = self
            .engine
            .stop_workflow(&w.id, "Stopped because the workflow was deleted.")
            .await?;
        self.db().tx(|tx| -> R<()> {
            rows::delete(tx, &w.id)?;
            emit_workflows_changed(tx, &w.project_id, &w.id);
            for t in &tasks {
                emit_runs_changed(tx, t);
            }
            Ok(())
        })?;
        if let Some(p) = &self.permissions {
            p.expire_for(&ExpireScope::Workflow(w.id.clone()))?;
        }
        Ok(w)
    }

    /// A project's Review tab's reviews moved into a workflow of their own, which is on: unless they're off, or one of
    /// its workflows that's on has an In review step already. The workflow made, or None.
    pub fn move_review_settings(&self, p: &ProjectRow) -> R<Option<Workflow>> {
        let profile = self
            .db()
            .read(|c| huntaway_store::rows::profile::get(c, &p.profile_id))?;
        let configs = self.configs(p)?;
        let Some(graph) = review_settings_graph(p, profile.as_ref(), &configs) else {
            return Ok(None);
        };
        let list = self.db().read(|c| store::list(c, &p.id))?;
        if has_review_step(list.iter().map(|w| (w.enabled, &w.graph))) {
            return Ok(None);
        }
        let name = if p.auto_summary {
            "Review and summarise"
        } else {
            "Review"
        };
        match self.create(&NewWorkflow {
            project_id: p.id.clone(),
            name: name.into(),
            graph,
            enabled: Some(true),
        }) {
            Ok(w) => {
                tracing::info!(
                    module = "workflows",
                    "project {}: moved the Review tab's reviews into the workflow \"{}\"",
                    p.key,
                    w.name
                );
                Ok(Some(w))
            }
            Err(e) => {
                tracing::warn!(
                    module = "workflows",
                    "project {}: moving the Review tab's reviews into a workflow: {e:?}",
                    p.id
                );
                Ok(None)
            }
        }
    }
}

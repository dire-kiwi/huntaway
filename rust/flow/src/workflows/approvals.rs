//! An agent's changes to a project's workflows (apps/server/src/workflows/WorkflowApprovals.ts): making one, changing
//! what it does or turning it on, and deleting one ask the user first, as automations do; turning one off or renaming
//! it doesn't. What the user approved is exactly what's applied. A call that was asking when the server stopped
//! carries on with the input it asked about. The approval is a prompt of kind `automation` whose input has `workflow`.

use std::sync::Arc;

use huntaway_protocol::contracts::{
    NewWorkflow, Workflow, WorkflowGraph, WorkflowNode, WorkflowPatch,
};
use huntaway_runs::permissions::prompts::PromptKind;
use huntaway_runs::permissions::{Asker, Permissions};
use huntaway_store::rows::project::ProjectRow;
use serde_json::{Map, Value, json};

use super::check::check_name;
use super::service::Workflows;
use crate::automations::approvals::ToolFail;
use crate::writes::FlowError;

impl From<FlowError> for ToolFail {
    fn from(e: FlowError) -> Self {
        match e {
            FlowError::Board(f) => f.into(),
            other => ToolFail::Other(other.text()),
        }
    }
}

/// What `create_workflow` asks for.
pub struct CreateRequest {
    pub project: ProjectRow,
    pub name: String,
    pub graph: WorkflowGraph,
    pub enabled: bool,
    pub reason: Option<String>,
}

/// What `update_workflow` asks for: what's given, the rest as it is.
pub struct UpdateRequest {
    pub workflow: Workflow,
    pub project: ProjectRow,
    pub name: Option<String>,
    pub graph: Option<WorkflowGraph>,
    pub enabled: Option<bool>,
    pub reason: Option<String>,
}

/// What `delete_workflow` asks for.
pub struct DeleteRequest {
    pub workflow: Workflow,
    pub project: ProjectRow,
    pub reason: Option<String>,
}

fn field<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(v, |x, k| x.as_object()?.get(*k))
}

fn text(v: &Value, path: &[&str]) -> String {
    field(v, path)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn unreadable() -> ToolFail {
    ToolFail::Other("the approved change doesn't read: call it again".into())
}

pub struct WorkflowApprovals {
    pub workflows: Arc<Workflows>,
    pub permissions: Arc<Permissions>,
    pub host_name: String,
}

impl WorkflowApprovals {
    fn db(&self) -> &huntaway_platform::db::Db {
        &self.workflows.engine.p.areas.db
    }

    fn project_ref(&self, p: &ProjectRow) -> Value {
        json!({"id": p.id, "key": p.key, "name": p.name, "host": self.host_name})
    }

    fn asked_by(&self, asker: &Asker) -> Result<Value, ToolFail> {
        let t = self
            .db()
            .read(|c| huntaway_board::tasks::repo::get(c, &asker.run.task_id))?;
        Ok(match t {
            None => Value::Null,
            Some(t) if t.kind == huntaway_protocol::contracts::TaskKind::Task => {
                json!({"id": t.id, "key": t.key, "title": t.title})
            }
            Some(t) => json!({"id": t.id, "title": t.title}),
        })
    }

    /// A workflow as its approval shows it: what it is, with its agent steps' configs by name.
    fn view(
        &self,
        id: &str,
        name: &str,
        enabled: bool,
        graph: &WorkflowGraph,
    ) -> Result<Value, ToolFail> {
        let mut found = vec![];
        for n in &graph.nodes {
            let WorkflowNode::Agent(a) = n else { continue };
            let Some(c) = &a.claude_config_id else {
                continue;
            };
            if let Some(c) = self
                .db()
                .read(|conn| huntaway_store::rows::agent_config::get(conn, c))
                .map_err(huntaway_board::Fail::from)?
            {
                found.push(json!({"node": a.id, "id": c.id, "name": c.name, "agent": c.agent}));
            }
        }
        Ok(json!({"id": id, "name": name, "enabled": enabled, "graph": graph, "configs": found}))
    }

    /// Asks the user to approve `input` for `op` and waits: the input they approved.
    async fn ask(
        &self,
        asker: &Asker,
        op: &str,
        input: &Value,
        name: &str,
    ) -> Result<Value, ToolFail> {
        let answer = self
            .permissions
            .approve(
                asker,
                PromptKind::Automation,
                &format!("{op}_workflow"),
                input,
            )
            .await?;
        match answer {
            Ok(a) => Ok(a),
            Err(why) => {
                if op == "update" {
                    let id = text(input, &["workflow", "id"]);
                    if !id.is_empty() && self.workflows.get(&id).is_err() {
                        return Err(ToolFail::Other(format!(
                            "the workflow \"{name}\" was deleted meanwhile, so nothing was changed"
                        )));
                    }
                }
                let verb = match op {
                    "create" => "creating",
                    "update" => "changing",
                    _ => "deleting",
                };
                let nothing = if op == "create" { "created" } else { "changed" };
                Err(ToolFail::Other(format!(
                    "The user didn't approve {verb} the workflow \"{name}\", so nothing was {nothing}: {why}"
                )))
            }
        }
    }

    /// Makes what an approved input says.
    async fn apply(&self, input: &Value) -> Result<Workflow, ToolFail> {
        let op = text(input, &["op"]);
        let a = field(input, &["apply"]).cloned().unwrap_or(json!({}));
        if op == "create" {
            let graph: WorkflowGraph = match field(&a, &["graph"]) {
                Some(g) => serde_json::from_value(g.clone()).map_err(|_| unreadable())?,
                None => WorkflowGraph {
                    nodes: vec![],
                    edges: vec![],
                },
            };
            return Ok(self.workflows.create(&NewWorkflow {
                project_id: text(input, &["project", "id"]),
                name: text(&a, &["name"]),
                graph,
                enabled: field(&a, &["enabled"]).and_then(Value::as_bool),
            })?);
        }
        let patch: WorkflowPatch = serde_json::from_value(a).map_err(|_| unreadable())?;
        Ok(self
            .workflows
            .update(&text(input, &["workflow", "id"]), &patch)
            .await?)
    }

    fn saved(&self, asker: &Asker) -> Result<Option<Value>, ToolFail> {
        Ok(self
            .permissions
            .asked(&asker.call_id)?
            .filter(Value::is_object))
    }

    async fn again(&self, asker: &Asker, op: &str, input: Value) -> Result<Workflow, ToolFail> {
        let name = text(&input, &["workflow", "name"]);
        let approved = self.ask(asker, op, &input, &name).await?;
        self.apply(&approved).await
    }

    fn input(
        &self,
        op: &str,
        asker: &Asker,
        project: &ProjectRow,
    ) -> Result<Map<String, Value>, ToolFail> {
        let mut v = Map::new();
        v.insert("op".into(), json!(op));
        v.insert("project".into(), self.project_ref(project));
        v.insert("task".into(), self.asked_by(asker)?);
        Ok(v)
    }

    /// `create_workflow`: asks to add it, and adds it once approved.
    pub async fn create(
        &self,
        asker: &Asker,
        request: impl FnOnce() -> Result<CreateRequest, ToolFail>,
    ) -> Result<Workflow, ToolFail> {
        if let Some(before) = self.saved(asker)? {
            return self.again(asker, "create", before).await;
        }
        let r = request()?;
        let (name, graph) = self.workflows.check(&r.project, &r.name, &r.graph)?;
        let mut v = self.input("create", asker, &r.project)?;
        v.insert("workflow".into(), self.view("", &name, r.enabled, &graph)?);
        v.insert("before".into(), Value::Null);
        v.insert("changes".into(), Value::Null);
        v.insert(
            "apply".into(),
            json!({"name": name, "enabled": r.enabled, "graph": graph}),
        );
        v.insert("reason".into(), json!(r.reason));
        let input = Value::Object(v);
        let approved = self.ask(asker, "create", &input, &name).await?;
        self.apply(&approved).await
    }

    /// `update_workflow`: turning it off or renaming it at once; anything else asked about first.
    pub async fn update(
        &self,
        asker: &Asker,
        request: impl FnOnce() -> Result<UpdateRequest, ToolFail>,
    ) -> Result<Workflow, ToolFail> {
        if let Some(before) = self.saved(asker)? {
            return self.again(asker, "update", before).await;
        }
        let r = request()?;
        let w = &r.workflow;
        let mut changes = Map::new();
        let name = match &r.name {
            None => w.name.clone(),
            Some(n) => check_name(n).map_err(ToolFail::Other)?,
        };
        if name != w.name {
            changes.insert("name".into(), json!(name));
        }
        let graph = match &r.graph {
            None => w.graph.clone(),
            Some(g) => self.workflows.check(&r.project, &name, g)?.1,
        };
        if serde_json::to_value(&graph).ok() != serde_json::to_value(&w.graph).ok() {
            changes.insert("graph".into(), json!(graph));
        }
        let enabled = r.enabled.unwrap_or(w.enabled);
        if enabled != w.enabled {
            changes.insert("enabled".into(), json!(enabled));
        }
        let mut keys: Vec<String> = changes.keys().cloned().collect();
        keys.sort();
        if keys.is_empty() {
            return Err(ToolFail::Other("nothing to change".into()));
        }
        if keys.iter().all(|k| k == "name" || k == "enabled") && (!enabled || w.enabled) {
            let patch: WorkflowPatch =
                serde_json::from_value(Value::Object(changes)).map_err(|_| unreadable())?;
            return Ok(self.workflows.update(&w.id, &patch).await?);
        }
        let mut v = self.input("update", asker, &r.project)?;
        v.insert("workflow".into(), self.view(&w.id, &name, enabled, &graph)?);
        v.insert(
            "before".into(),
            self.view(&w.id, &w.name, w.enabled, &w.graph)?,
        );
        v.insert("changes".into(), json!(keys));
        v.insert("apply".into(), Value::Object(changes));
        v.insert("reason".into(), json!(r.reason));
        let input = Value::Object(v);
        let approved = self.ask(asker, "update", &input, &name).await?;
        self.apply(&approved).await
    }

    /// `delete_workflow`: asked about first.
    pub async fn delete(
        &self,
        asker: &Asker,
        request: impl FnOnce() -> Result<DeleteRequest, ToolFail>,
    ) -> Result<Value, ToolFail> {
        let input = match self.saved(asker)? {
            Some(i) => i,
            None => {
                let r = request()?;
                let mut v = self.input("delete", asker, &r.project)?;
                v.insert(
                    "workflow".into(),
                    self.view(
                        &r.workflow.id,
                        &r.workflow.name,
                        r.workflow.enabled,
                        &r.workflow.graph,
                    )?,
                );
                v.insert("before".into(), Value::Null);
                v.insert("changes".into(), Value::Null);
                v.insert("reason".into(), json!(r.reason));
                Value::Object(v)
            }
        };
        let id = text(&input, &["workflow", "id"]);
        let name = text(&input, &["workflow", "name"]);
        if let Err(e) = self.ask(asker, "delete", &input, &name).await {
            if self.workflows.get(&id).is_err() {
                return Err(ToolFail::Other(format!(
                    "the workflow \"{name}\" was deleted meanwhile, so nothing was changed"
                )));
            }
            return Err(e);
        }
        let w = self.workflows.delete(&id).await?;
        Ok(json!({"deleted": true, "id": w.id, "name": w.name}))
    }
}

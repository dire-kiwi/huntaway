//! The workflow tools (apps/server/src/mcp/tools/workflows.ts): listing, creating, changing, deleting and running a
//! project's workflows. Creating one, changing what it does or turning it on, and deleting one ask the user first
//! (`huntaway_flow::workflows::approvals`). A project is resolved as the automation tools resolve it (by id, key, name
//! or former key on the boards the caller can use); a workflow by id, or by name in its project.

use std::sync::Arc;

use huntaway_flow::automations::approvals::ToolFail;
use huntaway_flow::workflows::approvals::{
    CreateRequest, DeleteRequest, UpdateRequest, WorkflowApprovals,
};
use huntaway_flow::workflows::read::read_graph;
use huntaway_flow::workflows::{WorkflowEngine, Workflows};
use huntaway_flow::writes::FlowError;
use huntaway_protocol::contracts::Workflow;
use huntaway_runs::permissions::Asker;
use huntaway_store::rows::project::ProjectRow;
use serde_json::{Map, Value, json};

use crate::automations::Reach;
use crate::board::common::{MAX_HOPS, next_hops, too_many_hops};
use crate::params;
use crate::servers::{McpServers, RegisteredTool, ToolDef};
use crate::tool::{BOARD_SERVER, Caller, ToolError, own_thread};

fn told(e: ToolFail) -> ToolError {
    match e {
        ToolFail::NotFound(m) => ToolError::not_found(m),
        ToolFail::Other(m) => ToolError::other(m),
        ToolFail::Defect(m) => ToolError::defect(m),
    }
}

fn flow_told(e: FlowError) -> ToolError {
    told(e.into())
}

fn tool_fail(e: ToolError) -> ToolFail {
    if e.not_found {
        ToolFail::NotFound(e.message)
    } else if e.defect {
        ToolFail::Defect(e.message)
    } else {
        ToolFail::Other(e.message)
    }
}

/// A string argument, or None when it's left out or blank (`given`).
fn given(args: &Map<String, Value>, k: &str) -> Option<String> {
    args.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn to_json<T: serde::Serialize>(v: &T) -> Result<Value, ToolError> {
    serde_json::to_value(v).map_err(|e| ToolError::defect(e.to_string()))
}

struct WorkflowTools {
    workflows: Arc<Workflows>,
    engine: Arc<WorkflowEngine>,
    approvals: WorkflowApprovals,
    reach: Reach,
}

impl WorkflowTools {
    fn asker(caller: &Caller) -> Result<Asker, ToolError> {
        let (run, _) = caller.local().ok_or_else(|| ToolError::other("no run"))?;
        Ok(Asker::new(run.clone(), caller.call_id.clone()))
    }

    fn list_of(&self, project: &str) -> Result<Vec<Workflow>, ToolError> {
        self.workflows.list(project).map_err(flow_told)
    }

    /// The workflow an agent names in `workflow_id`: its id, or its name in `project_id` (or the agent's own project).
    fn resolve(
        &self,
        caller: &Caller,
        args: &Map<String, Value>,
    ) -> Result<(Workflow, ProjectRow), ToolError> {
        let raw = args
            .get("workflow_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        let r = huntaway_prompts::js::trim(raw).to_owned();
        if let Ok(w) = self.workflows.get(&r) {
            let p = self
                .reach
                .project(caller, &w.project_id, None)
                .map_err(|_| ToolError::not_found(format!("workflow {r}")))?;
            return Ok((w, p));
        }
        let p = self.reach.project_or_own(
            caller,
            given(args, "project_id").as_deref(),
            given(args, "profile").as_deref(),
        )?;
        let lower = r.to_lowercase();
        let named: Vec<Workflow> = self
            .list_of(&p.id)?
            .into_iter()
            .filter(|w| w.name.to_lowercase() == lower)
            .collect();
        match named.as_slice() {
            [] => Err(ToolError::not_found(format!(
                "workflow {r} in {} (use list_workflows)",
                p.key
            ))),
            [one] => Ok((one.clone(), p)),
            _ => Err(ToolError::other(format!(
                "{} has several workflows named {r}; give its id (see list_workflows)",
                p.key
            ))),
        }
    }

    fn graph_of(v: &Value) -> Result<huntaway_protocol::contracts::WorkflowGraph, ToolError> {
        read_graph(v).map_err(|why| ToolError::other(format!("graph: {why}")))
    }

    async fn list(&self, args: Map<String, Value>, caller: Caller) -> Result<Value, ToolError> {
        let p = self.reach.project_or_own(
            &caller,
            given(&args, "project_id").as_deref(),
            given(&args, "profile").as_deref(),
        )?;
        let list = self.list_of(&p.id)?;
        Ok(json!({
            "project": {"id": p.id, "key": p.key, "name": p.name},
            "workflows": to_json(&list)?,
        }))
    }

    async fn create(&self, args: Map<String, Value>, caller: Caller) -> Result<Value, ToolError> {
        let asker = Self::asker(&caller)?;
        let w = self
            .approvals
            .create(&asker, || {
                let project = self
                    .reach
                    .project_or_own(
                        &caller,
                        given(&args, "project_id").as_deref(),
                        given(&args, "profile").as_deref(),
                    )
                    .map_err(tool_fail)?;
                Ok(CreateRequest {
                    project,
                    name: args
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    graph: Self::graph_of(args.get("graph").unwrap_or(&Value::Null))
                        .map_err(tool_fail)?,
                    enabled: args.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                    reason: given(&args, "reason"),
                })
            })
            .await
            .map_err(told)?;
        to_json(&w)
    }

    async fn update(&self, args: Map<String, Value>, caller: Caller) -> Result<Value, ToolError> {
        let asker = Self::asker(&caller)?;
        let w = self
            .approvals
            .update(&asker, || {
                let (workflow, project) = self.resolve(&caller, &args).map_err(tool_fail)?;
                let graph = match args.get("graph") {
                    None => None,
                    Some(g) => Some(Self::graph_of(g).map_err(tool_fail)?),
                };
                Ok(UpdateRequest {
                    workflow,
                    project,
                    name: args.get("name").and_then(Value::as_str).map(str::to_owned),
                    graph,
                    enabled: args.get("enabled").and_then(Value::as_bool),
                    reason: given(&args, "reason"),
                })
            })
            .await
            .map_err(told)?;
        to_json(&w)
    }

    async fn delete(&self, args: Map<String, Value>, caller: Caller) -> Result<Value, ToolError> {
        let asker = Self::asker(&caller)?;
        self.approvals
            .delete(&asker, || {
                let (workflow, project) = self.resolve(&caller, &args).map_err(tool_fail)?;
                Ok(DeleteRequest {
                    workflow,
                    project,
                    reason: given(&args, "reason"),
                })
            })
            .await
            .map_err(told)
    }

    async fn run(&self, args: Map<String, Value>, caller: Caller) -> Result<Value, ToolError> {
        // Its steps' prompts are the workflow's, at 0 hops; but an agent past the limit doesn't wake more agents.
        if next_hops(&caller) > MAX_HOPS {
            return Err(ToolError::other(too_many_hops("The workflow wasn't run")));
        }
        let profile = given(&args, "profile");
        let (w, p) = self.resolve(&caller, &args)?;
        let raw = args.get("task_id").and_then(Value::as_str).unwrap_or("");
        let r = huntaway_prompts::js::trim(raw).to_owned();
        let t = self
            .reach
            .task(&caller, &r, profile.as_deref())
            .map_err(|e| {
                if e.not_found {
                    ToolError::other(format!("task {r} not found in {}", p.key))
                } else {
                    e
                }
            })?;
        let task = self
            .reach
            .db
            .read(|c| huntaway_store::rows::task::get(c, &t))
            .map_err(|e| ToolError::defect(e.to_string()))?;
        if task.as_ref().and_then(|x| x.project_id.as_deref()) != Some(p.id.as_str()) {
            return Err(ToolError::other(format!(
                "task {r} isn't in {}, the workflow's project",
                p.key
            )));
        }
        match self.engine.run(&w.id, &t).await {
            Ok(run) => to_json(&run),
            Err(FlowError::Refused { reason, .. }) => Err(ToolError::other(reason)),
            Err(FlowError::Board(huntaway_board::Fail::Error(
                huntaway_protocol::errors::RpcError::NotFound { what, id },
            ))) => Err(ToolError::not_found(format!("{what} {id}"))),
            Err(e) => Err(flow_told(e)),
        }
    }
}

fn drop_nulls(args: Map<String, Value>) -> Map<String, Value> {
    args.into_iter().filter(|(_, v)| !v.is_null()).collect()
}

/// Puts the workflow tools in their stubs' places on the board's server.
pub fn register(
    servers: &McpServers,
    workflows: Arc<Workflows>,
    permissions: Arc<huntaway_runs::permissions::Permissions>,
    host_name: &str,
) {
    let engine = workflows.engine.clone();
    let tools = Arc::new(WorkflowTools {
        approvals: WorkflowApprovals {
            workflows: workflows.clone(),
            permissions,
            host_name: host_name.to_owned(),
        },
        reach: Reach {
            db: engine.p.areas.db.clone(),
            host_name: host_name.to_owned(),
        },
        workflows,
        engine,
    });
    let mut out = vec![];
    for name in [
        "list_workflows",
        "create_workflow",
        "update_workflow",
        "delete_workflow",
        "run_workflow",
    ] {
        let Some(mut def) = ToolDef::built_in(BOARD_SERVER, name) else {
            continue;
        };
        // Nulls dropped before the arguments are decoded, as `boardTool` does: so the decoding is the handler's.
        let node = def.params.take();
        let tools = tools.clone();
        out.push(RegisteredTool::new(def, move |args, caller| {
            let tools = tools.clone();
            let node = node.clone();
            async move {
                let args = drop_nulls(args);
                if let Some(node) = &node
                    && let Err(why) = params::decode(node, &Value::Object(args.clone()))
                {
                    return Err(ToolError::other(format!(
                        "{name}'s arguments don't fit its schema: {why}"
                    )));
                }
                own_thread(&caller, name)?;
                match name {
                    "list_workflows" => tools.list(args, caller).await,
                    "create_workflow" => tools.create(args, caller).await,
                    "update_workflow" => tools.update(args, caller).await,
                    "delete_workflow" => tools.delete(args, caller).await,
                    _ => tools.run(args, caller).await,
                }
            }
        }));
    }
    servers.add(BOARD_SERVER, out);
}

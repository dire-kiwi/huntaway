//! The flow area as the composition root builds it (`Main.ts`'s `Reviews`, `Summaries`, `ReviewStats`, `InReview`,
//! `Merges`, `MergeGate`, `MergeTargets` and `StackThreads` layers; `StackTitles` is the runs area's, R3.6): `huntaway-flow`'s services over
//! the board's areas, the runs area and the git area. Built in `main.rs` after the runs area (`Server::flow()`); it
//! registers the merge facts with the board (`Merges.registered`; the workflow engine registers its `WorkflowFacts` as
//! it is made) and the gate with the questions (`MergeGate.registered`).

use std::sync::Arc;

use huntaway_flow::merge::facts::MergeFacts;
use huntaway_flow::merge::gate::{GateDecider, MergeGate};
use huntaway_flow::merge::merge_targets::MergeTargets;
use huntaway_flow::merge::merges::Merges;
use huntaway_flow::merge::stack_threads::StackThreads;
use huntaway_flow::review::in_review::InReview;
use huntaway_flow::review::reviews::Reviews;
use huntaway_flow::review::summaries::Summaries;
use huntaway_flow::workflows::{WorkflowEngine, WorkflowParts, Workflows};
use huntaway_threads::readers::ThreadReaders;

use crate::rpc::Server;
use crate::runs_area::RunsArea;

pub struct FlowArea {
    /// R5.4: reviews (`Reviews`) and the summaries of a passed review's changes (`Summaries`).
    pub reviews: Arc<Reviews>,
    pub summaries: Arc<Summaries>,
    /// R5.4: the pull requests of tasks waiting in In review (`InReview.sweep`); `main.rs` spawns its watcher.
    pub in_review: Arc<InReview>,
    /// R5.5: the merge queue, its gate, and where held tasks go.
    pub merges: Arc<Merges>,
    pub gate: Arc<MergeGate>,
    pub targets: Arc<MergeTargets>,
    /// HE-105: each stack's own thread.
    pub stack_threads: Arc<StackThreads>,
    /// R7.4: the workflows' runs (`WorkflowEngine`) and their changes (`Workflows`).
    pub engine: Arc<WorkflowEngine>,
    pub workflows: Arc<Workflows>,
}

impl FlowArea {
    pub fn new(server: &Server, runs: &RunsArea) -> FlowArea {
        let readers = Arc::new(ThreadReaders::new(server.db.clone()));
        let git = server.git();
        let areas = server.areas.clone();
        let in_review = InReview::new(
            areas.clone(),
            git.github.prs.clone(),
            runs.runs.clone(),
            server.threads.clone(),
            readers.clone(),
        );
        let summaries = Arc::new(Summaries {
            areas: areas.clone(),
            runs: runs.runs.clone(),
            facts: runs.runs.facts().clone(),
            base: git.base.clone(),
            threads: server.threads.clone(),
            readers: readers.clone(),
            meter: Some(runs.meter.clone()),
        });
        let reviews = Arc::new(Reviews {
            areas: areas.clone(),
            runs: runs.runs.clone(),
            facts: runs.runs.facts().clone(),
            base: git.base.clone(),
            threads: server.threads.clone(),
            readers: readers.clone(),
            meter: Some(runs.meter.clone()),
            summaries: summaries.clone(),
        });
        let engine = WorkflowEngine::new(WorkflowParts {
            areas: areas.clone(),
            runs: runs.runs.clone(),
            facts: runs.runs.facts().clone(),
            base: git.base.clone(),
            gh: Some(git.github.gh.clone()),
            threads: server.threads.clone(),
            readers: readers.clone(),
            reviews: reviews.clone(),
            meter: Some(runs.meter.clone()),
        });
        let workflows = Arc::new(Workflows {
            engine: engine.clone(),
            permissions: Some(server.permissions.clone()),
        });
        let gate = Arc::new(MergeGate {
            areas: areas.clone(),
            runs: runs.runs.clone(),
            base: git.base.clone(),
            threads: server.threads.clone(),
            readers,
        });
        let merges = Arc::new(Merges {
            areas: areas.clone(),
            runs: runs.runs.clone(),
            gate: gate.clone(),
            base: git.base.clone(),
            threads: server.threads.clone(),
        });
        let targets = Arc::new(MergeTargets {
            areas: areas.clone(),
            runs: runs.runs.clone(),
            base: git.base.clone(),
            restack: git.restack.clone(),
            pull_requests: git.github.pull_requests.clone(),
            threads: server.threads.clone(),
        });
        // The facts a task's move to Ready for merge (or a new target) is decided with, read from git and GitHub.
        areas.register_merge_facts(Arc::new(MergeFacts {
            base: git.base.clone(),
            pull_requests: git.github.pull_requests.clone(),
        }));
        // A merge approval card's answer is the gate's decision.
        server
            .questions
            .on_merge_approval(Arc::new(GateDecider(gate.clone())));
        let stack_threads = Arc::new(StackThreads::new(server.areas.clone()));
        // HE-105: a level's agent is told of its stack's own thread, made the first time a level runs.
        runs.prompts.set_stack_threads(Arc::new({
            let threads = stack_threads.clone();
            move |id| threads.thread(id).ok()
        }));
        FlowArea {
            reviews,
            summaries,
            in_review,
            merges,
            gate,
            targets,
            stack_threads,
            engine,
            workflows,
        }
    }
}

/// The area as an `Arc`, for the server and the reactor.
pub fn build(server: &Server, runs: &RunsArea) -> Arc<FlowArea> {
    Arc::new(FlowArea::new(server, runs))
}

/// The reviewers' tool (mcp/tools/review.ts): `submit_review`, in its stub's place on the board's server. Its verdict
/// is recorded on the reviewer's part of the review (`Reviews::submit`) and acted on when the reviewer's run ends. As
/// `threadTool` does, null arguments are dropped and a list given as one string is a list of one, before its
/// parameters are decoded. A workflow step's verdict (6.6) is the workflow engine's (`WorkflowEngine::submit`).
pub fn register_tools(servers: &huntaway_mcp::servers::McpServers, flow: Arc<FlowArea>) {
    use huntaway_mcp::servers::{RegisteredTool, ToolDef};
    use huntaway_mcp::tool::{ToolError, own_thread};
    use serde_json::{Value, json};

    const TOOL: &str = "submit_review";
    let Some(mut def) = ToolDef::built_in(huntaway_mcp::tool::BOARD_SERVER, TOOL) else {
        return;
    };
    let node = def.params.take();
    let tool = RegisteredTool::new(def, move |args, caller| {
        let flow = flow.clone();
        let node = node.clone();
        async move {
            let (run, thread) = own_thread(&caller, TOOL)?;
            let as_list = |v: Value| match v {
                Value::String(s) if s.trim().is_empty() => json!([]),
                Value::String(s) => json!([s]),
                other => other,
            };
            let mut args: serde_json::Map<String, Value> =
                args.into_iter().filter(|(_, v)| !v.is_null()).collect();
            for k in ["serious_issues", "minor_issues"] {
                if let Some(v) = args.remove(k) {
                    args.insert(k.to_owned(), as_list(v));
                }
            }
            if let Some(node) = &node
                && let Err(why) = huntaway_mcp::params::decode(node, &Value::Object(args.clone()))
            {
                return Err(ToolError::other(format!(
                    "{TOOL}'s arguments don't fit its schema: {why}"
                )));
            }
            let strings = |k: &str| -> Option<Vec<String>> {
                args.get(k).and_then(Value::as_array).map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect()
                })
            };
            let submitted = huntaway_flow::review::model::Submitted {
                verdict: args
                    .get("verdict")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                summary: args
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                serious_issues: strings("serious_issues").unwrap_or_default(),
                minor_issues: strings("minor_issues"),
            };
            let task = flow
                .reviews
                .areas
                .db
                .read(|c| huntaway_board::tasks::repo::get(c, &thread.id))
                .map_err(|e| ToolError::defect(format!("{e:?}")))?
                .ok_or_else(|| ToolError::other("unknown task"))?;
            // 6.6: a workflow's verdict step's, recorded on its step.
            if WorkflowEngine::is_workflow_thread(&task) {
                return match flow
                    .engine
                    .submit(
                        &task,
                        &run.id,
                        &submitted.verdict,
                        submitted.summary.as_deref(),
                        &submitted.serious_issues,
                    )
                    .await
                {
                    Ok((ok, note)) => Ok(json!({ "ok": ok, "note": note })),
                    Err(e) => Err(ToolError::other(e.text())),
                };
            }
            match flow.reviews.submit(&task, &run.id, &submitted).await {
                Ok((ok, note)) => Ok(json!({ "ok": ok, "note": note })),
                Err(e) => Err(ToolError::other(e.text())),
            }
        }
    });
    servers.add(huntaway_mcp::tool::BOARD_SERVER, vec![tool]);
}

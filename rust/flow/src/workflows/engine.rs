//! Running a project's workflows on its tasks (apps/server/src/workflows/WorkflowEngine.ts and engine/*: core.ts,
//! start.ts, advance.ts, agentStep.ts, stop.ts, columns.ts): starting a run, advancing it node by node, its agent
//! steps, its end, stopping it, and picking runs up at startup. The graph's semantics are `graph`'s pure functions; a
//! run's state is one row rewritten under the run's lock (`LockKey::WorkflowRun`). The engine never moves a task by
//! itself: it calls the board's `tasks_update` with `Actor::Workflow`, and the reactor carries the consequences (a move
//! into a column starts that column's workflows through [`WorkflowEngine::on_status`]).
//!
//! What it does in the background (a start the reactor asked for, an advance after a step's end) runs on tokio tasks it
//! counts, so tests wait on [`WorkflowEngine::idle`]; what fails there is said on the task.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use huntaway_agents::context_meter::ContextMeter;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::lanes::is_handoff;
use huntaway_board::tasks::repo as tasks;
use huntaway_board::{Areas, Fail, new_id, now};
use huntaway_git::TaskBase;
use huntaway_git::github::gh::{Gh, GhRun, account_of};
use huntaway_platform::changes::{Actor, Change, ReviewOutcome};
use huntaway_platform::keyed_lock::LockKey;
use huntaway_prompts::build::project::{project_merge, project_review, project_start};
use huntaway_prompts::js::trim as js_trim;
use huntaway_prompts::texts::review::{REPLIES, UserReplies};
use huntaway_prompts::texts::workflow::{
    StepOutput, WorkflowStepFacts, WorkflowWork, workflow_fixes, workflow_merge_finish,
    workflow_step,
};
use huntaway_protocol::contracts::{
    AgentNode, COLUMN_ROUNDS, ColumnNode, ConditionNode, OpenPrNode, SendNode, SplitNode, Status,
    Task, TaskKind, TaskPatch, TaskType, TaskWorkflowRuns, TaskWorkflowRunsWorkflowsItem,
    WorkflowNode, WorkflowNodeRun, WorkflowNodeRunVerdict, WorkflowNodeState, WorkflowOutput,
    WorkflowRun, WorkflowRunSource, WorkflowRunState, WorktreeState,
};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::thread::NoticeLevel;
use huntaway_runs::Outcome;
use huntaway_runs::launch::LaunchFacts;
use huntaway_runs::queue::Outgoing;
use huntaway_runs::service::Runs;
use huntaway_store::rows::json::Agent;
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::review::{self as review_rows, NewThread};
use huntaway_store::rows::task as task_rows;
use huntaway_store::rows::workflow as rows;
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::Threads;
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Map, Value, json};
use tokio::sync::watch;

use super::graph::{
    ProjectPrompts, RunState, ValueSource, agent_works, asks_finish, changed_since, column_node,
    column_text, column_works, done_note, end_nodes, exhausted_reason, failed_steps, flow_edges,
    graph_node, input_value, is_data, kept_path, last_ran, merge_finish_then, merge_left_reason,
    moved_reason, node_run, opens_pr, out_of_rounds_reason, path_name, pick_path, plain_check,
    plan, release_reason, run_issues, run_node, settle, start_node, status_label,
    takes_start_prompt, trigger_node, upstream, waiting_column, wire, with_node, with_note,
};
use super::store::{self, emit_runs_changed};
use crate::review::model::label;
use crate::review::reviews::Reviews;
use crate::review::work::{read_work, rev_parse};
use crate::writes::{FlowError, R};

/// How many runs in a row moves may start on a task (counting the first), before the next isn't started.
pub const MAX_CHAIN: i64 = 10;

/// What a node did. `port` None: it ended without one (a column, whose outcome is the next run's; a condition's error).
#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    pub state: WorkflowNodeState,
    pub port: Option<String>,
    pub text: Option<String>,
}

fn done_port(port: &str, text: Option<String>) -> Done {
    Done {
        state: WorkflowNodeState::Done,
        port: Some(port.into()),
        text,
    }
}

fn done_failed(why: impl Into<String>) -> Done {
    Done {
        state: WorkflowNodeState::Failed,
        port: Some("failed".into()),
        text: Some(why.into()),
    }
}

fn done_none() -> Done {
    Done {
        state: WorkflowNodeState::Done,
        port: None,
        text: None,
    }
}

/// The column node whose work a task's agent's run did, which takes the task on once that run ends (`FinishDue`).
pub use huntaway_board::workflow_facts::FinishDue;

/// What starts a run.
#[derive(Debug, Clone, Default)]
pub struct StartOptions {
    pub manual: bool,
    /// `status`, `finished` or `merged` (ignored when `manual`).
    pub on: Option<WorkflowRunSource>,
    pub at: Option<String>,
    pub chain: i64,
}

/// What the engine works with.
pub struct WorkflowParts {
    pub areas: Arc<Areas>,
    pub runs: Arc<Runs>,
    pub facts: Arc<LaunchFacts>,
    pub base: Arc<TaskBase>,
    /// The gh tools, for `open_pr` (none: it fails saying so).
    pub gh: Option<Arc<Gh>>,
    pub threads: Arc<Threads>,
    pub readers: Arc<ThreadReaders>,
    /// The task's Stop stops its review first (`Reviews.stopTask`).
    pub reviews: Arc<Reviews>,
    pub meter: Option<Arc<ContextMeter>>,
}

type Random = Box<dyn FnMut() -> f64 + Send>;

pub struct WorkflowEngine {
    pub p: WorkflowParts,
    chains: Mutex<HashMap<String, i64>>,
    background: watch::Sender<usize>,
    random: Mutex<Random>,
    /// Where `open_pr` pushes and opens pull requests, in place of the task's remotes (tests).
    open_pr_target: Mutex<Option<(String, String)>>,
}

type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

fn fail_text(e: &Fail) -> String {
    FlowError::Board(e.clone()).text()
}

fn not_found(what: &str, id: &str) -> FlowError {
    FlowError::Board(Fail::Error(RpcError::not_found(what, id)))
}

/// A task's row, which TaskBase reads.
fn task_row(areas: &Areas, id: &str) -> R<Option<huntaway_store::rows::task::TaskRow>> {
    Ok(areas.db.read(|c| task_rows::get(c, id))?)
}

fn project_prompts(p: Option<&ProjectRow>) -> ProjectPrompts {
    ProjectPrompts {
        start: project_start(p.and_then(|p| p.start_prompt.as_deref())),
        review: project_review(p.and_then(|p| p.review_prompt.as_deref())),
        merge: project_merge(p.and_then(|p| p.merge_prompt.as_deref())),
    }
}

fn first_line(s: &str) -> String {
    s.split('\n').next().unwrap_or("").to_owned()
}

impl WorkflowEngine {
    /// The engine, its reader of a task's workflows registered with the board (`WorkflowEngine.registered`): the
    /// prompts, a run's end and the merge queue read them through `Areas::workflow_facts`.
    pub fn new(p: WorkflowParts) -> Arc<WorkflowEngine> {
        let engine = Arc::new(WorkflowEngine {
            p,
            chains: Mutex::new(HashMap::new()),
            background: watch::channel(0).0,
            random: Mutex::new(Box::new(|| {
                let mut b = [0u8; 8];
                let _ = getrandom::fill(&mut b);
                (u64::from_le_bytes(b) >> 11) as f64 / (1u64 << 53) as f64
            })),
            open_pr_target: Mutex::new(None),
        });
        engine
            .p
            .areas
            .register_workflow_facts(Arc::new(EngineFacts(Arc::downgrade(&engine))));
        engine
    }

    /// The random numbers (in [0, 1)) A/B tests pick their paths by (tests give their own).
    pub fn set_random(&self, f: impl FnMut() -> f64 + Send + 'static) {
        *self.random.lock().unwrap_or_else(|e| e.into_inner()) = Box::new(f);
    }

    /// Where `open_pr` pushes (`remote`) and opens pull requests (`OWNER/REPO`), in place of the task's remotes.
    pub fn set_open_pr_target(&self, target: Option<(String, String)>) {
        *self
            .open_pr_target
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = target;
    }

    fn areas(&self) -> &Areas {
        &self.p.areas
    }

    fn notice(&self, task: &str, level: NoticeLevel, text: &str, detail: Option<&str>) {
        let _ = self.p.threads.notice(task, level, text, detail);
    }

    fn task(&self, id: &str) -> R<Option<Task>> {
        Ok(self.areas().db.read(|c| tasks::get(c, id))?)
    }

    fn project(&self, id: Option<&str>) -> R<Option<ProjectRow>> {
        let Some(id) = id else { return Ok(None) };
        Ok(self
            .areas()
            .db
            .read(|c| huntaway_store::rows::project::get(c, id))?)
    }

    fn workflow(&self, id: &str) -> R<Option<huntaway_protocol::contracts::Workflow>> {
        Ok(self.areas().db.read(|c| store::get(c, id))?)
    }

    fn workflow_name(&self, id: &str) -> String {
        self.workflow(id)
            .ok()
            .flatten()
            .map(|w| w.name)
            .unwrap_or_default()
    }

    pub fn get_run(&self, id: &str) -> R<Option<RunState>> {
        Ok(self.areas().db.read(|c| store::get_run(c, id))?)
    }

    fn running(&self, task: Option<&str>) -> R<Vec<RunState>> {
        Ok(self.areas().db.read(|c| store::running(c, task))?)
    }

    fn earlier_runs(
        &self,
        workflow: &str,
        task: &str,
        except: &str,
        done: bool,
    ) -> R<Vec<RunState>> {
        Ok(self
            .areas()
            .db
            .read(|c| store::earlier_runs(c, workflow, task, except, done))?)
    }

    fn latest_task_run(&self, task: &str) -> R<Option<String>> {
        Ok(self.areas().db.read(|c| review_rows::latest_run(c, task))?)
    }

    fn later_run(&self, task: &str, after: Option<&str>) -> R<bool> {
        Ok(self
            .areas()
            .db
            .read(|c| review_rows::later_run(c, task, after))?)
    }

    fn chain_of(&self, run: &str) -> i64 {
        self.chains
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(run)
            .copied()
            .unwrap_or(0)
    }

    fn forget_chain(&self, run: &str) {
        self.chains
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(run);
    }

    /// Where a run's values are read from.
    fn value_source(
        &self,
        workflow: (&str, &str, &huntaway_protocol::contracts::WorkflowGraph),
        task: &Task,
        project: Option<&ProjectRow>,
        run: Option<&RunState>,
    ) -> R<ValueSource> {
        let (id, name, graph) = workflow;
        let earlier = self.earlier_runs(
            id,
            &task.id,
            run.map(|r| r.id.as_str()).unwrap_or(""),
            false,
        )?;
        Ok(ValueSource {
            graph: run
                .map(|r| r.graph.clone())
                .unwrap_or_else(|| graph.clone()),
            workflow: name.to_owned(),
            task: task.clone(),
            key: task.key.clone(),
            run: run.cloned(),
            earlier,
            project_prompts: project_prompts(project),
        })
    }

    /// Changes run `id` under its lock, in one transaction: `f` sees it as it is and returns it as it's to be (saved,
    /// with `workflow_runs_changed`, when it's another value) and what to give back. None when the run is gone.
    async fn with_run<A>(
        &self,
        id: &str,
        f: impl FnOnce(&RunState) -> (RunState, A),
    ) -> R<Option<A>> {
        let _held = self
            .areas()
            .locks
            .lock(LockKey::WorkflowRun(id.to_owned()))
            .await;
        self.areas().db.tx(|tx| -> R<Option<A>> {
            let Some(run) = store::get_run(tx, id)? else {
                return Ok(None);
            };
            let (next, out) = f(&run);
            if next != run {
                rows::save_run(tx, &store::run_row(&next))?;
                emit_runs_changed(tx, &next.task_id);
            }
            Ok(Some(out))
        })
    }

    /// Records what node `id` did, if the run is still going and the node still running. The run as saved, or None.
    async fn record(&self, run_id: &str, id: &str, done: Done) -> R<Option<RunState>> {
        Ok(self
            .with_run(run_id, |run| {
                if run.state != WorkflowRunState::Running
                    || run_node(&run.nodes, id).state != WorkflowNodeState::Running
                {
                    return (run.clone(), None);
                }
                let at = now();
                let mut next = RunState {
                    updated_at: at.clone(),
                    ..run.clone()
                };
                with_node(&mut next.nodes, id, |mut r| {
                    r.port = done.port.clone();
                    if done.text.is_some() {
                        r.text = done.text.clone();
                    }
                    r.state = done.state;
                    r.finished_at = Some(at.clone());
                    r
                });
                (next.clone(), Some(next))
            })
            .await?
            .flatten())
    }

    // ---------- the background ----------

    fn spawn_counted(self: &Arc<Self>, task: String, what: String, fut: BoxFut<'static, R<()>>) {
        self.background.send_modify(|n| *n += 1);
        let me = self.clone();
        tokio::spawn(async move {
            if let Err(e) = fut.await {
                tracing::warn!(module = "workflows", "task={task} {what}: {e:?}");
                me.notice(&task, NoticeLevel::Warning, &what, Some(&e.text()));
            }
            me.background.send_modify(|n| *n -= 1);
        });
    }

    /// Waits until what the engine does in the background has finished (tests).
    pub async fn idle(&self) {
        let mut rx = self.background.subscribe();
        let _ = rx.wait_for(|n| *n == 0).await;
    }

    fn advance_later(self: &Arc<Self>, task: &str, run: &str) {
        let me = self.clone();
        let run = run.to_owned();
        self.spawn_counted(
            task.to_owned(),
            "Couldn't go on with the workflow".into(),
            Box::pin(async move { me.advance(&run).await }),
        );
    }

    // ---------- starting runs ----------

    fn skip<T>(manual: bool, reason: &str) -> R<Option<T>> {
        if manual {
            Err(FlowError::conflict(format!(
                "Can't run the workflow: {reason}"
            )))
        } else {
            Ok(None)
        }
    }

    /// Under the task's start lock: checks and records the run.
    async fn start_locked(
        &self,
        workflow_id: &str,
        task_id: &str,
        o: &StartOptions,
    ) -> R<
        Option<(
            RunState,
            Task,
            huntaway_protocol::contracts::Workflow,
            ProjectRow,
            WorkflowNode,
            bool,
        )>,
    > {
        let Some(w) = self.workflow(workflow_id)? else {
            return Err(not_found("workflow", workflow_id));
        };
        let Some(task) = self.task(task_id)? else {
            return Err(not_found("task", task_id));
        };
        if task.kind != TaskKind::Task || task.project_id.as_deref() != Some(w.project_id.as_str())
        {
            return Err(FlowError::invalid(
                "a workflow runs only on its own project's tasks",
            ));
        }
        let Some(project) = self.project(Some(&w.project_id))? else {
            return Err(not_found("project", &w.project_id));
        };
        let manual = o.manual;
        let on = o.on.unwrap_or(WorkflowRunSource::Status);
        if project.archived_at.is_some() {
            return Self::skip(manual, "the project is archived");
        }
        if !manual && (!w.enabled || !project.use_workflows) {
            return Ok(None);
        }
        let from: Option<WorkflowNode> = if manual {
            trigger_node(&w.graph).cloned().or_else(|| {
                column_node(&w.graph, task.status)
                    .cloned()
                    .map(WorkflowNode::Column)
            })
        } else if let Some(at) = &o.at {
            graph_node(&w.graph, at).cloned()
        } else {
            let s = match on {
                WorkflowRunSource::Finished => Status::InProgress,
                WorkflowRunSource::Merged => Status::ReadyForMerge,
                _ => task.status,
            };
            column_node(&w.graph, s).cloned().map(WorkflowNode::Column)
        };
        let Some(from) = from else {
            return Self::skip(
                manual,
                &format!(
                    "it has no start, nor a node for the task's column ({})",
                    status_label(task.status)
                ),
            );
        };
        if !manual {
            let WorkflowNode::Column(c) = &from else {
                return Ok(None);
            };
            if on == WorkflowRunSource::Status && c.status != task.status {
                return Ok(None);
            }
            if on == WorkflowRunSource::Finished && (task.status == Status::Done || task.merging) {
                return Ok(None);
            }
            if on == WorkflowRunSource::Merged
                && task.status != Status::Done
                && !(task.status == Status::ReadyForMerge && !task.merging)
            {
                return Ok(None);
            }
        }
        let waits = !manual && on == WorkflowRunSource::Status && agent_works(&from, &w.graph);
        if !manual
            && !waits
            && on != WorkflowRunSource::Finished
            && !flow_edges(&w.graph).iter().any(|e| e.from == from.id())
        {
            return Ok(None);
        }
        let task_run = self.latest_task_run(&task.id)?;
        if on != WorkflowRunSource::Merged && self.p.runs.is_running(&task.id) {
            return Self::skip(manual, "the task's agent is still working");
        }
        let previous = self
            .areas()
            .db
            .read(|c| store::latest_run(c, &w.id, &task.id))?;
        let same = self.running(Some(&task.id))?.iter().any(|r| {
            r.workflow_id == w.id
                && r.nodes
                    .get(from.id())
                    .is_some_and(|n| n.start == Some(true))
        });
        if same {
            return Self::skip(manual, "it's already running on this task");
        }
        if !manual
            && matches!(on, WorkflowRunSource::Finished | WorkflowRunSource::Merged)
            && previous
                .as_ref()
                .is_some_and(|p| p.source == on && p.task_run == task_run)
        {
            return Ok(None);
        }
        let dir = match (task.worktree_state, &task.worktree_path) {
            (WorktreeState::Ready, Some(p)) => Some(p.clone()),
            _ => None,
        };
        let head = match &dir {
            Some(d) => rev_parse(&self.p.base.git, d, "HEAD").await,
            None => None,
        };
        let at = now();
        let mut nodes: IndexMap<String, WorkflowNodeRun> = IndexMap::new();
        for n in &w.graph.nodes {
            if is_data(n) {
                continue;
            }
            let r = if n.id() != from.id() {
                node_run(WorkflowNodeState::Pending)
            } else if waits {
                WorkflowNodeRun {
                    start: Some(true),
                    started_at: Some(at.clone()),
                    ..node_run(WorkflowNodeState::Running)
                }
            } else {
                WorkflowNodeRun {
                    port: Some(
                        if matches!(n, WorkflowNode::Trigger(_)) {
                            "out"
                        } else {
                            "done"
                        }
                        .into(),
                    ),
                    start: Some(true),
                    started_at: Some(at.clone()),
                    finished_at: Some(at.clone()),
                    ..node_run(WorkflowNodeState::Done)
                }
            };
            nodes.insert(n.id().to_owned(), r);
        }
        let run = RunState {
            id: new_id(),
            workflow_id: w.id.clone(),
            task_id: task.id.clone(),
            source: if manual {
                WorkflowRunSource::Manual
            } else {
                on
            },
            state: WorkflowRunState::Running,
            head,
            task_run: task_run.clone(),
            graph: w.graph.clone(),
            nodes,
            rounds: if manual {
                IndexMap::new()
            } else {
                previous.map(|p| p.rounds).unwrap_or_default()
            },
            detail: None,
            created_at: at.clone(),
            updated_at: at.clone(),
            finished_at: None,
        };
        if on != WorkflowRunSource::Merged
            && (self.later_run(&task.id, task_run.as_deref())? || self.p.runs.is_running(&task.id))
        {
            return Self::skip(manual, "the task's agent is working again");
        }
        self.areas().db.tx(|tx| -> R<()> {
            rows::insert_run(tx, &store::run_row(&run))?;
            emit_runs_changed(tx, &task.id);
            Ok(())
        })?;
        if o.chain > 0 {
            self.chains
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(run.id.clone(), o.chain);
        }
        self.notice(
            &task.id,
            NoticeLevel::Info,
            &format!("Running the workflow \"{}\"", w.name),
            None,
        );
        Ok(Some((run, task, w, project, from, waits)))
    }

    /// Runs workflow `workflow_id` on task `task_id`: the run as it is once its first steps started, or None when there
    /// was nothing to do.
    pub fn start<'a>(
        self: &'a Arc<Self>,
        workflow_id: &'a str,
        task_id: &'a str,
        o: StartOptions,
    ) -> BoxFut<'a, R<Option<RunState>>> {
        Box::pin(async move {
            let started = {
                let _held = self
                    .areas()
                    .locks
                    .lock(LockKey::Workflows(task_id.to_owned()))
                    .await;
                self.start_locked(workflow_id, task_id, &o).await?
            };
            let Some((run, task, w, project, from, waits)) = started else {
                return Ok(None);
            };
            if let (true, WorkflowNode::Column(c)) = (waits, &from) {
                let src = self.value_source(
                    (&w.id, &w.name, &w.graph),
                    &task,
                    Some(&project),
                    Some(&run),
                )?;
                let text = column_text(&src, c, "");
                if let Err(e) = self.p.runs.send(&task.id, Outgoing::board(text)).await {
                    let why = FlowError::from(e).text();
                    self.record(
                        &run.id,
                        &c.id,
                        done_failed(format!(
                            "couldn't send the agent the column's prompt: {why}"
                        )),
                    )
                    .await?;
                }
            }
            self.advance(&run.id).await?;
            self.get_run(&run.id)
        })
    }

    /// Runs a workflow on one of its project's tasks now (`workflows.run`, `run_workflow`).
    pub async fn run(self: &Arc<Self>, workflow: &str, task: &str) -> R<WorkflowRun> {
        let o = StartOptions {
            manual: true,
            on: Some(WorkflowRunSource::Status),
            ..Default::default()
        };
        let Some(r) = self.start(workflow, task, o).await? else {
            return Err(FlowError::conflict("the workflow didn't run"));
        };
        Ok(self.named(&r))
    }

    fn named(&self, run: &RunState) -> WorkflowRun {
        run.to_wire(
            self.workflow(&run.workflow_id)
                .ok()
                .flatten()
                .map(|w| w.name),
        )
    }

    fn start_later(self: &Arc<Self>, w: (&str, &str), task: &str, o: StartOptions) {
        let me = self.clone();
        let (id, task_id) = (w.0.to_owned(), task.to_owned());
        self.spawn_counted(
            task.to_owned(),
            format!("Couldn't run the workflow \"{}\"", w.1),
            Box::pin(async move { me.start(&id, &task_id, o).await.map(|_| ()) }),
        );
    }

    /// The project's workflows that are on, with their nodes for column `status` (none unless it uses workflows).
    fn columns_of(
        &self,
        project: &str,
        status: Status,
    ) -> R<Vec<(huntaway_protocol::contracts::Workflow, ColumnNode)>> {
        let Some(p) = self.project(Some(project))? else {
            return Ok(vec![]);
        };
        if !p.use_workflows {
            return Ok(vec![]);
        }
        let list = self.areas().db.read(|c| store::list(c, project))?;
        Ok(list
            .into_iter()
            .filter_map(|w| {
                let n = if w.enabled {
                    column_node(&w.graph, status).cloned()
                } else {
                    None
                };
                n.map(|n| (w, n))
            })
            .collect())
    }

    /// The project's workflow node for column `status` with the task's agent's work there, if any.
    pub fn work_column(
        &self,
        task: &Task,
        status: Status,
    ) -> R<Option<(huntaway_protocol::contracts::Workflow, ColumnNode)>> {
        let Some(project) = task
            .project_id
            .as_deref()
            .filter(|_| task.kind == TaskKind::Task)
        else {
            return Ok(None);
        };
        Ok(self
            .columns_of(project, status)?
            .into_iter()
            .find(|(w, n)| column_works(n, &w.graph)))
    }

    /// The task was merged: the project's workflows with a node for Ready for merge go on from there.
    fn on_merged(self: &Arc<Self>, task: &Task) -> R<()> {
        let Some(project) = task
            .project_id
            .as_deref()
            .filter(|_| task.kind == TaskKind::Task)
        else {
            return Ok(());
        };
        for (w, n) in self.columns_of(project, Status::ReadyForMerge)? {
            self.start_later(
                (&w.id, &w.name),
                &task.id,
                StartOptions {
                    on: Some(WorkflowRunSource::Merged),
                    at: Some(n.id.clone()),
                    ..Default::default()
                },
            );
        }
        Ok(())
    }

    /// Whether a move a run made back into the column it started at, once it ended, would start that column again.
    fn quiet(&self, cause: &Actor, workflow: &str, node: &str) -> R<bool> {
        let Actor::Workflow { run, .. } = cause else {
            return Ok(false);
        };
        let Some(run) = self.get_run(run)? else {
            return Ok(false);
        };
        Ok(run.state != WorkflowRunState::Running
            && run.workflow_id == workflow
            && start_node(&run.nodes, &run.graph).is_some_and(|n| n.id() == node))
    }

    /// The reactor's step for a task's status move: runs waiting at a column it left stop, its new column's start.
    pub async fn on_status(
        self: &Arc<Self>,
        before: Option<&Task>,
        after: Option<&Task>,
        cause: &Actor,
    ) -> R<()> {
        let Some(task) = after else { return Ok(()) };
        if task.kind != TaskKind::Task
            || task.project_id.is_none()
            || matches!(task.task_type, Some(TaskType::Stack | TaskType::Learning))
            || before.map(|b| b.status) == Some(task.status)
        {
            return Ok(());
        }
        let project = task.project_id.clone().unwrap_or_default();
        let chain = match cause {
            Actor::Workflow { chain, .. } => chain + 1,
            _ => 0,
        };
        if task.status != Status::InProgress && task.status != Status::NeedsAttention {
            for r in self.running(Some(&task.id))? {
                if let Some(n) = waiting_column(&r)
                    && n.status != task.status
                {
                    let why = format!("Stopped because the task left {}.", status_label(n.status));
                    self.stop_run(&r.id, &why, true).await?;
                }
            }
        }
        if matches!(task.status, Status::InProgress | Status::ReadyForMerge) {
            return Ok(());
        }
        if huntaway_board::tasks::checks::merged(task) {
            self.on_merged(task)?;
        }
        let mut due = vec![];
        for (w, n) in self.columns_of(&project, task.status)? {
            if !self.quiet(cause, &w.id, &n.id)? {
                due.push((w, n.id));
            }
        }
        if !due.is_empty() && chain >= MAX_CHAIN {
            let names = due
                .iter()
                .map(|(w, _)| format!("\"{}\"", w.name))
                .collect::<Vec<_>>()
                .join(", ");
            self.notice(
                &task.id,
                NoticeLevel::Warning,
                &format!(
                    "Didn't run {} {names}: workflows have moved the task {chain} times in a row",
                    if due.len() == 1 { "the workflow" } else { "the workflows" }
                ),
                Some("Their steps may be moving the task from column to column and back. Moving the task yourself (or running a workflow by hand) starts again."),
            );
            return Ok(());
        }
        for (w, n) in due {
            self.start_later(
                (&w.id, &w.name),
                &task.id,
                StartOptions {
                    on: Some(WorkflowRunSource::Status),
                    at: Some(n),
                    chain,
                    ..Default::default()
                },
            );
        }
        Ok(())
    }

    /// The reactor's `WorkflowWorkDone`: the column that held the task goes on, or its workflow moves the merged task.
    pub async fn work_done(
        self: &Arc<Self>,
        task: &str,
        due: Option<&huntaway_platform::changes::WorkflowDue>,
        merge_finished: bool,
    ) -> R<()> {
        if let Some(due) = due {
            self.on_finished(task, due).await?;
        }
        if merge_finished {
            self.on_merge_finished(task).await?;
        }
        Ok(())
    }

    /// The task's agent's work for `due` is done: its run goes on from there.
    async fn on_finished(
        self: &Arc<Self>,
        task_id: &str,
        due: &huntaway_platform::changes::WorkflowDue,
    ) -> R<()> {
        let Some(run_id) = &due.run_id else {
            let name = self.workflow_name(&due.workflow_id);
            let me = self.clone();
            let (wid, tid, node) = (
                due.workflow_id.clone(),
                task_id.to_owned(),
                due.node.clone(),
            );
            self.spawn_counted(
                task_id.to_owned(),
                "Couldn't move the task on after its workflow".into(),
                Box::pin(async move {
                    let started = me
                        .start(
                            &wid,
                            &tid,
                            StartOptions {
                                on: Some(WorkflowRunSource::Finished),
                                at: Some(node),
                                ..Default::default()
                            },
                        )
                        .await;
                    match started {
                        Ok(Some(_)) => Ok(()),
                        Ok(None) => me.unheld(&tid).await,
                        Err(e) => {
                            let shown = if name.is_empty() { wid.clone() } else { name };
                            me.notice(
                                &tid,
                                NoticeLevel::Warning,
                                &format!("Couldn't run the workflow \"{shown}\""),
                                Some(&e.text()),
                            );
                            me.unheld(&tid).await
                        }
                    }
                }),
            );
            return Ok(());
        };
        let latest = self.latest_task_run(task_id)?;
        let node = due.node.clone();
        let going = self
            .with_run(run_id, |run| {
                if run.state != WorkflowRunState::Running
                    || run_node(&run.nodes, &node).state != WorkflowNodeState::Running
                {
                    return (run.clone(), false);
                }
                let at = now();
                let mut next = RunState {
                    source: WorkflowRunSource::Finished,
                    task_run: latest.clone(),
                    updated_at: at.clone(),
                    ..run.clone()
                };
                with_node(&mut next.nodes, &node, |mut r| {
                    r.state = WorkflowNodeState::Done;
                    r.port = Some("done".into());
                    r.finished_at = Some(at.clone());
                    r
                });
                (next, true)
            })
            .await?;
        if going != Some(true) {
            return self.unheld(task_id).await;
        }
        self.advance_later(task_id, run_id);
        Ok(())
    }

    /// The project's workflow whose Ready for merge node goes on to Done once the merge is done.
    pub fn merges_to_done(
        &self,
        task: &Task,
    ) -> R<Option<(huntaway_protocol::contracts::Workflow, ColumnNode)>> {
        Ok(self
            .work_column(task, Status::ReadyForMerge)?
            .filter(|(w, n)| merge_finish_then(&w.graph, n).is_some()))
    }

    /// The merging agent said the task is merged and its run has ended: the workflow goes on from Ready for merge.
    async fn on_merge_finished(self: &Arc<Self>, task_id: &str) -> R<()> {
        let Some(task) = self.task(task_id)? else {
            return Ok(());
        };
        let Some((w, n)) = self.merges_to_done(&task)? else {
            return self
                .merge_left(
                    task_id,
                    "The agent said the task is merged, but no workflow that's on moves it to Done now",
                )
                .await;
        };
        let me = self.clone();
        let tid = task_id.to_owned();
        self.spawn_counted(
            task_id.to_owned(),
            "Couldn't move the task on after its merge".into(),
            Box::pin(async move {
                let started = me
                    .start(
                        &w.id,
                        &tid,
                        StartOptions {
                            on: Some(WorkflowRunSource::Merged),
                            at: Some(n.id.clone()),
                            ..Default::default()
                        },
                    )
                    .await;
                match started {
                    Ok(Some(_)) => Ok(()),
                    Ok(None) => {
                        me.merge_left(
                            &tid,
                            &format!(
                                "The workflow \"{}\" didn't start after the merge, so it didn't move the task to Done",
                                w.name
                            ),
                        )
                        .await
                    }
                    Err(e) => {
                        me.merge_left(
                            &tid,
                            &format!(
                                "Couldn't run the workflow \"{}\" after the merge: {}",
                                w.name,
                                first_line(&e.text())
                            ),
                        )
                        .await
                    }
                }
            }),
        );
        Ok(())
    }

    /// Recovery: steps that were running on the board itself when the server stopped failed, and the runs go on.
    pub async fn resume(self: &Arc<Self>) -> R<()> {
        let running = self.running(None)?;
        for run in &running {
            let mut failed = vec![];
            for n in &run.graph.nodes {
                if is_data(n) {
                    continue;
                }
                let r = run_node(&run.nodes, n.id());
                if r.state != WorkflowNodeState::Running {
                    continue;
                }
                if let (WorkflowNode::Agent(_), Some(t)) = (n, &r.thread_id)
                    && self.p.runs.is_running(t)
                {
                    continue;
                }
                if matches!(n, WorkflowNode::Column(_)) && r.start == Some(true) {
                    continue;
                }
                failed.push(n.id().to_owned());
            }
            if failed.is_empty() {
                continue;
            }
            self.with_run(&run.id, |current| {
                let at = now();
                let mut next = current.clone();
                for id in &failed {
                    let agent =
                        matches!(graph_node(&current.graph, id), Some(WorkflowNode::Agent(_)));
                    if run_node(&next.nodes, id).state != WorkflowNodeState::Running {
                        continue;
                    }
                    with_node(&mut next.nodes, id, |mut r| {
                        r.state = WorkflowNodeState::Failed;
                        r.port = Some("failed".into());
                        r.text = Some(
                            if agent {
                                "Interrupted: the server stopped before this step's agent started."
                            } else {
                                "Interrupted: the server stopped while this ran."
                            }
                            .into(),
                        );
                        r.finished_at = Some(at.clone());
                        r
                    });
                }
                next.updated_at = at;
                (next, ())
            })
            .await?;
        }
        for run in &running {
            self.advance_later(&run.task_id, &run.id);
        }
        // A merge its agent said was done, whose workflow run to Done the server stopped before starting.
        let projects = self.areas().db.read(tasks::projects)?;
        for p in projects {
            let finished = self
                .areas()
                .db
                .read(|c| crate::merge::merges::finished_last(c, &p.id))?;
            let all = self.areas().db.read(|c| tasks::project_tasks(c, &p.id))?;
            if finished.is_empty() {
                continue;
            }
            for t in &all {
                if is_handoff(t, &finished)
                    && !running
                        .iter()
                        .any(|r| r.task_id == t.id && r.source == WorkflowRunSource::Merged)
                {
                    self.on_merge_finished(&t.id).await?;
                }
            }
        }
        Ok(())
    }

    // ---------- advancing ----------

    /// The run ended: say how on the task, and let a task it held move on (`WorkflowRunSettled`).
    fn ended_run(&self, run: &RunState) {
        let name = self.workflow_name(&run.workflow_id);
        let failed = failed_steps(run);
        if failed.is_empty() {
            self.notice(
                &run.task_id,
                NoticeLevel::Info,
                &format!("The workflow \"{name}\" finished"),
                None,
            );
        } else {
            self.notice(
                &run.task_id,
                NoticeLevel::Warning,
                &format!("The workflow \"{name}\" finished with steps that failed"),
                Some(&failed.join("\n")),
            );
        }
        self.areas().changes.offer(Change::WorkflowRunSettled {
            run: run.id.clone(),
            task: run.task_id.clone(),
            why: None,
        });
    }

    /// Ends the run from a send or an edge into In progress: its other steps stop.
    async fn end_for_work(
        &self,
        run_id: &str,
        done: impl FnOnce(&RunState) -> RunState,
        stopped: &str,
    ) -> R<bool> {
        let threads = self
            .with_run(run_id, |current| {
                if current.state != WorkflowRunState::Running {
                    return (current.clone(), None);
                }
                let at = now();
                let mut next = done(current);
                let threads = end_nodes(&mut next.nodes, &current.graph, stopped, &at);
                next.state = WorkflowRunState::Done;
                next.finished_at = Some(at.clone());
                next.updated_at = at;
                (next, Some(threads))
            })
            .await?
            .flatten();
        let Some(threads) = threads else {
            return Ok(false);
        };
        self.forget_chain(run_id);
        for t in threads {
            let _ = self.p.runs.stop(&t).await;
        }
        Ok(true)
    }

    /// Where the task's work is, and whether its branch has no commits of its own. Fails saying why it can't tell.
    async fn work_of(
        &self,
        task: &Task,
        project: Option<&ProjectRow>,
    ) -> Result<(WorkflowWork, String, String), String> {
        let Some(project) = project else {
            return Err("the task has no project".into());
        };
        let dir = match (task.worktree_state, &task.worktree_path) {
            (WorktreeState::Ready, Some(p)) => Some(p.clone()),
            _ => None,
        };
        let (Some(dir), Some(branch)) = (dir, task.branch.clone()) else {
            return Err("the task has no worktree".into());
        };
        let Some(head) = rev_parse(&self.p.base.git, &dir, "HEAD").await else {
            return Err("couldn't read the worktree's HEAD commit".into());
        };
        let Some(row) = task_row(self.areas(), &task.id).map_err(|e| e.text())? else {
            return Err("the task is gone".into());
        };
        let w = read_work(&self.p.base, &dir, &row, project, &head).await;
        Ok((
            WorkflowWork {
                key: task.key.clone(),
                branch: branch.clone(),
                base: w.base,
                commit: head.chars().take(10).collect(),
                elsewhere: w.elsewhere,
                own_start: w.own_start,
                last_message: None,
            },
            dir,
            branch,
        ))
    }

    /// A check on the task.
    async fn condition(&self, run: &RunState, node: &ConditionNode) -> Result<bool, String> {
        let Some(task) = self.task(&run.task_id).map_err(|e| e.text())? else {
            return Err("the task is gone".into());
        };
        match node.check.as_str() {
            "has_commits" => {
                if task.branch.is_none()
                    || task.worktree_path.is_none()
                    || task.worktree_state != WorktreeState::Ready
                {
                    return Ok(false);
                }
                let project = self
                    .project(task.project_id.as_deref())
                    .map_err(|e| e.text())?;
                Ok(!self.work_of(&task, project.as_ref()).await?.0.elsewhere)
            }
            "changed" => {
                let earlier = self
                    .earlier_runs(&run.workflow_id, &run.task_id, &run.id, true)
                    .map_err(|e| e.text())?;
                Ok(changed_since(run, last_ran(&earlier, &node.id)))
            }
            check => Ok(plain_check(&task, check, node.value.as_deref())),
        }
    }

    /// An A/B test.
    fn split(&self, run: &RunState, node: &SplitNode) -> R<Done> {
        let earlier = self.earlier_runs(&run.workflow_id, &run.task_id, &run.id, false)?;
        let kept = kept_path(&earlier, &node.id);
        let x = (self.random.lock().unwrap_or_else(|e| e.into_inner()))();
        let Some(picked) = pick_path(node, kept.as_deref(), x) else {
            return Ok(done_failed("none of its paths has a weight above 0"));
        };
        if !picked.kept {
            let name = self.workflow_name(&run.workflow_id);
            self.notice(
                &run.task_id,
                NoticeLevel::Info,
                &format!(
                    "The workflow \"{name}\" took path {} of its A/B test {} ({}% likely)",
                    path_name(&picked.port),
                    node.id,
                    picked.share
                ),
                None,
            );
        }
        Ok(done_port(&picked.port, Some(path_name(&picked.port))))
    }

    /// Moves the task to `status` as the run's step; a move to Needs attention says why.
    async fn move_task(&self, run: &RunState, status: Status) -> R<Done> {
        let by = Actor::Workflow {
            run: run.id.clone(),
            chain: self.chain_of(&run.id),
        };
        let patch: TaskPatch = serde_json::from_value(json!({ "status": status }))
            .map_err(|e| FlowError::Board(Fail::Defect(e.to_string())))?;
        if let Err(e) = self.areas().tasks_update(&run.task_id, &patch, &by).await {
            return Ok(done_failed(fail_text(&e)));
        }
        if status == Status::NeedsAttention {
            let current = self.get_run(&run.id)?.unwrap_or_else(|| run.clone());
            let reason = moved_reason(&current, &self.workflow_name(&run.workflow_id));
            self.attention(&run.task_id, &reason).await;
        }
        Ok(done_port("out", None))
    }

    /// Gives a task in Needs attention its reason, unless it has moved on meanwhile.
    async fn attention(&self, task: &str, reason: &str) {
        let reason = reason.to_owned();
        let _ = self
            .areas()
            .tasks_change(
                task,
                |t| {
                    (t.status == Status::NeedsAttention).then(|| TaskColumns {
                        attention_reason: Some(Some(reason)),
                        ..Default::default()
                    })
                },
                &Actor::Board,
            )
            .await;
    }

    /// Leaves the task in Needs attention for `reason`, unless its agent is working or it's done or merging.
    async fn flag(&self, task: &Task, reason: &str) {
        if self.p.runs.is_running(&task.id) || task.status == Status::Done || task.merging {
            return;
        }
        let reason = reason.to_owned();
        let _ = self
            .areas()
            .tasks_change(
                &task.id,
                |t| {
                    if t.running || t.status == Status::Done || t.merging {
                        return None;
                    }
                    Some(TaskColumns {
                        status: Some(Status::NeedsAttention),
                        attention_reason: Some(Some(reason)),
                        ..Default::default()
                    })
                },
                &Actor::Board,
            )
            .await;
    }

    /// What a message the workflow sends the task's agent ends with, when In progress waits for `finish_work`.
    pub fn finish_note(&self, task: &Task) -> String {
        match self.work_column(task, Status::InProgress) {
            Ok(Some((w, n)))
                if n.done_when == Some(huntaway_protocol::contracts::WorkflowDoneWhen::Finish)
                    && takes_start_prompt(task) =>
            {
                done_note(&w.graph, &n)
            }
            _ => String::new(),
        }
    }

    /// `text`, with [`finish_note`](Self::finish_note) after it unless it says so already.
    pub fn with_finish(&self, task: &Task, text: &str) -> String {
        with_note(text, &self.finish_note(task))
    }

    /// A send step. Ends the run once it's sent (None).
    async fn send(&self, run: &RunState, node: &SendNode) -> R<Option<Done>> {
        let Some(task) = self.task(&run.task_id)? else {
            return Ok(Some(done_failed("the task is gone")));
        };
        let workflow = self.workflow_name(&run.workflow_id);
        let issues = run_issues(&run.nodes, &run.graph);
        let project = self.project(task.project_id.as_deref())?;
        let src = self.value_source(
            (&run.workflow_id, &workflow, &run.graph),
            &task,
            project.as_ref(),
            Some(run),
        )?;
        let mut text = js_trim(&input_value(&src, &node.id, "message", &node.message)).to_owned();
        if text.is_empty() {
            if issues.is_empty() {
                return Ok(Some(done_failed(
                    "there are no issues to send (and the step has no message of its own)",
                )));
            }
            text = workflow_fixes(&workflow, &issues);
        }
        text = self.with_finish(&task, &text);
        let used = run.rounds.get(&node.id).copied().unwrap_or(0);
        if used >= node.max_rounds {
            let has_next = run
                .graph
                .edges
                .iter()
                .any(|e| e.from == node.id && e.port == "exhausted");
            let reason = exhausted_reason(&workflow, issues.len(), used);
            let detail = issues.join("\n\n");
            self.notice(
                &task.id,
                NoticeLevel::Warning,
                &reason,
                (!issues.is_empty()).then_some(detail.as_str()),
            );
            if !has_next {
                self.flag(&task, &reason).await;
            }
            return Ok(Some(done_port("exhausted", None)));
        }
        if self.p.runs.is_running(&task.id) || task.status == Status::Done || task.merging {
            self.notice(
                &task.id,
                NoticeLevel::Warning,
                &format!(
                    "The workflow \"{workflow}\" didn't send its message: the task has moved on"
                ),
                Some(&text),
            );
            return Ok(Some(done_failed(
                "the task has moved on (its agent is working, or it's done or merging)",
            )));
        }
        let round = used + 1;
        let at = now();
        let (id, sent_text) = (node.id.clone(), text.clone());
        let ended = self
            .end_for_work(
                &run.id,
                |current| {
                    let mut next = current.clone();
                    next.rounds.insert(id.clone(), round);
                    with_node(&mut next.nodes, &id, |mut r| {
                        r.state = WorkflowNodeState::Done;
                        r.port = Some("sent".into());
                        r.text = Some(sent_text);
                        r.finished_at = Some(at);
                        r
                    });
                    next
                },
                "Stopped because the task's agent was sent a message.",
            )
            .await?;
        if !ended {
            return Ok(None);
        }
        let sent = self
            .p
            .runs
            .send(
                &task.id,
                Outgoing {
                    review_round: Some(round as f64),
                    ..Outgoing::board(text)
                },
            )
            .await;
        if let Err(e) = sent {
            let reason = FlowError::from(e).text();
            self.notice(
                &task.id,
                NoticeLevel::Error,
                &format!("The workflow \"{workflow}\" couldn't send its message to the agent"),
                Some(&reason),
            );
            self.areas().changes.offer(Change::WorkflowRunSettled {
                run: run.id.clone(),
                task: task.id.clone(),
                why: Some(format!(
                    "couldn't send its message to the agent: {}",
                    first_line(&reason)
                )),
            });
        }
        Ok(None)
    }

    /// An edge into In progress with no rounds left: the task goes to Needs attention with the issues found.
    async fn out_of_rounds(&self, run: &RunState, task: &Task, used: i64) -> Done {
        let issues = run_issues(&run.nodes, &run.graph);
        let reason =
            out_of_rounds_reason(&self.workflow_name(&run.workflow_id), issues.len(), used);
        let detail = issues.join("\n\n");
        self.notice(
            &task.id,
            NoticeLevel::Warning,
            &reason,
            (!issues.is_empty()).then_some(detail.as_str()),
        );
        self.flag(task, &reason).await;
        done_failed(
            "out of rounds: the agent was given its work as many times in a row as the column allows",
        )
    }

    /// An edge into a column node: moves the task there; in In progress the agent is given its work.
    async fn enter_column(&self, run: &RunState, node: &ColumnNode) -> R<Option<Done>> {
        let Some(first) = self.task(&run.task_id)? else {
            return Ok(Some(done_failed("the task is gone")));
        };
        let used = if node.status == Status::InProgress {
            run.rounds.get(&node.id).copied().unwrap_or(0)
        } else {
            0
        };
        if node.status == Status::InProgress && used >= node.max_rounds.unwrap_or(COLUMN_ROUNDS) {
            return Ok(Some(self.out_of_rounds(run, &first, used).await));
        }
        if node.status == Status::Done
            && first.status != Status::Done
            && !(run.source == WorkflowRunSource::Merged
                && first.status == Status::ReadyForMerge
                && !first.merging)
        {
            return Ok(Some(done_failed(
                "only the run after a merge can move the task to Done",
            )));
        }
        let mut task = first;
        if task.status != node.status {
            let moved = self.move_task(run, node.status).await?;
            if moved.state == WorkflowNodeState::Failed {
                return Ok(Some(moved));
            }
            let Some(now_) = self.task(&run.task_id)? else {
                return Ok(Some(done_failed("the task is gone")));
            };
            task = now_;
        }
        if node.status != Status::InProgress
            || task.status != Status::InProgress
            || task.waiting
            || task.merging
            || self.p.runs.is_running(&task.id)
        {
            return Ok(Some(done_none()));
        }
        let w = self.workflow(&run.workflow_id)?;
        let issues = run_issues(&run.nodes, &run.graph);
        let wired = wire(&run.graph, &node.id, "prompt").is_some();
        let project = self.project(task.project_id.as_deref())?;
        let text = if task.session_id.is_none() {
            Some(String::new())
        } else {
            match &w {
                None => None,
                Some(w) if !issues.is_empty() && !wired => {
                    Some(self.with_finish(&task, &workflow_fixes(&w.name, &issues)))
                }
                Some(w) => {
                    let src = self.value_source(
                        (&w.id, &w.name, &w.graph),
                        &task,
                        project.as_ref(),
                        Some(run),
                    )?;
                    let fallback = project_start(
                        project
                            .as_ref()
                            .filter(|_| takes_start_prompt(&task))
                            .and_then(|p| p.start_prompt.as_deref()),
                    );
                    Some(column_text(&src, node, &fallback))
                }
            }
        };
        let Some(text) = text else {
            return Ok(Some(done_none()));
        };
        let at = now();
        let id = node.id.clone();
        let ended = self
            .end_for_work(
                &run.id,
                |current| {
                    let mut next = current.clone();
                    next.rounds.insert(id.clone(), used + 1);
                    with_node(&mut next.nodes, &id, |mut r| {
                        r.port = None;
                        r.state = WorkflowNodeState::Done;
                        r.finished_at = Some(at);
                        r
                    });
                    next
                },
                "Stopped because the task's agent was given its work.",
            )
            .await?;
        if !ended {
            return Ok(None);
        }
        if let Err(e) = self.p.runs.send(&task.id, Outgoing::board(text)).await {
            self.notice(
                &task.id,
                NoticeLevel::Error,
                &format!(
                    "The workflow \"{}\" couldn't give the agent its work",
                    w.map(|w| w.name).unwrap_or_default()
                ),
                Some(&FlowError::from(e).text()),
            );
        }
        Ok(None)
    }

    /// An open-a-pull-request step: pushes the task's branch and opens its pull request with the gh tools.
    async fn open_pr(&self, run: &RunState, node: &OpenPrNode) -> Result<Done, String> {
        let Some(task) = self.task(&run.task_id).map_err(|e| e.text())? else {
            return Err("the task is gone".into());
        };
        let has = task
            .pr_url
            .as_deref()
            .filter(|u| !js_trim(u).is_empty())
            .map(|u| done_port("exists", Some(u.to_owned())));
        if let Some(h) = &has
            && (task.branch.is_none()
                || task.worktree_path.is_none()
                || task.worktree_state != WorktreeState::Ready)
        {
            return Ok(h.clone());
        }
        let project = self
            .project(task.project_id.as_deref())
            .map_err(|e| e.text())?;
        let Some(project) = project else {
            return Err("the task has no project".into());
        };
        let (work, dir, branch) = self.work_of(&task, Some(&project)).await?;
        if work.elsewhere {
            return match has {
                Some(h) => Ok(h),
                None => Err(
                    "the task's branch has no commits of its own to open a pull request for".into(),
                ),
            };
        }
        let Some(row) = task_row(self.areas(), &task.id).map_err(|e| e.text())? else {
            return Err("the task is gone".into());
        };
        let base = self.p.base.remote_base(&row, &project).await;
        let fixed = self
            .open_pr_target
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let target = match fixed {
            Some(t) => Some(t),
            None => self
                .p
                .base
                .github(&project.repo_path, base.as_deref())
                .await
                .map(|g| (g.remote, g.repo)),
        };
        let Some((remote, repo)) = target else {
            return Err(
                "the task's repository isn't on GitHub (no remote to push to there)".into(),
            );
        };
        let account_name = self.p.base.account(&row);
        let account = match &account_name {
            None => None,
            Some(n) => match account_of(n) {
                Ok(a) => Some(a),
                Err(_) => return Err(format!("the GitHub account {n} isn't one gh can use")),
            },
        };
        let Some(gh) = &self.p.gh else {
            return Err("the gh tools aren't available on this host".into());
        };
        let r = GhRun {
            cwd: Some(dir.clone()),
            account,
            merge_gate: Arc::new(|| Box::pin(async { None })),
        };
        let call = |tool: &'static str, args: Map<String, Value>| {
            let (gh, r) = (gh.clone(), r.clone());
            async move {
                match gh.run(tool, &args, &r).await {
                    Ok(o) => (o.text, o.failed),
                    Err(e) => (e.to_string(), true),
                }
            }
        };
        let workflow = self.workflow_name(&run.workflow_id);
        let mut push = Map::new();
        push.insert("remote".into(), json!(remote));
        push.insert("branch".into(), json!(branch));
        let (text, failed) = call("git_push", push).await;
        if failed {
            return Err(format!("couldn't push {branch} to {remote}: {text}"));
        }
        if let Some(h) = has {
            return Ok(h);
        }
        let src = self
            .value_source(
                (&run.workflow_id, &workflow, &run.graph),
                &task,
                Some(&project),
                Some(run),
            )
            .map_err(|e| e.text())?;
        let title = match js_trim(&input_value(&src, &node.id, "title", &node.title)) {
            "" => format!("{}: {}", task.key, task.title),
            t => t.to_owned(),
        };
        let body_given = js_trim(&input_value(&src, &node.id, "body", &node.body)).to_owned();
        let body = if !body_given.is_empty() {
            body_given
        } else {
            let last = self
                .p
                .readers
                .last_assistant_text(&task.id)
                .ok()
                .flatten()
                .map(|t| js_trim(&t).to_owned())
                .unwrap_or_default();
            if last.is_empty() {
                js_trim(&task.description).to_owned()
            } else {
                last
            }
        };
        let mut args = Map::new();
        args.insert("repo".into(), json!(repo));
        args.insert("head".into(), json!(branch));
        args.insert("title".into(), json!(title));
        args.insert(
            "body".into(),
            json!(if body.is_empty() { title.clone() } else { body }),
        );
        if let Some(b) = &base {
            args.insert("base".into(), json!(b));
        }
        if node.draft == Some(true) {
            args.insert("draft".into(), json!(true));
        }
        let (out, failed) = call("pr_create", args).await;
        let link = Regex::new(r"https://\S+/pull/\d+").expect("a valid pattern");
        let url = link.find(&out).map(|m| m.as_str().to_owned());
        let exists = failed && out.to_lowercase().contains("already exists");
        let Some(url) = url.filter(|_| !failed || exists) else {
            return Err(format!("couldn't open the pull request: {out}"));
        };
        let u = url.clone();
        let _ = self
            .areas()
            .tasks_change(
                &task.id,
                |t| {
                    t.pr_url
                        .as_deref()
                        .is_none_or(str::is_empty)
                        .then(|| TaskColumns {
                            pr_url: Some(Some(u)),
                            ..Default::default()
                        })
                },
                &Actor::Board,
            )
            .await;
        self.notice(
            &task.id,
            NoticeLevel::Info,
            &if exists {
                format!("The workflow \"{workflow}\" found the task's pull request")
            } else {
                format!("The workflow \"{workflow}\" opened a pull request")
            },
            Some(&url),
        );
        Ok(done_port(
            if exists { "exists" } else { "opened" },
            Some(url),
        ))
    }

    /// What node `node` does: what it did, or None when it goes on by itself (an agent step) or ended the run.
    async fn execute(&self, run: &RunState, node: &WorkflowNode) -> R<Option<Done>> {
        Ok(match node {
            WorkflowNode::Trigger(_) => Some(done_port("out", None)),
            WorkflowNode::Condition(c) => Some(match self.condition(run, c).await {
                Ok(yes) => done_port(if yes { "yes" } else { "no" }, None),
                Err(why) => Done {
                    state: WorkflowNodeState::Failed,
                    port: None,
                    text: Some(why),
                },
            }),
            WorkflowNode::Agent(a) => match self.start_agent(run, a).await {
                Ok(_) => None,
                Err(why) => Some(done_failed(why)),
            },
            WorkflowNode::SendToTask(s) => self.send(run, s).await?,
            WorkflowNode::Column(c) => self.enter_column(run, c).await?,
            WorkflowNode::Split(s) => Some(self.split(run, s)?),
            WorkflowNode::OpenPr(p) => Some(match self.open_pr(run, p).await {
                Ok(d) => d,
                Err(why) => done_failed(why),
            }),
            _ => None,
        })
    }

    /// Runs what's ready to run, until the run waits only on its agents or has ended.
    pub fn advance<'a>(self: &'a Arc<Self>, run_id: &'a str) -> BoxFut<'a, R<()>> {
        Box::pin(async move {
            loop {
                enum Pass {
                    Gone,
                    Ended(Box<RunState>),
                    Ready(Vec<String>),
                }
                let step = self
                    .with_run(run_id, |run| {
                        if run.state != WorkflowRunState::Running {
                            return (run.clone(), Pass::Gone);
                        }
                        let at = now();
                        let mut planned = run.clone();
                        let ready = plan(&mut planned.nodes, &run.graph, &at);
                        match settle(&planned, &at) {
                            Some(ended) => (ended.clone(), Pass::Ended(Box::new(ended))),
                            None => (planned, Pass::Ready(ready)),
                        }
                    })
                    .await?;
                let ready = match step {
                    None | Some(Pass::Gone) => {
                        self.forget_chain(run_id);
                        return Ok(());
                    }
                    Some(Pass::Ended(ended)) => {
                        self.forget_chain(run_id);
                        self.ended_run(&ended);
                        return Ok(());
                    }
                    Some(Pass::Ready(r)) => r,
                };
                if ready.is_empty() {
                    return Ok(());
                }
                let Some(run) = self.get_run(run_id)? else {
                    return Ok(());
                };
                for id in &ready {
                    let Some(node) = graph_node(&run.graph, id).cloned() else {
                        continue;
                    };
                    let current = self.get_run(run_id)?.unwrap_or_else(|| run.clone());
                    if run_node(&current.nodes, id).state != WorkflowNodeState::Running {
                        continue;
                    }
                    if let Some(done) = self.execute(&current, &node).await? {
                        self.record(run_id, id, done).await?;
                    }
                }
            }
        })
    }

    // ---------- agent steps ----------

    /// Whether `thread` is a workflow's agent thread.
    pub fn is_workflow_thread(thread: &Task) -> bool {
        thread.kind == TaskKind::Review && thread.task_type == Some(TaskType::Workflow)
    }

    /// The thread an agent step works in: the one it had in an earlier run on the task, while its agent is the same.
    fn thread_for(
        &self,
        run: &RunState,
        node: &str,
        config: Option<&str>,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> R<Option<Task>> {
        for r in self.earlier_runs(&run.workflow_id, &run.task_id, &run.id, false)? {
            let Some(id) = r.nodes.get(node).and_then(|n| n.thread_id.clone()) else {
                continue;
            };
            let t = self.task(&id)?;
            let same = t.as_ref().is_some_and(|t| {
                t.claude_config_id.as_deref() == config
                    && t.model.as_deref() == model
                    && t.effort.map(|e| e.as_str()) == effort
            });
            return Ok(t.filter(|t| {
                Self::is_workflow_thread(t)
                    && t.parent_id.as_deref() == Some(run.task_id.as_str())
                    && same
            }));
        }
        Ok(None)
    }

    /// Starts an agent step's thread on its prompt; it ends in `step_ended`. Fails saying why it couldn't start.
    async fn start_agent(&self, run: &RunState, node: &AgentNode) -> Result<bool, String> {
        let t = |e: FlowError| e.text();
        if self.areas().no_agents {
            return Err("this host can't run agents".into());
        }
        let Some(task) = self.task(&run.task_id).map_err(t)? else {
            return Err("the task is gone".into());
        };
        let Some(project) = self.project(task.project_id.as_deref()).map_err(t)? else {
            return Err("the task has no project".into());
        };
        let workflow = self.workflow_name(&run.workflow_id);
        let (mut work, _, _) = self.work_of(&task, Some(&project)).await?;
        if work.elsewhere {
            work.last_message = self.p.readers.last_assistant_text(&task.id).ok().flatten();
        }
        let task_config = self.p.facts.config(&task);
        let own = match &node.claude_config_id {
            Some(c) => self
                .areas()
                .db
                .read(|conn| huntaway_store::rows::agent_config::get(conn, c))
                .map_err(|e| FlowError::from(e).text())?,
            None => None,
        };
        let config = own.or(task_config);
        let config_id = config.as_ref().map(|c| c.id.clone());
        let model = node.model.clone();
        let effort = node.effort.clone();
        let lbl = label(
            config.as_ref().map(|c| c.name.as_str()),
            model.as_deref(),
            effort.as_deref(),
        );
        let verdict = node.output == WorkflowOutput::Verdict;
        let mut earlier = vec![];
        for n in upstream(&run.graph, &node.id) {
            if let Some(r) = run.nodes.get(&n.id)
                && r.state == WorkflowNodeState::Done
                && let Some(text) = &r.text
            {
                earlier.push((n.name.clone(), text.clone()));
            }
        }
        let existing = self
            .thread_for(
                run,
                &node.id,
                config_id.as_deref(),
                model.as_deref(),
                effort.as_deref(),
            )
            .map_err(t)?;
        let keep = node.keep_conversation == Some(true)
            && existing.as_ref().is_some_and(|e| e.session_id.is_some());
        let mut recheck = vec![];
        if verdict && !run.rounds.is_empty() {
            let finished = self
                .earlier_runs(&run.workflow_id, &run.task_id, &run.id, true)
                .map_err(t)?;
            if let Some(n) = last_ran(&finished, &node.id).and_then(|l| l.nodes.get(&node.id))
                && n.port.as_deref() == Some("issues")
            {
                recheck = n.issues.clone().unwrap_or_default();
            }
        }
        let src = self
            .value_source(
                (&run.workflow_id, &workflow, &run.graph),
                &task,
                Some(&project),
                Some(run),
            )
            .map_err(t)?;
        let rendered = input_value(&src, &node.id, "prompt", &node.prompt);
        let asked = if !js_trim(&rendered).is_empty() {
            rendered
        } else if verdict {
            project_review(project.review_prompt.as_deref())
        } else {
            format!("Read the work, and report on it as \"{}\".", node.name)
        };
        let replies = if verdict {
            self.p
                .readers
                .user_replies(&task.id, Some(REPLIES))
                .ok()
                .map(|r| UserReplies {
                    replies: r.replies,
                    earlier: r.earlier as i64,
                })
        } else {
            None
        };
        let text = workflow_step(&WorkflowStepFacts {
            title: task.title.clone(),
            description: task.description.clone(),
            pr_url: task.pr_url.clone(),
            work: work.clone(),
            workflow: workflow.clone(),
            step: node.name.clone(),
            instructions: asked,
            output: if verdict {
                StepOutput::Verdict
            } else {
                StepOutput::Text
            },
            skills: node.skills.clone().unwrap_or_default(),
            codex: config.as_ref().is_some_and(|c| c.agent != Agent::Claude),
            earlier,
            replies,
            recheck,
            input_only: node.input_only == Some(true),
            continued: keep,
        });
        let title = format!("{} ({workflow}) of {}", node.name, task.key);
        let thread = match existing {
            Some(e) => {
                if e.title != title {
                    let title = title.clone();
                    let _ = self
                        .areas()
                        .tasks_change(
                            &e.id,
                            |_| {
                                Some(TaskColumns {
                                    title: Some(title),
                                    ..Default::default()
                                })
                            },
                            &Actor::Board,
                        )
                        .await;
                }
                e
            }
            None => {
                let id = new_id();
                let row = NewThread {
                    profile_id: task.profile_id.clone(),
                    project_id: project.id.clone(),
                    parent_id: task.id.clone(),
                    task_type: Some("workflow".into()),
                    title: title.clone(),
                    description: String::new(),
                    model: model.clone(),
                    effort: effort.clone(),
                    claude_config_id: config_id.clone(),
                };
                self.areas()
                    .db
                    .tx(|tx| -> R<Task> {
                        review_rows::insert_thread(tx, &id, &row, &now())?;
                        let made = tasks::load(tx, &id)?;
                        if let Ok(v) = serde_json::to_value(&made) {
                            tx.emit("task", [("task".to_owned(), v)]);
                        }
                        Ok(made)
                    })
                    .map_err(t)?
            }
        };
        if self.p.runs.is_running(&thread.id) {
            return Err(format!("its thread's agent ({lbl}) is busy"));
        }
        let after_run = self
            .latest_task_run(&thread.id)
            .map_err(t)?
            .unwrap_or_default();
        let skills = node.skills.clone().unwrap_or_default();
        let off = store::json_text(&node.disabled_mcp_servers.clone().unwrap_or_default());
        self.areas()
            .db
            .tx(|tx| -> R<()> {
                review_rows::set_skills(tx, &thread.id, &skills)?;
                rows::set_disabled_mcp_servers(tx, &thread.id, &off)?;
                Ok(())
            })
            .map_err(t)?;
        if !keep {
            let _ = self
                .areas()
                .tasks_change(
                    &thread.id,
                    |th| {
                        th.session_id.as_ref().map(|_| TaskColumns {
                            session_id: Some(None),
                            ..Default::default()
                        })
                    },
                    &Actor::Board,
                )
                .await;
            if let Some(m) = &self.p.meter {
                let _ = m.clear(&thread.id);
            }
        }
        let (thread_id, node_id) = (thread.id.clone(), node.id.clone());
        let recorded = self
            .with_run(&run.id, |current| {
                if current.state != WorkflowRunState::Running
                    || run_node(&current.nodes, &node_id).state != WorkflowNodeState::Running
                {
                    return (current.clone(), false);
                }
                let mut next = RunState {
                    updated_at: now(),
                    ..current.clone()
                };
                with_node(&mut next.nodes, &node_id, |mut r| {
                    r.thread_id = Some(thread_id.clone());
                    r.label = Some(lbl.clone());
                    r.after_run = Some(after_run.clone());
                    r
                });
                (next, true)
            })
            .await
            .map_err(t)?;
        if recorded != Some(true) {
            return Ok(false);
        }
        self.notice(
            &thread.id,
            NoticeLevel::Info,
            &format!("Running \"{}\" on commit {}", node.name, work.commit),
            None,
        );
        if let Err(e) = self
            .p
            .runs
            .send(
                &thread.id,
                Outgoing {
                    review: true,
                    ..Outgoing::board(text)
                },
            )
            .await
        {
            return Err(FlowError::from(e).text());
        }
        let after = self.get_run(&run.id).map_err(t)?;
        let still = after.is_some_and(|a| {
            let n = run_node(&a.nodes, &node.id);
            a.state == WorkflowRunState::Running
                && n.thread_id.as_deref() == Some(thread.id.as_str())
                && n.state == WorkflowNodeState::Running
        });
        if !still {
            let _ = self.p.runs.stop(&thread.id).await;
        }
        Ok(true)
    }

    /// The running run and node agent thread `thread` works for, if any.
    fn step_of(&self, thread: &Task) -> R<Option<(RunState, String)>> {
        let Some(parent) = &thread.parent_id else {
            return Ok(None);
        };
        for r in self.running(Some(parent))? {
            let mut ids: Vec<&String> = r.nodes.keys().collect();
            ids.sort();
            let id = ids.into_iter().find(|k| {
                r.nodes.get(*k).is_some_and(|n| {
                    n.state == WorkflowNodeState::Running
                        && n.thread_id.as_deref() == Some(thread.id.as_str())
                })
            });
            if let Some(id) = id {
                let id = id.clone();
                return Ok(Some((r, id)));
            }
        }
        Ok(None)
    }

    /// Whether run `run_id` of the thread is the one its step asked for.
    fn asked_for(&self, thread: &str, after: Option<&str>, run_id: &str) -> R<bool> {
        let Some(after) = after else { return Ok(false) };
        Ok(self
            .areas()
            .db
            .read(|c| review_rows::run_after(c, thread, run_id, Some(after)))?)
    }

    /// `submit_review` from a workflow's verdict step: its verdict, acted on when its run ends.
    pub async fn submit(
        &self,
        thread: &Task,
        run_id: &str,
        verdict: &str,
        summary: Option<&str>,
        serious: &[String],
    ) -> R<(bool, String)> {
        let Some((step, id)) = self.step_of(thread)? else {
            return Err(FlowError::conflict(
                "no workflow step is running in this thread, so there's nothing to submit",
            ));
        };
        let is_verdict = matches!(
            graph_node(&step.graph, &id),
            Some(WorkflowNode::Agent(a)) if a.output == WorkflowOutput::Verdict
        );
        if !is_verdict {
            return Err(FlowError::conflict(
                "this step reports with its last message, not submit_review: end your turn with its output",
            ));
        }
        if !self.asked_for(
            &thread.id,
            run_node(&step.nodes, &id).after_run.as_deref(),
            run_id,
        )? {
            return Err(FlowError::conflict(
                "the step this run was asked for has ended, so there's nothing to submit",
            ));
        }
        let mut issues: Vec<String> = serious
            .iter()
            .map(|i| js_trim(i).to_owned())
            .filter(|i| !i.is_empty())
            .collect();
        let summary = summary
            .map(js_trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if verdict == "needs_fixes" && issues.is_empty() {
            issues.push(summary.clone().unwrap_or_else(|| {
                "The step asked for fixes without saying what they are; see its thread.".into()
            }));
        }
        self.with_run(&step.id, |run| {
            if run.state != WorkflowRunState::Running
                || run_node(&run.nodes, &id).state != WorkflowNodeState::Running
            {
                return (run.clone(), ());
            }
            let mut next = RunState {
                updated_at: now(),
                ..run.clone()
            };
            with_node(&mut next.nodes, &id, |mut r| {
                r.issues = None;
                r.text = None;
                r.verdict = Some(if issues.is_empty() {
                    WorkflowNodeRunVerdict::Pass
                } else {
                    WorkflowNodeRunVerdict::Issues
                });
                if !issues.is_empty() {
                    r.issues = Some(issues.clone());
                }
                if let Some(s) = &summary {
                    r.text = Some(s.clone());
                }
                r
            });
            (next, ())
        })
        .await?;
        Ok((
            true,
            "Recorded. End your turn now with a short summary.".into(),
        ))
    }

    /// An agent step's thread's run ended (the reactor's `ReviewFinished` for a workflow thread): its step's output, and
    /// on.
    pub async fn step_ended(
        self: &Arc<Self>,
        thread_id: &str,
        run_id: &str,
        outcome: &ReviewOutcome,
        attention: Option<&str>,
    ) -> R<()> {
        let Some(thread) = self.task(thread_id)? else {
            return Ok(());
        };
        if !Self::is_workflow_thread(&thread) {
            return Ok(());
        }
        let Some((step, id)) = self.step_of(&thread)? else {
            return Ok(());
        };
        let r = run_node(&step.nodes, &id);
        if !self.asked_for(&thread.id, r.after_run.as_deref(), run_id)? {
            return Ok(());
        }
        let verdict = matches!(
            graph_node(&step.graph, &id),
            Some(WorkflowNode::Agent(a)) if a.output == WorkflowOutput::Verdict
        );
        let written = || -> Option<String> {
            let s = self.p.readers.said_since_asked(&thread.id).ok().flatten()?;
            let s = js_trim(&s).to_owned();
            (!s.is_empty()).then_some(s)
        };
        let outcome = crate::review::reviews::outcome_of(outcome);
        let done = match (&outcome, attention) {
            (Outcome::Cancelled, _) => Done {
                state: WorkflowNodeState::Stopped,
                port: None,
                text: Some("The step was stopped.".into()),
            },
            (Outcome::Failed { reason }, _) => {
                done_failed(format!("The step failed: {}", first_line(reason)))
            }
            (_, Some(a)) => done_failed(format!("The step's agent asked: {a}")),
            _ if verdict && r.verdict.is_none() => {
                done_failed("The step finished without submitting a verdict.")
            }
            _ if verdict => Done {
                state: WorkflowNodeState::Done,
                port: Some(
                    if r.verdict == Some(WorkflowNodeRunVerdict::Pass) {
                        "pass"
                    } else {
                        "issues"
                    }
                    .into(),
                ),
                text: r.text.clone().or_else(written),
            },
            _ => match written() {
                Some(t) => done_port("done", Some(t)),
                None => done_failed("The step finished without writing its output."),
            },
        };
        let Some(saved) = self.record(&step.id, &id, done).await? else {
            return Ok(());
        };
        let parent = thread
            .parent_id
            .clone()
            .unwrap_or_else(|| thread.id.clone());
        self.advance_later(&parent, &saved.id);
        Ok(())
    }

    // ---------- stopping ----------

    /// Stops a run in progress, saying `why`; its agent steps' threads stop. With `move_on`, a task it held moves on.
    pub async fn stop_run(&self, run_id: &str, why: &str, move_on: bool) -> R<bool> {
        let stopped = self
            .with_run(run_id, |run| {
                if run.state != WorkflowRunState::Running {
                    return (run.clone(), None);
                }
                let at = now();
                let mut next = run.clone();
                let threads = end_nodes(&mut next.nodes, &run.graph, why, &at);
                next.state = WorkflowRunState::Stopped;
                next.detail = Some(why.to_owned());
                next.finished_at = Some(at.clone());
                next.updated_at = at;
                let task = next.task_id.clone();
                (next, Some((task, threads)))
            })
            .await?
            .flatten();
        let Some((task, threads)) = stopped else {
            return Ok(false);
        };
        self.forget_chain(run_id);
        for t in threads {
            let _ = self.p.runs.stop(&t).await;
        }
        if move_on {
            self.areas().changes.offer(Change::WorkflowRunSettled {
                run: run_id.to_owned(),
                task,
                why: None,
            });
        }
        Ok(true)
    }

    /// Stops the task's runs in progress (but those waiting at a column, with `keep_waiting`). Whether any was.
    async fn stop_all(&self, task: &str, why: &str, move_on: bool, keep_waiting: bool) -> R<bool> {
        let mut any = false;
        for r in self.running(Some(task))? {
            if keep_waiting && waiting_column(&r).is_some() {
                continue;
            }
            any = self.stop_run(&r.id, why, move_on).await? || any;
        }
        Ok(any)
    }

    /// The task's agent started working again: its runs in progress are out of date, but those waiting at a column.
    pub async fn supersede(&self, task: &str) -> R<()> {
        self.stop_all(
            task,
            "Stopped because the agent started working on the task again.",
            false,
            true,
        )
        .await?;
        Ok(())
    }

    /// The user's Stop: the task's agent's review and summaries (`Reviews.stopTask`), and its workflow runs.
    pub async fn stop_task(&self, task: &str) -> R<bool> {
        let stopped = self.p.reviews.stop_task(task).await?;
        let workflows = self
            .stop_all(task, "Stopped by the user.", true, false)
            .await?;
        if workflows {
            self.notice(task, NoticeLevel::Warning, "Workflow stopped", None);
        }
        Ok(stopped || workflows)
    }

    /// `workflows.stopRun`: whether it was going.
    pub async fn stop_run_by_user(&self, run: &str) -> R<bool> {
        if self.get_run(run)?.is_none() {
            return Err(not_found("workflow run", run));
        }
        self.stop_run(run, "Stopped by the user.", true).await
    }

    /// A workflow turned off: its runs waiting for a column's work stop.
    pub async fn stop_waiting(&self, workflow: &str, why: &str) -> R<()> {
        for r in self.running(None)? {
            if r.workflow_id == workflow && waiting_column(&r).is_some() {
                self.stop_run(&r.id, why, true).await?;
            }
        }
        Ok(())
    }

    /// A workflow deleted: its runs in progress stop. The tasks it had runs on.
    pub async fn stop_workflow(&self, workflow: &str, why: &str) -> R<Vec<String>> {
        for r in self.running(None)? {
            if r.workflow_id == workflow {
                self.stop_run(&r.id, why, true).await?;
            }
        }
        Ok(self.areas().db.read(|c| rows::tasks_of(c, workflow))?)
    }

    /// Moves the task as the board, for a run; a refusal is said in its thread.
    async fn move_for(&self, task: &str, status: Status, by: &Actor, what: &str) -> bool {
        let Ok(patch) = serde_json::from_value::<TaskPatch>(json!({ "status": status })) else {
            return false;
        };
        match self.areas().tasks_update(task, &patch, by).await {
            Ok(_) => true,
            Err(e) => {
                self.notice(task, NoticeLevel::Warning, what, Some(&fail_text(&e)));
                false
            }
        }
    }

    /// The task, if it's idle in `status`: not running, waiting or merging, and its agent not working.
    fn idle_in(&self, task: &str, status: Status) -> R<Option<Task>> {
        let Some(t) = self.task(task)? else {
            return Ok(None);
        };
        if t.status != status || t.running || t.waiting || t.merging || self.p.runs.is_running(task)
        {
            return Ok(None);
        }
        Ok(Some(t))
    }

    /// The task was held in its column for a run that didn't start (or had ended): to In review, unless something else
    /// has it.
    async fn unheld(&self, task: &str) -> R<()> {
        if self.idle_in(task, Status::InProgress)?.is_none() {
            return Ok(());
        }
        if self
            .running(Some(task))?
            .iter()
            .any(|r| r.source == WorkflowRunSource::Finished)
        {
            return Ok(());
        }
        self.move_for(
            task,
            Status::InReview,
            &Actor::Board,
            "Couldn't move the task on after its workflow",
        )
        .await;
        Ok(())
    }

    /// A task its agent said is merged was left in Ready for merge by the workflow that was to move it to Done.
    async fn merge_left(&self, task: &str, reason: &str) -> R<()> {
        let Some(t) = self.task(task)? else {
            return Ok(());
        };
        if t.status != Status::ReadyForMerge
            || t.merging
            || t.running
            || self.p.runs.is_running(task)
        {
            return Ok(());
        }
        if self
            .move_for(
                task,
                Status::NeedsAttention,
                &Actor::Board,
                "Couldn't move the task on after its merge",
            )
            .await
        {
            self.attention(task, reason).await;
        }
        Ok(())
    }

    /// The reactor's `WorkflowRunSettled`: a task a run held in its column moves on.
    pub async fn release(&self, run_id: &str, why: Option<&str>) -> R<()> {
        let Some(run) = self.get_run(run_id)? else {
            return Ok(());
        };
        let name = self.workflow_name(&run.workflow_id);
        if run.source == WorkflowRunSource::Merged {
            return self
                .merge_left(&run.task_id, &merge_left_reason(&run, &name, why))
                .await;
        }
        if run.source != WorkflowRunSource::Finished {
            return Ok(());
        }
        if self.idle_in(&run.task_id, Status::InProgress)?.is_none() {
            return Ok(());
        }
        if self.later_run(&run.task_id, run.task_run.as_deref())? {
            return Ok(());
        }
        if self
            .running(Some(&run.task_id))?
            .iter()
            .any(|r| r.source == WorkflowRunSource::Finished && r.id != run.id)
        {
            return Ok(());
        }
        let reason = release_reason(&run, &name, why);
        let by = Actor::Workflow {
            run: run.id.clone(),
            chain: 0,
        };
        match reason {
            None => {
                self.notice(
                    &run.task_id,
                    NoticeLevel::Info,
                    &format!("The workflow \"{name}\" ended without moving the task, so it goes to In review"),
                    None,
                );
                self.move_for(
                    &run.task_id,
                    Status::InReview,
                    &by,
                    "Couldn't move the task on after its workflow",
                )
                .await;
            }
            Some(reason) => {
                if self
                    .move_for(
                        &run.task_id,
                        Status::NeedsAttention,
                        &by,
                        "Couldn't move the task on after its workflow",
                    )
                    .await
                {
                    self.attention(&run.task_id, &reason).await;
                }
            }
        }
        Ok(())
    }

    // ---------- reads ----------

    /// The latest run of each workflow on the task (and the earlier ones its tabs show), and its project's workflows.
    pub fn runs_of_task(&self, task: &str) -> R<TaskWorkflowRuns> {
        let Some(t) = self.task(task)? else {
            return Err(not_found("task", task));
        };
        let all = self.areas().db.read(|c| store::runs_of_task(c, task))?;
        let runs = latest_runs(&all, true)
            .iter()
            .map(|r| self.named(r))
            .collect();
        let workflows = match (&t.project_id, t.kind) {
            (Some(p), TaskKind::Task) => self
                .areas()
                .db
                .read(|c| store::list(c, p))?
                .into_iter()
                .map(|w| TaskWorkflowRunsWorkflowsItem {
                    id: w.id,
                    name: w.name,
                    enabled: w.enabled,
                })
                .collect(),
            _ => vec![],
        };
        Ok(TaskWorkflowRuns { runs, workflows })
    }

    /// The task's latest runs, for `get_task`.
    pub fn latest_runs(&self, task: &str) -> R<Vec<WorkflowRun>> {
        let all = self.areas().db.read(|c| store::runs_of_task(c, task))?;
        Ok(latest_runs(&all, false)
            .iter()
            .map(|r| self.named(r))
            .collect())
    }

    // ---------- facts (`WorkflowFacts`) ----------

    /// What a task's agent is told to do when it starts, if its project's workflow has an In progress node.
    pub fn start_instructions(&self, task: &Task) -> R<Option<String>> {
        let project = self.project(task.project_id.as_deref())?;
        if project.is_none() || !takes_start_prompt(task) {
            return Ok(None);
        }
        let Some((w, n)) = self.work_column(task, Status::InProgress)? else {
            return Ok(None);
        };
        let src = self.value_source((&w.id, &w.name, &w.graph), task, project.as_ref(), None)?;
        let fallback = project_start(project.as_ref().and_then(|p| p.start_prompt.as_deref()));
        Ok(Some(column_text(&src, &n, &fallback)))
    }

    /// Whether the project's workflow opens the task's pull request once its agent's work in In progress is done.
    pub fn board_opens_pr(&self, task: &Task) -> R<bool> {
        if task.merging || task.remerge {
            return Ok(false);
        }
        Ok(self
            .work_column(task, Status::InProgress)?
            .is_some_and(|(w, n)| opens_pr(&w.graph, &n.id)))
    }

    /// How the task's agent merges it, if the workflow's Ready for merge node has a prompt.
    pub fn merge_instructions(&self, task: &Task) -> R<Option<String>> {
        let Some((w, n)) = self.work_column(task, Status::ReadyForMerge)? else {
            return Ok(None);
        };
        let project = self.project(task.project_id.as_deref())?;
        let src = self.value_source((&w.id, &w.name, &w.graph), task, project.as_ref(), None)?;
        let text = js_trim(&input_value(&src, &n.id, "prompt", &n.prompt)).to_owned();
        Ok((!text.is_empty()).then_some(text))
    }

    /// How the merging agent says it's merged, when the workflow moves the task to Done.
    pub fn merge_finish(&self, task: &Task) -> R<Option<String>> {
        Ok(self
            .merges_to_done(task)?
            .and_then(|(w, n)| merge_finish_then(&w.graph, &n))
            .map(|then| workflow_merge_finish(&then)))
    }

    /// The column that takes the task on once its agent's run ends with its work done.
    pub fn finish_due(&self, task: &Task) -> R<Option<FinishDue>> {
        let Some(project_id) = task
            .project_id
            .as_deref()
            .filter(|_| task.kind == TaskKind::Task)
        else {
            return Ok(None);
        };
        let Some(p) = self.project(Some(project_id))? else {
            return Ok(None);
        };
        if p.archived_at.is_some() {
            return Ok(None);
        }
        let takes = takes_start_prompt(task);
        for r in self.running(Some(&task.id))? {
            let Some(n) = waiting_column(&r) else {
                continue;
            };
            if !self.later_run(&task.id, r.task_run.as_deref())? {
                continue;
            }
            return Ok(Some(FinishDue {
                workflow_id: r.workflow_id.clone(),
                node: n.id.clone(),
                status: n.status,
                run_id: Some(r.id.clone()),
                asks_finish: asks_finish(n, takes),
                note: done_note(&r.graph, n),
            }));
        }
        let found = self
            .columns_of(project_id, Status::InProgress)?
            .into_iter()
            .find(|(w, n)| {
                n.done_when == Some(huntaway_protocol::contracts::WorkflowDoneWhen::Finish)
                    || flow_edges(&w.graph).iter().any(|e| e.from == n.id)
            });
        Ok(found.map(|(w, n)| FinishDue {
            workflow_id: w.id.clone(),
            node: n.id.clone(),
            status: n.status,
            run_id: None,
            asks_finish: asks_finish(&n, takes),
            note: done_note(&w.graph, &n),
        }))
    }
}

/// Whether node `id` ran in run `r` (not pending nor skipped).
fn ran(r: &RunState, id: &str) -> bool {
    r.nodes.get(id).is_some_and(|n| {
        !matches!(
            n.state,
            WorkflowNodeState::Pending | WorkflowNodeState::Skipped
        )
    })
}

/// The latest run of each workflow on the task, newest first. With `steps`, also the latest earlier run in which each
/// of its agent steps ran, where the latest skipped it.
pub fn latest_runs(all: &[RunState], steps: bool) -> Vec<RunState> {
    let mut out: Vec<&RunState> = vec![];
    for latest in all {
        if out.iter().any(|r| r.workflow_id == latest.workflow_id) {
            continue;
        }
        out.push(latest);
        if !steps {
            continue;
        }
        for n in &latest.graph.nodes {
            let WorkflowNode::Agent(a) = n else { continue };
            if ran(latest, &a.id) {
                continue;
            }
            if let Some(earlier) = all
                .iter()
                .find(|r| r.workflow_id == latest.workflow_id && r.id != latest.id && ran(r, &a.id))
                && !out.iter().any(|x| std::ptr::eq(*x, earlier))
            {
                out.push(earlier);
            }
        }
    }
    let index = |r: &RunState| all.iter().position(|x| std::ptr::eq(x, r)).unwrap_or(0);
    let mut sorted = out.clone();
    sorted.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| index(a).cmp(&index(b)))
    });
    sorted.into_iter().cloned().collect()
}

/// The engine's reader of `WorkflowFacts` (engine/facts.ts `factsReader`), registered on the board by
/// [`WorkflowEngine::new`]; weak, as the board's areas outlive nothing the engine holds. A read that fails is logged
/// and taken as no workflow.
struct EngineFacts(std::sync::Weak<WorkflowEngine>);

impl EngineFacts {
    fn ask<A: Default>(
        &self,
        what: &str,
        task: &Task,
        f: impl FnOnce(&WorkflowEngine) -> R<A>,
    ) -> A {
        let Some(engine) = self.0.upgrade() else {
            return A::default();
        };
        f(&engine).unwrap_or_else(|e| {
            tracing::warn!(
                module = "workflows",
                "task={} reading its workflows' {what}: {e:?}",
                task.id
            );
            A::default()
        })
    }
}

impl huntaway_board::workflow_facts::WorkflowFactsReader for EngineFacts {
    fn start_instructions(&self, task: &Task) -> Option<String> {
        self.ask("start", task, |e| e.start_instructions(task))
    }
    fn board_opens_pr(&self, task: &Task) -> bool {
        self.ask("pull request", task, |e| e.board_opens_pr(task))
    }
    fn merge_instructions(&self, task: &Task) -> Option<String> {
        self.ask("merge prompt", task, |e| e.merge_instructions(task))
    }
    fn merge_finish(&self, task: &Task) -> Option<String> {
        self.ask("merge finish", task, |e| e.merge_finish(task))
    }
    fn finish_due(&self, task: &Task) -> Option<FinishDue> {
        self.ask("column due", task, |e| e.finish_due(task))
    }
    fn with_finish(&self, task: &Task, text: &str) -> String {
        match self.0.upgrade() {
            Some(e) => e.with_finish(task, text),
            None => text.to_owned(),
        }
    }
}

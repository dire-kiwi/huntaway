//! The commands on a thread's agent (apps/server/src/runs/Runs.ts; docs/plan/07-agents.md, The run, Starting;
//! inventory 01, section 2, "Starting a run", "Messages while a run is live", "Stopping", "Gates"). Each takes the
//! task's lock, decides with a plain function ([`decide_send`]), and commits in one transaction. Starting a run has two
//! parts: registering it (one transaction: the run, the queue it takes, the thread items that explain it, the task's
//! columns), then launching it, a task per thread that prepares its folder, starts its shim and hands it to the
//! follower. A stop while it is being prepared gives that up.
//!
//! The usage gate (`usageGate`, R3.6): a task waiting for its config's reset waits on; a config out of usage moves a
//! task that hasn't started to another of its configs with room (`limit_switch`) or makes it wait for the reset
//! (`limit_wait`), as the profile says; `waitForReset` is "Carry on then" (`tasks.waitForLimit`). Titles (R3.6): the
//! user's prompt that may say something new refreshes the title, and a task created with only a description has its
//! title written before it starts. The banner's Stop of the background shells is `stop_background` (R3.7).
//!
//! From the areas that have them: the output styles' listing (`AgentTools::task_skills`), telemetry's `run_start` (6.9)
//! and the assistant's routines' reports (6.7), the last two through what the launch prepared
//! ([`crate::launch::Prepared`]).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};

use huntaway_agents::prompts::start_instructions_for;
use huntaway_board::Areas;
use huntaway_board::tasks::columns::{TaskColumns, lead_id};
use huntaway_board::tasks::decide::derive_columns;
use huntaway_board::tasks::lanes::{active_merge, merge_lane, stack_waits};
use huntaway_board::tasks::repo;
use huntaway_board::tasks::sets::{lead_of, set_waits_for};
use huntaway_board::{Fail, new_id, now};
use huntaway_platform::changes::{Actor, Change, RunExitStatus};
use huntaway_platform::db::{Db, Tx};
use huntaway_platform::keyed_lock::LockKey;
use huntaway_prompts::build::start::plan_rest;
use huntaway_prompts::js;
use huntaway_protocol::contracts::{
    DocumentLabel, NewTask, NewTaskStart, Status, Task, TaskKind, TaskMergeApproval,
};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::thread::NoticeLevel;
use huntaway_store::rows::run::NewRun;
use huntaway_store::rows::task::{self as task_rows, MessageSource, Queued};
use huntaway_store::rows::{project, run as run_rows};
use huntaway_threads::threads::{Threads, UserMessageMeta};
use rusqlite::Connection;
use tokio::sync::watch;

use crate::dir::RunDir;
use crate::follower::RunFollower;
use crate::hooks::Background;
use crate::input::{RunInput, publish, publish_in};
use crate::launch::{LaunchFacts, Prepared};
use crate::queue::{
    Combined, LiveRun, Outgoing, Refusal, SendDecision, SendFacts, SendTask, Take, combine,
    decide_send, is_compact, new_command, output_style_command, row_of, taken_at_start,
};
use crate::recovery::{Adopted, Recovery};
use crate::repo::RunRepo;
use crate::requests::AgentRequests;
use crate::shim::{ProcessSpec, Shim};
use crate::{Run, RunColumns, RunKind, RunPhase, StopState};

/// Why a message can't be sent (`SendRefused`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusedReason {
    Archived,
    MergeQueued,
    NoAgents,
    AlreadyRunning,
    NoConversation,
    NothingQueued,
    AgentRunning,
}

impl RefusedReason {
    pub fn as_str(self) -> &'static str {
        match self {
            RefusedReason::Archived => "archived",
            RefusedReason::MergeQueued => "merge_queued",
            RefusedReason::NoAgents => "no_agents",
            RefusedReason::AlreadyRunning => "already_running",
            RefusedReason::NoConversation => "no_conversation",
            RefusedReason::NothingQueued => "nothing_queued",
            RefusedReason::AgentRunning => "agent_running",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendRefused {
    pub reason: RefusedReason,
    pub detail: String,
}

/// Why a command on a thread's agent failed: the board's error (a task that isn't there, a defect), or a refusal.
#[derive(Debug, Clone, PartialEq)]
pub enum RunsError {
    Board(Fail),
    Refused(SendRefused),
}

impl RunsError {
    /// The first line of what went wrong, as a notice quotes it.
    pub fn first_line(&self) -> String {
        let all = match self {
            RunsError::Refused(r) => r.detail.clone(),
            RunsError::Board(Fail::Error(e)) => format!("{e:?}"),
            RunsError::Board(Fail::Defect(d)) => d.clone(),
        };
        all.split('\n').next().unwrap_or("").to_owned()
    }

    /// The contract's error for it, as the RPC answers (`sendRefused`).
    pub fn to_rpc(&self) -> Result<RpcError, String> {
        use huntaway_protocol::contracts::ConflictReason as C;
        match self {
            RunsError::Board(Fail::Error(e)) => Ok(e.clone()),
            RunsError::Board(Fail::Defect(d)) => Err(d.clone()),
            RunsError::Refused(r) => {
                let conflict = match r.reason {
                    RefusedReason::Archived => Some(C::Archived),
                    RefusedReason::MergeQueued => Some(C::Merging),
                    RefusedReason::AlreadyRunning => Some(C::AlreadyRunning),
                    RefusedReason::AgentRunning => Some(C::AgentRunning),
                    RefusedReason::NothingQueued => Some(C::ChangedMeanwhile),
                    RefusedReason::NoConversation | RefusedReason::NoAgents => None,
                };
                Ok(match conflict {
                    Some(reason) => RpcError::Conflict {
                        reason,
                        detail: r.detail.clone(),
                    },
                    None if r.reason == RefusedReason::NoAgents => RpcError::Unavailable {
                        what: "agents".into(),
                        reason: r.detail.clone(),
                    },
                    None => RpcError::invalid("text", r.detail.clone()),
                })
            }
        }
    }
}

impl From<Fail> for RunsError {
    fn from(e: Fail) -> Self {
        RunsError::Board(e)
    }
}

impl From<rusqlite::Error> for RunsError {
    fn from(e: rusqlite::Error) -> Self {
        RunsError::Board(e.into())
    }
}

impl From<huntaway_store::Error> for RunsError {
    fn from(e: huntaway_store::Error) -> Self {
        RunsError::Board(e.into())
    }
}

impl From<huntaway_threads::threads::Error> for RunsError {
    fn from(e: huntaway_threads::threads::Error) -> Self {
        match e {
            huntaway_threads::threads::Error::TaskNotFound(id) => {
                RunsError::Board(Fail::Error(RpcError::not_found("task", id)))
            }
            other => RunsError::Board(Fail::Defect(other.to_string())),
        }
    }
}

fn refused(r: Refusal) -> RunsError {
    let (reason, detail) = match r {
        Refusal::Archived { project } => (
            RefusedReason::Archived,
            format!(
                "the project \"{project}\" is archived; unarchive it in the board's settings to run its agents"
            ),
        ),
        Refusal::MergeQueued { after } => (
            RefusedReason::MergeQueued,
            format!(
                "this task is queued to merge after \"{after}\"; move it out of Ready for merge to talk to its agent now"
            ),
        ),
        Refusal::NoAgents => (
            RefusedReason::NoAgents,
            "This host doesn't run agents (it was started with --no-agents)".into(),
        ),
        Refusal::AlreadyRunning => (
            RefusedReason::AlreadyRunning,
            "an agent is already running on this thread".into(),
        ),
        Refusal::NoConversation => (
            RefusedReason::NoConversation,
            "There's no conversation to compact yet".into(),
        ),
    };
    RunsError::Refused(SendRefused { reason, detail })
}

fn nothing_queued() -> RunsError {
    RunsError::Refused(SendRefused {
        reason: RefusedReason::NothingQueued,
        detail: "nothing is queued to send".into(),
    })
}

type R<T> = Result<T, RunsError>;

/// What writes the thread items that explain a run, in its registration's transaction (a compaction's notice): the
/// write number its first turn starts with.
type Explain = dyn Fn(&mut Tx<'_>, &Task) -> R<Option<i64>> + Sync;

/// Who a message's change is recorded as caused by.
fn actor_of(message: Option<&Outgoing>) -> Actor {
    if message.is_some_and(|m| m.source == MessageSource::User) {
        Actor::User
    } else {
        Actor::Board
    }
}

/// The task, or `NotFound("task", id)`.
pub fn load_task(c: &Connection, id: &str) -> R<Task> {
    repo::get(c, id)?.ok_or_else(|| RunsError::Board(Fail::Error(RpcError::not_found("task", id))))
}

/// Writes `columns` on `before` with what follows from them, in the caller's transaction, and publishes the task.
pub fn write(tx: &mut Tx<'_>, before: &Task, columns: TaskColumns, at: &str) -> R<Task> {
    let columns = derive_columns(before, columns, at, None);
    repo::write(tx, &before.id, &columns, at)?;
    let after = load_task(tx, &before.id)?;
    emit_task(tx, &after);
    Ok(after)
}

fn emit_task(tx: &mut Tx<'_>, task: &Task) {
    if let Ok(v) = serde_json::to_value(task) {
        tx.emit("task", [("task".to_owned(), v)]);
    }
}

/// What registering a run did.
struct Registered {
    run: Run,
    text: String,
    before: Task,
    after: Task,
}

/// Why a launch ended before its agent started.
enum LaunchEnd {
    /// A stop gave it up.
    Interrupted,
    Failed(String),
}

/// A launch being prepared: its stop, and its end.
struct Launching {
    run: String,
    /// Set with `send_replace`: the launch reads it after its receiver has gone (once it is prepared), and a `send`
    /// with no receiver left changes nothing, so a stop while the shim started was lost and the agent went on.
    cancel: watch::Sender<bool>,
    done: watch::Receiver<bool>,
    /// Its agent has started and the launch won't look at `cancel` again: a stop goes to the agent. Set, and `cancel`
    /// sent, only under the map's lock, so that a stop either gives the launch up or reaches the agent.
    handed_over: bool,
}

/// A thread's own words for the board's notices: what `threads.notice` writes, a task gone meanwhile left be.
fn notice_in(
    threads: &Threads,
    tx: &mut Tx<'_>,
    task: &str,
    level: NoticeLevel,
    text: &str,
    detail: Option<&str>,
) -> R<()> {
    match threads.notice_in(tx, task, level, text, detail) {
        Ok(_) | Err(huntaway_threads::threads::Error::TaskNotFound(_)) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// What the Runs service is built from.
pub struct RunsParts {
    pub areas: Arc<Areas>,
    pub repo: Arc<RunRepo>,
    pub dir: Arc<RunDir>,
    pub shim: Arc<Shim>,
    pub input: Arc<RunInput>,
    pub follower: Arc<RunFollower>,
    pub threads: Arc<Threads>,
    pub facts: Arc<LaunchFacts>,
    pub requests: Arc<AgentRequests>,
    pub background: Arc<dyn Background>,
    pub recovery: Arc<Recovery>,
    /// The configs' usage, for the usage gate (`Usage.outUntil`): none in tests that leave it out.
    pub usage: Option<Arc<huntaway_board::usage::Usages>>,
    /// Task titles: none in tests that leave them out (a described task then starts with its placeholder title).
    pub titles: Option<Arc<huntaway_agents::titles::Titles>>,
    /// The context meter, which `/new` clears.
    pub meter: Option<Arc<huntaway_agents::context_meter::ContextMeter>>,
}

pub struct Runs {
    p: RunsParts,
    launches: Mutex<HashMap<String, Launching>>,
    /// The runs that may write their task's documents folder (they started with labels): a `/plan` is steered only
    /// into those. Lost on a restart, as on the TypeScript server.
    writes_documents: Mutex<HashSet<String>>,
    me: Weak<Runs>,
}

impl Runs {
    pub fn new(parts: RunsParts) -> Arc<Runs> {
        Arc::new_cyclic(|me| Runs {
            p: parts,
            launches: Mutex::default(),
            writes_documents: Mutex::default(),
            me: me.clone(),
        })
    }

    fn this(&self) -> Arc<Runs> {
        self.me.upgrade().expect("Runs is held by an Arc")
    }

    fn db(&self) -> &Arc<Db> {
        &self.p.areas.db
    }

    pub fn input(&self) -> &Arc<RunInput> {
        &self.p.input
    }

    pub fn requests(&self) -> &Arc<AgentRequests> {
        &self.p.requests
    }

    /// What a launch reads (the reviews and summaries read a thread's config with it).
    pub fn facts(&self) -> &Arc<LaunchFacts> {
        &self.p.facts
    }

    fn load(&self, id: &str) -> R<Task> {
        self.db().read(|c| load_task(c, id))
    }

    fn offer(&self, before: Task, after: Task, cause: Actor) {
        self.p.areas.changes.offer(Change::TaskChanged {
            before: Some(Box::new(before)),
            after: Some(Box::new(after)),
            cause,
            notes: vec![],
        });
    }

    /// The run going on the thread, if any.
    fn live_run(&self, task: &str) -> R<Option<Run>> {
        Ok(self
            .db()
            .read(|c| run_rows::latest(c, task, None))?
            .filter(|r| r.is_live()))
    }

    pub fn is_running(&self, task: &str) -> bool {
        self.db()
            .read(|c| run_rows::has_active(c, task))
            .unwrap_or(false)
    }

    // ---- launching ----

    /// A launch that ended before its agent started: nothing it launched goes on, and the reactor hears of its end.
    fn launch_ended(&self, run: &Run, end: LaunchEnd) {
        // An agent that reads its input as it works would wait for more forever, and one started after the launch gave
        // up on it would work unseen.
        self.p.background.keep_killed(&run.id);
        self.p.shim.reap(&run.id);
        let error = match end {
            LaunchEnd::Interrupted => "it was stopped while it was being prepared".to_owned(),
            LaunchEnd::Failed(e) => {
                tracing::error!(
                    module = "runs",
                    "task={} run={} launching the agent failed: {e}",
                    run.task_id,
                    run.id
                );
                e.split('\n').next().unwrap_or("").to_owned()
            }
        };
        self.p.areas.changes.offer(Change::RunExited {
            run: run.id.clone(),
            task: run.task_id.clone(),
            exit: RunExitStatus {
                code: None,
                signal: None,
                error: Some(error),
            },
            error_tail: String::new(),
        });
    }

    /// Prepares the run's folder and starts its agent, then follows it. Given up by a stop while it prepares.
    async fn launch(
        &self,
        run: &Run,
        text: &str,
        mut cancel: watch::Receiver<bool>,
    ) -> Result<(), LaunchEnd> {
        let cancelled = async move {
            let _ = cancel.wait_for(|c| *c).await;
        };
        let prepared: Prepared = tokio::select! {
            r = self.p.facts.launch(run, text) => r.map_err(|e| LaunchEnd::Failed(e.0))?,
            _ = cancelled => return Err(LaunchEnd::Interrupted),
        };
        if prepared.writes_documents {
            self.writes_documents
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(run.id.clone());
        }
        self.p
            .dir
            .prepare(&run.id, &prepared.spec.launch())
            .map_err(|e| LaunchEnd::Failed(e.to_string()))?;
        // Not if it was stopped meanwhile (after spec.json, which a reap goes by): an agent started now would work
        // unseen.
        let row = self.p.repo.get(&run.id).ok().flatten();
        if row.is_none_or(|r| r.stop != StopState::None) {
            return Err(LaunchEnd::Interrupted);
        }
        // Once the shim is asked to start, it is let finish: a stop meanwhile reaps what it started.
        let spec = &prepared.spec;
        self.p
            .shim
            .spawn(
                &run.id,
                &ProcessSpec {
                    program: spec.program.clone(),
                    args: spec.args.clone(),
                    env: spec.env.clone(),
                    cwd: spec.cwd.clone(),
                },
            )
            .await
            .map_err(|e| LaunchEnd::Failed(e.reason))?;
        // The launch's last look at a stop: from here one goes to the agent.
        if !self.hand_over(&run.task_id, &run.id) {
            return Err(LaunchEnd::Interrupted);
        }
        self.p
            .repo
            .set_phase(&run.id, RunPhase::Running)
            .map_err(|e| LaunchEnd::Failed(e.to_string()))?;
        // 6.9: telemetry's `run_start`.
        if let (Some(info), Some(t)) = (&prepared.run_start, self.p.repo.db().telemetry()) {
            t.task_event(
                &run.task_id,
                huntaway_platform::telemetry::row(serde_json::json!({
                    "event": "run_start",
                    "run_id": run.id,
                    "kind": run.kind.as_str(),
                    "runtime": info.runtime,
                    "model": info.model,
                    "effort": info.effort,
                    "attrs": {"permission_mode": info.permission_mode, "resume": info.resume},
                })),
            );
        }
        // 4.3: the conversation rollback a rewind asked for is done with (made, or for another session).
        if let Some(c) = self.p.facts.checkpoints() {
            c.rewound(&run.task_id, prepared.rewind.as_ref()).await;
        }
        // 6.7: the assistant's routines' reports it started with are read, and its conversation was told its memory.
        for f in prepared.started {
            f();
        }
        // Preparing is over: from here a stop goes to the agent, and messages sent meanwhile go to it now.
        self.p.input.write_steers(&run.task_id);
        if let Ok(Some(started)) = self.p.repo.get(&run.id) {
            self.p.follower.follow(started);
        }
        Ok(())
    }

    /// Whether the launch of `run` goes on (it wasn't stopped), its stops from now on the agent's.
    fn hand_over(&self, task: &str, run: &str) -> bool {
        let mut launches = self.launches.lock().unwrap_or_else(|e| e.into_inner());
        match launches.get_mut(task) {
            Some(l) if l.run == run => {
                if *l.cancel.borrow() {
                    return false;
                }
                l.handed_over = true;
                true
            }
            _ => true,
        }
    }

    /// Launches `run` in the background, one per task.
    fn spawn_launch(&self, run: Run, text: String) {
        let (cancel, cancel_rx) = watch::channel(false);
        let (done_tx, done) = watch::channel(false);
        let me = self.this();
        {
            let mut launches = self.launches.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(old) = launches.insert(
                run.task_id.clone(),
                Launching {
                    run: run.id.clone(),
                    cancel,
                    done,
                    handed_over: false,
                },
            ) {
                old.cancel.send_replace(true);
            }
        }
        tokio::spawn(async move {
            let ended = me.launch(&run, &text, cancel_rx).await;
            if let Err(end) = ended {
                me.launch_ended(&run, end);
            }
            {
                let mut launches = me.launches.lock().unwrap_or_else(|e| e.into_inner());
                if launches.get(&run.task_id).is_some_and(|l| l.run == run.id) {
                    launches.remove(&run.task_id);
                }
            }
            done_tx.send_replace(true);
        });
    }

    /// Waits until the task's run being prepared, if any, has started its agent or given up (tests).
    pub async fn launched(&self, task: &str) {
        let done = self
            .launches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(task)
            .map(|l| l.done.clone());
        if let Some(mut done) = done {
            let _ = done.wait_for(|d| *d).await;
        }
    }

    // ---- registering ----

    /// The thread items that explain a run, in its registration's transaction: its message, or a task's start.
    fn record(
        &self,
        tx: &mut Tx<'_>,
        task: &Task,
        kind: RunKind,
        combined: &Combined,
        message: Option<&Outgoing>,
    ) -> R<Option<i64>> {
        if !js::trim(&combined.text).is_empty() {
            let meta = UserMessageMeta {
                auto: message.is_some_and(|m| m.auto),
                review_round: message.and_then(|m| m.review_round),
                from_agent: combined.from_agent,
                user_text: if combined.from_agent {
                    None
                } else {
                    combined.user_text.clone().filter(|u| *u != combined.text)
                },
                routine: combined.routine,
                ..UserMessageMeta::default()
            };
            return Ok(Some(self.p.threads.user_message_in(
                tx,
                &task.id,
                &combined.text,
                &meta,
            )?));
        }
        if task.session_id.is_none() && task.kind == TaskKind::Task && kind != RunKind::Compact {
            let project = match &task.project_id {
                Some(p) => project::get(tx, p)?,
                None => None,
            };
            let text = start_instructions_for(task, project.as_ref());
            let meta = UserMessageMeta {
                auto: true,
                start: true,
                routine: combined.routine,
                ..UserMessageMeta::default()
            };
            return Ok(Some(
                self.p.threads.user_message_in(tx, &task.id, &text, &meta)?,
            ));
        }
        Ok(None)
    }

    /// Register a run (one transaction): the run `preparing`, what is queued taken (`take`), the thread items that
    /// explain it, the task running. Either the message is still queued, or all of it is recorded.
    fn register(
        &self,
        id: &str,
        message: Option<&Outgoing>,
        kind: RunKind,
        take: Take,
        explain: Option<&Explain>,
    ) -> R<Registered> {
        let run_id = new_id();
        let at = now();
        self.db().tx(|tx| {
            let before = load_task(tx, id)?;
            if run_rows::has_active(tx, id)? {
                return Err(refused(Refusal::AlreadyRunning));
            }
            // What follows a `/compact` or `/plan` stays queued, for when this run ends (HE-113).
            let queued = if take == Take::No {
                vec![]
            } else {
                task_rows::take_queued(tx, id)?
            };
            let texts: Vec<&str> = queued.iter().map(|q| q.text.as_str()).collect();
            let n = taken_at_start(&texts, take);
            let taken: Vec<Queued> = queued[..n].to_vec();
            for row in &queued[n..] {
                task_rows::enqueue_row(tx, id, row, &at)?;
            }
            if take == Take::Only && taken.iter().all(|q| js::trim(&q.text).is_empty()) {
                return Err(nothing_queued());
            }
            let mut parts = taken;
            if let Some(m) = message {
                parts.push(row_of(m));
            }
            let combined = combine(&parts);
            let run = run_rows::insert(
                tx,
                &NewRun {
                    id: run_id.clone(),
                    task_id: id.to_owned(),
                    kind,
                    hops: combined.hops,
                    created_at: at.clone(),
                },
            )?;
            // 6.5: the automation runs whose messages it starts with are its, for their cost.
            run_rows::charge_automation_runs(tx, &run.id, &combined.automation_runs)?;
            let write_no = match explain {
                None => self.record(tx, &before, kind, &combined, message)?,
                Some(f) => f(tx, &before)?,
            };
            // The message its first turn starts with (checkpoints).
            if let Some(n) = write_no {
                run_rows::update(
                    tx,
                    &run.id,
                    &RunColumns {
                        write_no: Some(Some(n)),
                        ..RunColumns::default()
                    },
                )?;
            }
            let compact = kind == RunKind::Compact;
            let mut columns = TaskColumns {
                running: Some(true),
                steerable: Some(!compact),
                ..Default::default()
            };
            // A queued message sent as the last run ends carries on the same stretch of work.
            if !before.running {
                columns.run_started_at = Some(Some(at.clone()));
            }
            // A compaction never moves the card.
            if !compact {
                columns.attention_reason = Some(None);
                columns.waiting = Some(false);
                columns.limit_reset_at = Some(None);
                if before.kind == TaskKind::Task {
                    columns.status = Some(if before.merging {
                        Status::ReadyForMerge
                    } else {
                        Status::InProgress
                    });
                }
            }
            let after = write(tx, &before, columns, &at)?;
            let run = run_rows::get(tx, &run.id)?.unwrap_or(run);
            Ok(Registered {
                run,
                text: combined.text,
                before,
                after,
            })
        })
    }

    /// Register a run and launch it in the background.
    fn start(
        &self,
        id: &str,
        message: Option<&Outgoing>,
        kind: RunKind,
        take: Take,
        explain: Option<&Explain>,
    ) -> R<Task> {
        let done = self.register(id, message, kind, take, explain)?;
        self.offer(done.before.clone(), done.after.clone(), actor_of(message));
        self.spawn_launch(done.run.clone(), done.text.clone());
        // The agent is changing the work under review: its review and summaries are superseded, by the reactor.
        if kind == RunKind::Prompt && done.after.kind == TaskKind::Task {
            self.p.areas.changes.offer(Change::PromptStarted {
                task: id.to_owned(),
                run: done.run.id.clone(),
            });
        }
        Ok(done.after)
    }

    // ---- sending ----

    /// `/plan` gives a task the plan label (in the caller's transaction), so it shows the Plan tab.
    fn plan_label(tx: &mut Tx<'_>, task: &Task, at: &str) -> R<Task> {
        if task.labels.contains(&DocumentLabel::Plan) {
            return Ok(task.clone());
        }
        let labels: Vec<DocumentLabel> = [
            DocumentLabel::Plan,
            DocumentLabel::Artifact,
            DocumentLabel::Diagram,
        ]
        .into_iter()
        .filter(|l| *l == DocumentLabel::Plan || task.labels.contains(l))
        .collect();
        write(
            tx,
            task,
            TaskColumns {
                labels: Some(labels),
                ..Default::default()
            },
            at,
        )
    }

    /// The keys of the tasks `task` depends on that aren't merged.
    fn unmet_of(c: &Connection, task: &Task) -> R<Vec<String>> {
        if task.depends_on.is_empty() {
            return Ok(vec![]);
        }
        Ok(repo::get_many(c, &task.depends_on)?
            .into_iter()
            .filter(|t| !huntaway_board::tasks::dependencies::is_merged(t.status, t.resolution))
            .map(|t| t.key)
            .collect())
    }

    /// 4.7: the title of the task merging in `task`'s merge lane, if another and it waits for its turn.
    fn active_merge_of(c: &Connection, task: &Task) -> R<Option<String>> {
        let Some(project) = &task.project_id else {
            return Ok(None);
        };
        if !task.merging || task.merge_approval == Some(TaskMergeApproval::Pending) {
            return Ok(None);
        }
        let rows = repo::project_tasks(c, project)?;
        let finished: HashSet<String> = {
            let mut s = c.prepare_cached(
                "SELECT t.id FROM tasks t WHERE t.project_id = ?1 AND t.kind = 'task'
                   AND (SELECT r.finished FROM runs r WHERE r.task_id = t.id ORDER BY r.seq DESC LIMIT 1) = 1",
            )?;
            s.query_map([project], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        let lane = merge_lane(&rows, task).map(str::to_owned);
        Ok(active_merge(&rows, lane.as_deref(), &finished)
            .filter(|o| o.id != task.id)
            .map(|o| o.title.clone()))
    }

    /// 4.8, HE-119: a stack level (or a set's task) waiting in Ready for merge isn't merging yet, so a message to it
    /// takes it out of the merge queue while its agent works; it goes back to waiting when its run ends (`remerge`).
    fn out_of_stack_wait(&self, task: Task, live: bool) -> R<Task> {
        if !task.merging
            || task.status != Status::ReadyForMerge
            || task.running
            || live
            || task.merge_approval == Some(TaskMergeApproval::Pending)
        {
            return Ok(task);
        }
        let Some(project) = task.project_id.clone() else {
            return Ok(task);
        };
        let (stacked, set_waits) = self.db().read(|c| -> R<_> {
            let rows = repo::project_tasks(c, &project)?;
            let stacked = stack_waits(&rows, &task);
            let set = repo::in_set(c, lead_of(&task))?;
            let refs: Vec<&Task> = set.iter().collect();
            Ok((stacked, !set_waits_for(&refs, &task).is_empty()))
        })?;
        if !stacked && !set_waits {
            return Ok(task);
        }
        let at = now();
        let after = self.db().tx(|tx| {
            let text = format!(
                "Out of Ready for merge while its agent works: it goes back to waiting for {} when it's done",
                if stacked {
                    "the task it lands after"
                } else {
                    "the rest of its set"
                }
            );
            notice_in(&self.p.threads, tx, &task.id, NoticeLevel::Info, &text, None)?;
            write(
                tx,
                &task,
                TaskColumns {
                    status: Some(Status::InProgress),
                    merging: Some(false),
                    remerge: Some(true),
                    ..Default::default()
                },
                &at,
            )
        })?;
        self.offer(task, after.clone(), Actor::Board);
        Ok(after)
    }

    fn send_locked(&self, id: &str, message: Option<&Outgoing>) -> R<Task> {
        let live = self.live_run(id)?;
        let task = self.out_of_stack_wait(self.load(id)?, live.is_some())?;
        let text = message
            .map(|m| js::trim(&m.text).to_owned())
            .unwrap_or_default();
        let plan = task.kind == TaskKind::Task
            && message.is_some_and(|m| !m.review)
            && plan_rest(&text).is_some();
        let (project, active, unmet, held_by) = self.db().read(|c| -> R<_> {
            let project = match &task.project_id {
                Some(p) => project::get(c, p)?.map(|p| (p.name, p.archived_at.is_some())),
                None => None,
            };
            let held_by = if lead_id(&task).is_some() && live.is_none() {
                repo::held_by(c, &task.id)?.map(|t| t.key)
            } else {
                None
            };
            Ok((
                project,
                Self::active_merge_of(c, &task)?,
                Self::unmet_of(c, &task)?,
                held_by,
            ))
        })?;
        let decision = decide_send(&SendFacts {
            task: SendTask::from(&task),
            message: message.cloned(),
            plan,
            project,
            active_merge: active,
            live: live.as_ref().map(|r| LiveRun {
                kind: r.kind,
                phase: r.phase,
                accepts_input: self.p.dir.folder(&r.id).accepts_input(),
                between_turns: r.between_turns,
                writes_documents: self
                    .writes_documents
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains(&r.id),
            }),
            agents: !self.p.areas.no_agents,
            unmet,
            held_by,
        });
        let at = now();
        let labelled = |tx: &mut Tx<'_>, t: &Task| -> R<Task> {
            if plan {
                Self::plan_label(tx, t, &at)
            } else {
                Ok(t.clone())
            }
        };
        match decision {
            SendDecision::Refuse(r) => Err(refused(r)),
            SendDecision::Nothing => Ok(task),
            SendDecision::Steer => {
                let (Some(message), Some(live)) = (message, &live) else {
                    return Ok(task);
                };
                let steer = new_id();
                self.db().tx(|tx| -> R<()> {
                    task_rows::add_steer(
                        tx,
                        id,
                        &steer,
                        &live.id,
                        &text,
                        message.source,
                        message.automation_run_id.as_deref(),
                        message.hops,
                        &at,
                    )?;
                    labelled(tx, &task)?;
                    Ok(())
                })?;
                self.p.input.write_steers(id);
                publish(self.db(), id);
                self.load(id)
            }
            SendDecision::Queue => {
                let Some(message) = message else {
                    return Ok(task);
                };
                self.db().tx(|tx| {
                    task_rows::enqueue_row(tx, id, &row_of(message), &at)?;
                    labelled(tx, &task)?;
                    let after = load_task(tx, id)?;
                    emit_task(tx, &after);
                    Ok(after)
                })
            }
            // HE-118: its lead's run works in its worktree: the message waits, the task in To do, until that run ends.
            SendDecision::HoldForLead { lead } => {
                let Some(message) = message else {
                    return Ok(task);
                };
                self.db().tx(|tx| {
                    let first = task_rows::queued(tx, id)?.is_empty();
                    task_rows::enqueue_row(tx, id, &row_of(message), &at)?;
                    labelled(tx, &task)?;
                    if first {
                        let text = format!(
                            "Queued until {lead}'s run ends: its lead is working in this task's worktree"
                        );
                        notice_in(&self.p.threads, tx, id, NoticeLevel::Info, &text, None)?;
                    }
                    let after = load_task(tx, id)?;
                    emit_task(tx, &after);
                    Ok(after)
                })
            }
            SendDecision::WaitForDependencies { unmet } => {
                let after = self.db().tx(|tx| -> R<Task> {
                    if let Some(message) = message {
                        task_rows::enqueue_row(tx, id, &row_of(message), &at)?;
                    } else if task_rows::queued(tx, id)?
                        .iter()
                        .all(|q| js::trim(&q.text).is_empty())
                    {
                        return Err(nothing_queued());
                    }
                    let before = labelled(tx, &task)?;
                    if !task.waiting {
                        let text = format!(
                            "Queued until {} {} merged",
                            unmet.join(", "),
                            if unmet.len() == 1 { "is" } else { "are" }
                        );
                        notice_in(&self.p.threads, tx, id, NoticeLevel::Info, &text, None)?;
                    }
                    // Reached as a run ends (its queued message sent): unless another has started since, no run goes on.
                    let idle = task.running && !run_rows::has_active(tx, id)?;
                    let mut columns = TaskColumns {
                        waiting: Some(true),
                        status: Some(Status::InProgress),
                        attention_reason: Some(None),
                        ..Default::default()
                    };
                    if idle {
                        columns.running = Some(false);
                    }
                    write(tx, &before, columns, &at)
                })?;
                self.offer(task, after.clone(), actor_of(message));
                Ok(after)
            }
            SendDecision::Start { kind, take } => {
                // A config that's out of usage would refuse the run: it starts on another, or waits for the reset.
                if kind == RunKind::Prompt
                    && task.kind == TaskKind::Task
                    && !task.merging
                    && let Some(held) = self.usage_gate(&task, message, &at)?
                {
                    return Ok(held);
                }
                if plan {
                    self.db().tx(|tx| labelled(tx, &task))?;
                    let _ = std::fs::create_dir_all(self.p.facts.documents_of(id));
                }
                self.start(id, message, kind, take, None)
            }
        }
    }

    /// Before a run of `task` starts (the old `usage::before_run`): already waiting for a reset, a message joins the
    /// queue; else with its config out of usage, a task that hasn't started moves to another config of the same agent
    /// with room (the profile's `limit_switch`), or it waits for the reset (`limit_wait`). The task if it waits.
    fn usage_gate(&self, task: &Task, message: Option<&Outgoing>, at: &str) -> R<Option<Task>> {
        let now_ms = chrono::DateTime::parse_from_rfc3339(at)
            .map(|t| t.timestamp_millis())
            .unwrap_or_else(|_| chrono::Utc::now().timestamp_millis());
        let own = self.p.facts.config(task);
        let name = own
            .as_ref()
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "its config".into());
        if let Some(until) = &task.limit_reset_at
            && task.waiting
            && !huntaway_board::tasks::dependencies::is_reset_due(until, now_ms)
        {
            return self
                .wait_for_limit(task, &name, until, message, at)
                .map(Some);
        }
        let (Some(usage), Some(own)) = (&self.p.usage, own) else {
            return Ok(None);
        };
        let profile = self
            .db()
            .read(|c| huntaway_store::rows::profile::get(c, &task.profile_id))?;
        let Some(profile) = profile.filter(|p| p.limit_wait || p.limit_switch) else {
            return Ok(None);
        };
        let Some(until) = usage.out_until(&own.id) else {
            return Ok(None);
        };
        if profile.limit_switch && task.session_id.is_none() {
            // Another of its configs with the same agent, so its model and effort still apply.
            let others = self.db().read(|c| -> R<Vec<String>> {
                let project = match &task.project_id {
                    Some(p) => repo::project(c, p)?,
                    None => None,
                };
                Ok(repo::configs(c, &task.profile_id, project.as_ref())?)
            })?;
            for other in others {
                if other == own.id {
                    continue;
                }
                let row = self
                    .db()
                    .read(|c| huntaway_store::rows::agent_config::get(c, &other))?;
                let Some(row) = row.filter(|r| r.agent == own.agent) else {
                    continue;
                };
                if usage.out_until(&other).is_some() {
                    continue;
                }
                let after = self.db().tx(|tx| -> R<Task> {
                    let after = write(
                        tx,
                        task,
                        TaskColumns {
                            claude_config_id: Some(Some(other.clone())),
                            ..Default::default()
                        },
                        at,
                    )?;
                    let text = format!(
                        "Starting on {} instead: {} is out of usage",
                        row.name, own.name
                    );
                    let detail = format!("{} resets at {until}", own.name);
                    notice_in(
                        &self.p.threads,
                        tx,
                        &task.id,
                        NoticeLevel::Info,
                        &text,
                        Some(&detail),
                    )?;
                    Ok(after)
                })?;
                let _ = after;
                return Ok(None);
            }
        }
        if !profile.limit_wait {
            return Ok(None);
        }
        self.wait_for_limit(task, &own.name, &until, message, at)
            .map(Some)
    }

    /// "Carry on then" (`tasks.waitForLimit`, the old `wait_for_reset`): a task whose agent ran out of usage waits in
    /// In progress for the reset. Refused for a thread, a merge, one not out of usage, or one whose agent is running.
    pub async fn wait_for_reset(&self, id: &str) -> R<Task> {
        self.locked(id, || {
            let task = self.load(id)?;
            let conflict = |detail: &str| {
                RunsError::Board(Fail::Error(RpcError::Conflict {
                    reason: huntaway_protocol::contracts::ConflictReason::ChangedMeanwhile,
                    detail: detail.into(),
                }))
            };
            if task.kind != TaskKind::Task {
                return Err(RunsError::Board(Fail::Error(RpcError::invalid(
                    "id",
                    "only tasks can wait for a usage limit to reset",
                ))));
            }
            // Out of the merge queue's slot while it waited, another merge could start alongside it.
            if task.merging {
                return Err(conflict(
                    "a merge can't wait for a usage limit to reset, as it would give up its place in the merge queue; message its agent once the limit has reset",
                ));
            }
            let at = now();
            let now_ms = chrono::DateTime::parse_from_rfc3339(&at)
                .map(|t| t.timestamp_millis())
                .unwrap_or_else(|_| chrono::Utc::now().timestamp_millis());
            let Some(until) = task
                .limit_reset_at
                .clone()
                .filter(|u| !huntaway_board::tasks::dependencies::is_reset_due(u, now_ms))
            else {
                return Err(conflict(
                    "its agent isn't out of usage (or the limit has reset already)",
                ));
            };
            if self.db().read(|c| run_rows::has_active(c, id))? {
                return Err(conflict("its agent is running"));
            }
            let name = self
                .p
                .facts
                .config(&task)
                .map(|c| c.name)
                .unwrap_or_else(|| "its config".into());
            self.wait_for_limit(&task, &name, &until, None, &at)
        })
        .await
    }

    /// The banner's Stop (`tasks.stopBackground`): the task's agent's background shells (or just `shell`) asked to
    /// stop. The ids asked; `Conflict` when its agent isn't running or has no such shell.
    pub async fn stop_background(&self, id: &str, shell: Option<&str>) -> R<Vec<String>> {
        let conflict = |detail: String| {
            RunsError::Board(Fail::Error(RpcError::Conflict {
                reason: huntaway_protocol::contracts::ConflictReason::ChangedMeanwhile,
                detail,
            }))
        };
        self.load(id)?;
        let Some(run) = self.live_run(id)? else {
            return Err(conflict("the task's agent isn't running".into()));
        };
        self.p.input.stop_background(&run, shell).map_err(conflict)
    }

    /// A task out of usage waits in In progress, keeping `message` queued, until its config's limit resets.
    fn wait_for_limit(
        &self,
        task: &Task,
        config_name: &str,
        until: &str,
        message: Option<&Outgoing>,
        at: &str,
    ) -> R<Task> {
        let after = self.db().tx(|tx| {
            if let Some(m) = message {
                task_rows::enqueue_row(tx, &task.id, &row_of(m), at)?;
            }
            if !(task.waiting && task.limit_reset_at.as_deref() == Some(until)) {
                let text = format!("Waiting for {config_name}'s usage limit to reset");
                let detail = format!("It resets at {until}");
                notice_in(
                    &self.p.threads,
                    tx,
                    &task.id,
                    NoticeLevel::Info,
                    &text,
                    Some(&detail),
                )?;
            }
            let idle = task.running && !run_rows::has_active(tx, &task.id)?;
            let mut columns = TaskColumns {
                waiting: Some(true),
                limit_reset_at: Some(Some(until.to_owned())),
                status: Some(Status::InProgress),
                attention_reason: Some(None),
                ..Default::default()
            };
            if idle {
                columns.running = Some(false);
            }
            write(tx, task, columns, at)
        })?;
        self.offer(task.clone(), after.clone(), actor_of(message));
        Ok(after)
    }

    async fn locked<T>(&self, id: &str, f: impl FnOnce() -> T) -> T {
        let _held = self.p.areas.locks.lock(LockKey::Task(id.to_owned())).await;
        f()
    }

    fn new_session_locked(&self, id: &str) -> R<Task> {
        let task = self.load(id)?;
        if self.live_run(id)?.is_some() {
            return Err(RunsError::Refused(SendRefused {
                reason: RefusedReason::AgentRunning,
                detail: "The agent is running: stop it before starting a new conversation".into(),
            }));
        }
        if task.session_id.is_none() {
            return Ok(task);
        }
        let at = now();
        // The assistant and the pens threads start it with the config their profile picks for them now.
        let picked = self.p.facts.thread_config(&task);
        let after = self.db().tx(|tx| {
            let mut columns = TaskColumns {
                session_id: Some(None),
                rewind: Some(None),
                context: Some(None),
                ..Default::default()
            };
            if let Some(p) = picked {
                columns.claude_config_id = Some(p);
            }
            let after = write(tx, &task, columns, &at)?;
            notice_in(
                &self.p.threads,
                tx,
                id,
                NoticeLevel::Info,
                "The next message starts a new conversation with the agent",
                None,
            )?;
            if let Some(m) = &self.p.meter {
                m.clear_in(tx, id)
                    .map_err(|e| RunsError::Board(Fail::Defect(e.to_string())))?;
            }
            Ok::<_, RunsError>(after)
        })?;
        self.offer(task, after.clone(), Actor::User);
        Ok(after)
    }

    /// HE-102: `/output-style [name]`: the task's runs are given the style from now on, and a running agent is told at
    /// once. Without a name, or with one its agent didn't list (`AgentTools.taskSkills`), the thread says which there
    /// are.
    async fn output_style_locked(&self, id: &str, name: &str) -> R<Task> {
        let task = self.load(id)?;
        let cfg = self.p.facts.config(&task);
        if let Some(cfg) = &cfg
            && cfg.agent != huntaway_store::rows::json::Agent::Claude
        {
            let detail = format!(
                "{} isn't a Claude Code config, so /output-style does nothing here",
                cfg.name
            );
            self.p.threads.notice(
                id,
                NoticeLevel::Warning,
                "Output styles are Claude Code's",
                Some(&detail),
            )?;
            return Ok(task);
        }
        let listing = match self.p.facts.agent_tools() {
            Some(tools) => tools.task_skills(id).await.ok(),
            None => None,
        };
        let styles = listing
            .as_ref()
            .and_then(|l| l.output_styles.clone())
            .unwrap_or_default();
        let names = styles
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let current = listing.and_then(|l| l.output_style.flatten());
        if name.is_empty() {
            let (project, profile) = self.db().read(|c| -> R<_> {
                let project = match &task.project_id {
                    Some(p) => project::get(c, p)?,
                    None => None,
                };
                Ok((
                    project,
                    huntaway_store::rows::profile::get(c, &task.profile_id)?,
                ))
            })?;
            let own = task
                .output_style
                .clone()
                .flatten()
                .filter(|s| !js::trim(s).is_empty());
            let given = match own {
                Some(s) => Some((js::trim(&s).to_owned(), "")),
                None if task.kind == TaskKind::Review => None,
                None => crate::launch::launch_style(&task, project.as_ref(), profile.as_ref()).map(
                    |s| {
                        let from = if project
                            .as_ref()
                            .and_then(|p| p.output_style.as_deref())
                            .is_some_and(|p| !js::trim(p).is_empty())
                        {
                            " (the project's)"
                        } else {
                            " (the profile's)"
                        };
                        (s, from)
                    },
                ),
            };
            let text = match (&given, &current) {
                (Some((s, from)), _) => format!("Output style: {s}{from}"),
                (None, Some(s)) => format!("Output style: {s}"),
                (None, None) => "Output style: as Claude Code's settings say".to_owned(),
            };
            let detail =
                format!("The styles: {names}. /output-style <name> picks one for this task.");
            self.p
                .threads
                .notice(id, NoticeLevel::Info, &text, Some(&detail))?;
            return Ok(task);
        }
        // Before its agent has listed them, a style of a plugin's is taken as it is named.
        let picked = match huntaway_agents::agent_tools::output_styles::style_named(&styles, name) {
            Some(p) => p,
            None if current.is_none() => name.to_owned(),
            None => {
                let text = format!("No output style is called {name}");
                let detail = format!("The styles: {names}");
                self.p
                    .threads
                    .notice(id, NoticeLevel::Warning, &text, Some(&detail))?;
                return Ok(task);
            }
        };
        let at = now();
        let after = self.db().tx(|tx| {
            let after = write(
                tx,
                &task,
                TaskColumns {
                    output_style: Some(Some(picked.clone())),
                    ..Default::default()
                },
                &at,
            )?;
            notice_in(
                &self.p.threads,
                tx,
                id,
                NoticeLevel::Info,
                &format!("Output style: {picked}"),
                Some("The agent's replies are in this style from its next turn"),
            )?;
            Ok::<_, RunsError>(after)
        })?;
        self.offer(task, after.clone(), Actor::User);
        // A run that takes input changes now; one that doesn't (or whose input has closed) ends, and the next is given it.
        if let Some(run) = self.live_run(id)?
            && run.kind != RunKind::Compact
        {
            let line = huntaway_agents::json::json_text(&serde_json::json!({
                "type": "control_request",
                "request_id": format!("output-style-{}", new_id()),
                "request": {"subtype": "apply_flag_settings", "settings": {"outputStyle": picked}},
            }));
            if let Err(e) = self.p.dir.folder(&run.id).append_input(&line) {
                tracing::warn!(
                    module = "runs",
                    "run={} telling it its output style: {e}",
                    run.id
                );
            }
        }
        Ok(after)
    }

    /// A message for a thread: steered into its live run, queued, held for its dependencies, or it starts a run.
    /// `/new` (the user's) starts a new conversation first, `/output-style` sets the task's style, `/plan` gives the
    /// task the plan label. The task as it is after.
    pub async fn send(&self, id: &str, given: Outgoing) -> R<Task> {
        let mut message = given;
        if message.source == MessageSource::User
            && let Some(style) = output_style_command(&message.text)
        {
            let styled = {
                let _held = self.p.areas.locks.lock(LockKey::Task(id.to_owned())).await;
                self.output_style_locked(id, &style.name).await?
            };
            if style.rest.is_empty() {
                return Ok(styled);
            }
            message.text = style.rest;
        }
        if message.source == MessageSource::User
            && let Some(rest) = new_command(&message.text)
        {
            let renewed = self.locked(id, || self.new_session_locked(id)).await?;
            if rest.is_empty() {
                return Ok(renewed);
            }
            message.text = rest;
            return self
                .locked(id, || self.send_locked(id, Some(&message)))
                .await;
        }
        let sent = self
            .locked(id, || self.send_locked(id, Some(&message)))
            .await?;
        // The user's prompt may have moved the task on, so its title follows.
        if message.source == MessageSource::User
            && !message.auto
            && !is_compact(&message.text)
            && huntaway_agents::titles::text::worth_asking(&message.text)
            && let Some(t) = &self.p.titles
        {
            t.refresh_later(id);
        }
        Ok(sent)
    }

    /// Send what is queued on a thread whose run has ended (`send_queued`).
    pub async fn send_queued(&self, id: &str) -> R<Task> {
        self.locked(id, || self.send_locked(id, None)).await
    }

    // ---- stopping ----

    async fn stop_locked(&self, id: &str, kill: bool) -> R<bool> {
        let Some(run) = self.live_run(id)? else {
            return Ok(false);
        };
        // Being prepared: the launch is given up, and its end reaps what it may have started.
        let launching = {
            let launches = self.launches.lock().unwrap_or_else(|e| e.into_inner());
            launches
                .get(id)
                .filter(|l| !l.handed_over)
                .map(|l| (l.run.clone(), l.done.clone()))
        };
        if let Some((launch, mut done)) = launching {
            let stop_id = format!("stop-{}", new_id());
            self.db().tx(|tx| {
                run_rows::update(
                    tx,
                    &run.id,
                    &RunColumns {
                        stop: Some(StopState::Requested),
                        stop_id: Some(Some(stop_id)),
                        ..RunColumns::default()
                    },
                )
            })?;
            // Unless its agent started meanwhile (the launch then never sees `cancel`): that one is stopped below.
            let given_up = {
                let launches = self.launches.lock().unwrap_or_else(|e| e.into_inner());
                match launches.get(id) {
                    Some(l) if l.run == launch && !l.handed_over => {
                        l.cancel.send_replace(true);
                        true
                    }
                    _ => false,
                }
            };
            if given_up {
                let _ = done.wait_for(|d| *d).await;
                return Ok(true);
            }
        }
        self.p.input.stop(&run, kill);
        Ok(true)
    }

    /// Ask the thread's run to stop: one being prepared is given up, an agent that takes input is asked to end its
    /// turn (its session stays resumable) and stopped if it hasn't within `STOP_GRACE`, others are stopped. False with
    /// no run.
    pub async fn stop(&self, id: &str) -> R<bool> {
        let _held = self.p.areas.locks.lock(LockKey::Task(id.to_owned())).await;
        self.stop_locked(id, false).await
    }

    /// Before deleting a thread: its queue and steers dropped, its run stopped at once.
    pub async fn abort(&self, id: &str) -> R<()> {
        let _held = self.p.areas.locks.lock(LockKey::Task(id.to_owned())).await;
        self.db().tx(|tx| -> R<()> {
            task_rows::take_queued(tx, id)?;
            task_rows::take_steers(tx, id, None)?;
            Ok(())
        })?;
        self.stop_locked(id, true).await?;
        Ok(())
    }

    /// Take back what is queued: the task as it was, so that the text can be given back to the user.
    pub async fn drop_queued(&self, id: &str) -> R<Task> {
        self.locked(id, || {
            self.db().tx(|tx| {
                let before = load_task(tx, id)?;
                if !task_rows::take_queued(tx, id)?.is_empty() {
                    publish_in(tx, id)?;
                }
                Ok(before)
            })
        })
        .await
    }

    /// `/new`: the thread's next message starts a new conversation with its agent; its items stay.
    pub async fn new_session(&self, id: &str) -> R<Task> {
        self.locked(id, || self.new_session_locked(id)).await
    }

    /// Compact the conversation (the board's own, `why` its notice); the card stays where it is.
    pub async fn compact(&self, id: &str, why: &str) -> R<Task> {
        self.locked(id, || {
            let task = self.load(id)?;
            if self.p.areas.no_agents {
                return Err(refused(Refusal::NoAgents));
            }
            if task.session_id.is_none() {
                return Err(refused(Refusal::NoConversation));
            }
            let threads = self.p.threads.clone();
            let why = why.to_owned();
            let explain = move |tx: &mut Tx<'_>, t: &Task| -> R<Option<i64>> {
                Ok(Some(threads.notice_in(
                    tx,
                    &t.id,
                    NoticeLevel::Info,
                    &why,
                    None,
                )?))
            };
            self.start(
                id,
                Some(&Outgoing::board("/compact")),
                RunKind::Compact,
                Take::No,
                Some(&explain),
            )
        })
        .await
    }

    /// A task just created (`Tasks.create`, from `input`): a task with only a description has its title written
    /// first (`Titles.generateLater`), then its agent starts if it is to (unless it was started by hand meanwhile);
    /// else its agent starts now if it is to (`start`: true, or a message to start it with).
    pub async fn created(&self, task: Task, input: &NewTask) -> R<Task> {
        let starting = match &input.start {
            Some(NewTaskStart::Bool(true)) => Some(String::new()),
            Some(NewTaskStart::String(s)) => Some(s.clone()),
            _ => None,
        };
        let generate = input
            .title
            .as_deref()
            .map(js::trim)
            .unwrap_or("")
            .is_empty()
            && !input
                .description
                .as_deref()
                .map(js::trim)
                .unwrap_or("")
                .is_empty();
        if generate && let Some(titles) = &self.p.titles {
            let then = starting.map(|text| {
                let me = self.this();
                let id = task.id.clone();
                let start: huntaway_agents::titles::BoxFuture<'static, ()> = Box::pin(async move {
                    if me.is_running(&id) {
                        return;
                    }
                    if let Err(e) = me.send(&id, Outgoing::user(text)).await {
                        let first = e.first_line();
                        if let Err(e) = me.p.threads.notice(
                            &id,
                            NoticeLevel::Error,
                            "Failed to start agent",
                            Some(&first),
                        ) {
                            tracing::warn!(module = "runs", "task={id} noting a failed start: {e}");
                        }
                    }
                });
                start
            });
            titles.generate_later(&task.id, then);
            return Ok(task);
        }
        match starting {
            None => Ok(task),
            Some(text) => self.send(&task.id, Outgoing::user(text)).await,
        }
    }

    // ---- after a restart ----

    /// For Recovery: carry on the kills a restart interrupted, then adopt every run that had not exited (its open
    /// requests taken up again, followed from its saved offset, its timers re-armed), ending those that can't be
    /// followed, and the tasks marked running with no run send what is queued or need attention.
    pub async fn reattach(&self) {
        let recovery = &self.p.recovery;
        recovery.resume_marked();
        let active = match self.p.repo.active() {
            Ok(a) => a,
            Err(e) => {
                tracing::error!(module = "runs", "re-attaching runs: {e}");
                vec![]
            }
        };
        for run in active {
            match recovery.adopt(&run) {
                Ok(Some(Adopted::Resumed(now))) => {
                    // The requests it asked before that offset and still open, before its output is read again.
                    self.p.requests.resume(&now).await;
                    self.p.follower.follow(now.clone());
                    // A run started before steering, or by a build that queued its messages, takes none.
                    let steerable =
                        run.kind != RunKind::Compact && self.p.dir.folder(&run.id).accepts_input();
                    if let Ok(task) = self.load(&run.task_id)
                        && task.steerable != steerable
                    {
                        let at = huntaway_board::now();
                        let _ = self.db().tx(|tx| {
                            write(
                                tx,
                                &task,
                                TaskColumns {
                                    steerable: Some(steerable),
                                    ..Default::default()
                                },
                                &at,
                            )
                        });
                    }
                    self.p.input.rearm(&now);
                }
                Ok(Some(Adopted::GivenUp { run, .. })) => self.p.background.keep_killed(&run.id),
                Ok(None) => {}
                Err(e) => tracing::error!(module = "runs", "run={} re-attaching: {e}", run.id),
            }
        }
        let idle = self.p.repo.idle_running().unwrap_or_default();
        for id in idle {
            if let Err(e) = self.idle_running(&id).await {
                tracing::error!(
                    module = "runs",
                    "task={id} ending a run the restart interrupted: {e:?}"
                );
            }
        }
    }

    /// A task marked running with no run: its last one ended as the server stopped, before its end was written.
    async fn idle_running(&self, id: &str) -> R<()> {
        let queued = self
            .db()
            .read(|c| task_rows::queued(c, id))?
            .iter()
            .any(|q| !js::trim(&q.text).is_empty());
        if queued
            && let Ok(sent) = self.send_queued(id).await
            && (sent.running || sent.waiting)
        {
            return Ok(());
        }
        let done = self
            .locked(id, || {
                self.db().tx(|tx| -> R<Option<(Task, Task)>> {
                    let before = load_task(tx, id)?;
                    if !before.running || run_rows::has_active(tx, id)? {
                        return Ok(None);
                    }
                    notice_in(
                        &self.p.threads,
                        tx,
                        id,
                        NoticeLevel::Warning,
                        "Run interrupted by server restart",
                        None,
                    )?;
                    let mut columns = TaskColumns {
                        running: Some(false),
                        ..Default::default()
                    };
                    if before.kind == TaskKind::Task {
                        columns.status = Some(Status::NeedsAttention);
                        columns.attention_reason =
                            Some(Some("Interrupted by server restart".into()));
                    }
                    let after = write(tx, &before, columns, &now())?;
                    Ok(Some((before, after)))
                })
            })
            .await?;
        if let Some((before, after)) = done {
            self.offer(before, after, Actor::Board);
        }
        Ok(())
    }

    /// Start the agent of a task that was waiting (for its dependencies, or a usage limit's reset): what is queued,
    /// else its start, else a note to carry on. If its project has been archived since, it goes back to waiting.
    pub async fn start_waiting(&self, id: &str) -> R<()> {
        let claimed = self
            .locked(id, || {
                self.db().tx(|tx| -> R<Option<Task>> {
                    if run_rows::has_active(tx, id)? {
                        return Ok(None);
                    }
                    let Some(task) = repo::get(tx, id)? else {
                        return Ok(None);
                    };
                    if !task.waiting {
                        return Ok(None);
                    }
                    write(
                        tx,
                        &task,
                        TaskColumns {
                            waiting: Some(false),
                            limit_reset_at: Some(None),
                            ..Default::default()
                        },
                        &now(),
                    )?;
                    let why = if task.limit_reset_at.is_some() {
                        "Its usage limit has reset, so its agent is carrying on"
                    } else if task.depends_on.is_empty() {
                        "Its agent is starting"
                    } else {
                        "Nothing it depends on is left to merge, so its agent is starting"
                    };
                    self.p
                        .threads
                        .notice_in(tx, id, NoticeLevel::Info, why, None)?;
                    Ok(Some(task))
                })
            })
            .await;
        let before = match claimed {
            Ok(Some(t)) => t,
            Ok(None) => return Ok(()),
            Err(RunsError::Board(Fail::Error(RpcError::NotFound { .. }))) => return Ok(()),
            Err(e) => return Err(e),
        };
        let limit = before.limit_reset_at.is_some();
        let queued = self
            .db()
            .read(|c| task_rows::queued(c, id))?
            .iter()
            .any(|q| !js::trim(&q.text).is_empty());
        let sent = if queued {
            self.send_queued(id).await
        } else {
            let text = if before.session_id.is_none() {
                ""
            } else if limit {
                "The usage limit you ran into has reset, so carry on where you left off."
            } else {
                "The tasks this one was waiting for are merged (or no longer needed), so carry on with it."
            };
            self.send(id, Outgoing::board(text)).await
        };
        let Err(e) = sent else { return Ok(()) };
        let archived = matches!(&e, RunsError::Refused(r) if r.reason == RefusedReason::Archived);
        let done = self
            .locked(id, || {
                self.db().tx(|tx| -> R<(Task, Task)> {
                    let task = load_task(tx, id)?;
                    if archived {
                        notice_in(
                            &self.p.threads,
                            tx,
                            id,
                            NoticeLevel::Info,
                            "Its project was archived, so it waits until the project is unarchived",
                            None,
                        )?;
                        let after = write(
                            tx,
                            &task,
                            TaskColumns {
                                waiting: Some(true),
                                limit_reset_at: Some(before.limit_reset_at.clone()),
                                ..Default::default()
                            },
                            &now(),
                        )?;
                        return Ok((task, after));
                    }
                    let reason = format!("Couldn't start the agent: {}", e.first_line());
                    notice_in(&self.p.threads, tx, id, NoticeLevel::Error, &reason, None)?;
                    let after = write(
                        tx,
                        &task,
                        TaskColumns {
                            status: Some(Status::NeedsAttention),
                            attention_reason: Some(Some(reason.clone())),
                            ..Default::default()
                        },
                        &now(),
                    )?;
                    Ok((task, after))
                })
            })
            .await?;
        self.offer(done.0, done.1, Actor::Board);
        Ok(())
    }

    /// Start the waiting tasks whose dependencies are all merged (or whose usage limit has reset), in a project (every
    /// project for None) (`start_unblocked`).
    pub async fn start_unblocked(&self, project: Option<&str>) {
        if self.p.areas.no_agents {
            return;
        }
        let now_ms = chrono::Utc::now().timestamp_millis();
        let ready = match self
            .db()
            .read(|c| huntaway_board::tasks::dependencies::ready(c, project, Some(now_ms)))
        {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(
                    module = "runs",
                    "finding the waiting tasks that can start: {e:?}"
                );
                return;
            }
        };
        // One task's failure doesn't keep the others waiting.
        for id in ready {
            if let Err(e) = self.start_waiting(&id).await {
                tracing::error!(
                    module = "runs",
                    "task={id} starting a waiting task failed: {e:?}"
                );
            }
        }
    }

    /// Tasks waiting for a usage limit carry on once it resets: every 30 seconds, as long as the server runs.
    pub fn spawn_limit_resets(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(std::time::Duration::from_secs(30));
            loop {
                every.tick().await;
                me.start_unblocked(None).await;
            }
        })
    }

    /// Compacting idle Claude sessions (runs/Compaction.ts `compactIdle`): one pass, compacting each session whose last
    /// run, a prompt run, ended between [`AUTO_COMPACT_UNTIL_MINUTES`] and [`AUTO_COMPACT_AFTER_MINUTES`] ago, while its
    /// prompt cache (an hour) is still warm.
    pub async fn compact_idle(&self) {
        if self.p.areas.no_agents {
            return;
        }
        let now = chrono::Utc::now();
        let ago = |m: i64| {
            (now - chrono::Duration::minutes(m))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        };
        let ids = match self.db().read(|c| {
            run_rows::idle_sessions(
                c,
                &ago(AUTO_COMPACT_AFTER_MINUTES),
                &ago(AUTO_COMPACT_UNTIL_MINUTES),
            )
        }) {
            Ok(ids) => ids,
            Err(e) => {
                tracing::warn!(module = "runs", "finding idle sessions failed: {e}");
                return;
            }
        };
        for id in ids {
            let Ok(task) = self.load(&id) else { continue };
            // A Claude saving (Codex compacts itself; an ACP agent can't be).
            let claude = self
                .p
                .facts
                .config(&task)
                .is_none_or(|c| c.agent == huntaway_store::rows::json::Agent::Claude);
            if !claude {
                continue;
            }
            let why = format!(
                "Compacting the conversation after {AUTO_COMPACT_AFTER_MINUTES} minutes idle"
            );
            if let Err(e) = self.compact(&id, &why).await {
                tracing::warn!(
                    module = "runs",
                    "task={id} auto-compact failed: {}",
                    e.first_line()
                );
            }
        }
    }

    /// [`Runs::compact_idle`] at start, then every minute, as long as the server runs.
    pub fn spawn_compaction(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(std::time::Duration::from_secs(60));
            loop {
                every.tick().await;
                me.compact_idle().await;
            }
        })
    }
}

/// A session idle this long is compacted.
pub const AUTO_COMPACT_AFTER_MINUTES: i64 = 50;
/// Past this, the cache has expired: compacting would cost as much as it saves.
pub const AUTO_COMPACT_UNTIL_MINUTES: i64 = 60;

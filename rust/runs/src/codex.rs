//! A Codex run's output, line by line (apps/server/src/runs/codex/output.ts; docs/plan/07-agents.md, Following;
//! inventory 01, section 5 "Codex"): the adapter writes the app-server's notifications, its requests (with their
//! item), `serverRequest/resolved`, its own `huntaway/model` and `huntaway/boardTools`, and echoes of the messages the
//! model took in. A request goes to `AgentRequests` (approvals and questions to `Permissions`, the board's tools to the
//! dynamic-tools transport), a resolution cancels it there. A notification is translated with the thread's translator
//! state into thread events, written with what it tells the run (its session, turns, steers taken in, `agent_at`) **in
//! one transaction with the run's offset at the end of the line**, as a Claude line is; what follows outside the database
//! (the reply being written, rate limits, the end of a turn closing the input) comes after the commit. A turn's end
//! closes the input even if recording it failed: its line is not read again.
//!
//! An ACP agent's run (`acp.json`) is a Codex run here: its adapter writes Codex's lines ([`AgentOutput`] routes them).
//!
//! The wait its agent is in (`RunWaits`, [`crate::waits`]): its own thread's tool calls (`Working`) and a turn's end end
//! it in the line's transaction; a subagent's end is recorded on it after the commit, as the TypeScript does. The context
//! meter (`ContextMeter.onCodexUsage`, `onCompacted`, `recordTurn`) follows the commit too, in `run_hooks.rs`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use huntaway_agents::codex::lines::{CodexLine, LineProblem, decode_line};
use huntaway_agents::codex::queries::{plan_type, rate_limits};
use huntaway_agents::codex::requests::{CodexRequest, request_id};
use huntaway_agents::codex::translate::{
    CodexEffect, CodexState, LineContext, Translated, numbered, observe, state_from_items,
    translate,
};
use huntaway_board::usage::Usages;
use huntaway_platform::db::{Db, Tx};
use huntaway_protocol::contracts::SubagentStatus;
use huntaway_protocol::thread::{AnyThreadEvent, NoticeLevel, ThreadEvent};
use huntaway_store::rows::checkpoint::TurnStatus;
use huntaway_store::rows::run as run_rows;
use huntaway_store::rows::task::{self as task_rows, TaskRow};
use huntaway_threads::model::AgentWrite;
use huntaway_threads::store as thread_store;
use huntaway_threads::threads::{Error as ThreadError, Threads};
use huntaway_threads::{NewEvent, TaskChanged};
use serde_json::Value;

use crate::claude::{saved_of, saved_seq};
use crate::dir::RunDir;
use crate::output::{BoxFuture, HandleError, RunOutput};
use crate::{Run, RunColumns, RunKind, StopState};

/// What the rest of the board does with a Codex run's lines ([`crate::run_hooks::RunHooks`]). None of it by default.
pub trait CodexHooks: Send + Sync + 'static {
    /// In the line's transaction: the model took in (echoed) message `id`; if it is a steer, its user message is
    /// written and the run is in a turn again (`RunInput.steered`).
    fn steered(&self, _tx: &mut Tx<'_>, _run: &Run, _id: &str) -> Result<bool, String> {
        Ok(false)
    }

    /// After the commit that recorded a turn's end: `run` as the turn left it, for the turn's checkpoint.
    fn turn_recorded(&self, _run: Run, _status: TurnStatus) {}

    /// One of the app-server's requests on the run's output (`AgentRequests.handleCodex`).
    fn request(&self, _run: &Run, _request: &CodexRequest) {}

    /// The app-server stopped waiting for request `request_id` (`codex:<id>`): `AgentRequests.cancel`.
    fn cancel<'a>(&'a self, _run: &'a Run, _request_id: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    /// A line of `run` was recorded with `effects`; `turn_ended` when it ended a turn (also when recording it failed).
    fn after_line<'a>(
        &'a self,
        _run: &'a Run,
        _effects: &'a [CodexEffect],
        _turn_ended: bool,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}

/// Nothing more.
pub struct NoHooks;

impl CodexHooks for NoHooks {}

/// A thread's translator state, as of `seq`, for the run being followed.
#[derive(Clone)]
struct Kept {
    run: String,
    state: CodexState,
    seq: i64,
}

/// What a line leaves to do after its transaction commits.
struct After {
    kept: Kept,
    effects: Vec<CodexEffect>,
    turn_ended: bool,
}

#[derive(Debug)]
struct Failed(String);

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Failed {}

impl From<rusqlite::Error> for Failed {
    fn from(e: rusqlite::Error) -> Self {
        Failed(e.to_string())
    }
}

impl From<huntaway_store::Error> for Failed {
    fn from(e: huntaway_store::Error) -> Self {
        Failed(e.to_string())
    }
}

impl From<ThreadError> for Failed {
    fn from(e: ThreadError) -> Self {
        Failed(e.to_string())
    }
}

/// The Codex driver's line handler (`makeCodexOutput`).
pub struct CodexOutput {
    db: Arc<Db>,
    threads: Arc<Threads>,
    tasks: Arc<dyn TaskChanged>,
    hooks: Arc<dyn CodexHooks>,
    usage: Option<Arc<Usages>>,
    kept: Mutex<HashMap<String, Kept>>,
}

impl CodexOutput {
    pub fn new(
        db: Arc<Db>,
        threads: Arc<Threads>,
        tasks: Arc<dyn TaskChanged>,
        hooks: Arc<dyn CodexHooks>,
        usage: Option<Arc<Usages>>,
    ) -> CodexOutput {
        CodexOutput {
            db,
            threads,
            tasks,
            hooks,
            usage,
            kept: Mutex::default(),
        }
    }

    /// The thread's state as stored, for a run followed afresh.
    fn rebuild(&self, tx: &Tx<'_>, run: &Run) -> Result<Kept, Failed> {
        let stored = Threads::stored_in(tx, &run.task_id)?;
        let state = if stored.entries.is_empty() {
            CodexState::default()
        } else {
            let items: Vec<_> = stored.entries.into_iter().map(|e| e.item).collect();
            state_from_items(&items)
        };
        Ok(Kept {
            run: run.id.clone(),
            state,
            seq: stored.seq,
        })
    }

    /// The state for `run`'s line, with what others wrote to the thread since taken in. In the line's transaction.
    fn current(&self, tx: &Tx<'_>, run: &Run) -> Result<Kept, Failed> {
        let had = self
            .kept
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&run.task_id)
            .filter(|k| k.run == run.id)
            .cloned();
        let base = match had {
            Some(k) => k,
            None => self.rebuild(tx, run)?,
        };
        let seq = thread_store::seq(tx, &run.task_id)?;
        if seq == base.seq {
            return Ok(base);
        }
        let Some(since) = thread_store::events_after(tx, &run.task_id, base.seq)? else {
            // The log no longer reaches back that far: what is stored is the truth.
            return self.rebuild(tx, run);
        };
        let seen: Vec<NewEvent> = since
            .iter()
            .filter_map(|e| match e {
                AnyThreadEvent::Known(ThreadEvent::Delta(_)) | AnyThreadEvent::Unknown(_) => None,
                AnyThreadEvent::Known(e) => saved_of(e).map(|s| NewEvent::of(&s)),
            })
            .collect();
        Ok(Kept {
            state: observe(&base.state, &seen),
            seq,
            ..base
        })
    }

    /// The task's columns a line changed, written and published.
    fn write_task(
        &self,
        tx: &mut Tx<'_>,
        task: &str,
        change: impl FnOnce(&mut TaskRow),
    ) -> Result<(), Failed> {
        let Some(mut row) = task_rows::get(tx, task)? else {
            return Ok(());
        };
        change(&mut row);
        row.updated_at = thread_store::now();
        task_rows::update(tx, &row)?;
        self.tasks.changed(tx, task)?;
        Ok(())
    }

    /// What a line tells the run, in its transaction, given its row as the line found it: the `agent_at` to save with
    /// the offset, and whether it ended a turn.
    fn apply(
        &self,
        tx: &mut Tx<'_>,
        run: &Run,
        effects: &[CodexEffect],
        now: &Run,
    ) -> Result<(Option<String>, bool), Failed> {
        let mut agent_at = None;
        let mut turn_ended = false;
        for effect in effects {
            match effect {
                CodexEffect::SessionStarted { session_id } => {
                    // The run that started the thread, which says where it's kept.
                    let task = task_rows::get(tx, &run.task_id)?;
                    if task.is_some_and(|t| t.session_id.as_deref() != Some(session_id)) {
                        let s = session_id.clone();
                        self.write_task(tx, &run.task_id, |t| t.session_id = Some(s))?;
                    }
                    run_rows::update(
                        tx,
                        &run.id,
                        &RunColumns {
                            session_id: Some(Some(session_id.clone())),
                            ..RunColumns::default()
                        },
                    )?;
                }
                // Where a rewind to before this turn takes the thread back to.
                CodexEffect::TurnStarted { turn_id } => agent_at = Some(turn_id.clone()),
                CodexEffect::TurnEnded { error, .. } => {
                    // A checkpoint of what the turn left, taken once this commits.
                    let at_end = run_rows::get(tx, &run.id)?.unwrap_or_else(|| now.clone());
                    let status = if now.stop == StopState::Requested {
                        TurnStatus::Stopped
                    } else if error.is_some() {
                        TurnStatus::Failed
                    } else {
                        TurnStatus::Done
                    };
                    let hooks = self.hooks.clone();
                    tx.after_commit(move || hooks.turn_recorded(at_end, status));
                    // The turn a stop interrupted: from here, a message it takes in starts a new one.
                    run_rows::update(
                        tx,
                        &run.id,
                        &RunColumns {
                            write_no: Some(None),
                            stop: (now.stop == StopState::Requested)
                                .then_some(StopState::Interrupted),
                            saw_result: Some(true),
                            between_turns: Some(true),
                            result_error: Some(error.clone()),
                            ..RunColumns::default()
                        },
                    )?;
                    // A turn that ended isn't waiting any more, even if the agent gave up on the call.
                    self.wait_over(tx, run)?;
                    turn_ended = true;
                }
                // A tool call of its own thread means it's working again.
                CodexEffect::Working => self.wait_over(tx, run)?,
                CodexEffect::Echoed { uuid } => {
                    self.hooks.steered(tx, run, uuid).map_err(Failed)?;
                }
                CodexEffect::Notice { text, detail } => {
                    match self.threads.notice_in(
                        tx,
                        &run.task_id,
                        NoticeLevel::Warning,
                        text,
                        detail.as_deref(),
                    ) {
                        Ok(_) | Err(ThreadError::TaskNotFound(_)) => {}
                        Err(e) => return Err(e.into()),
                    }
                }
                CodexEffect::BoardToolsRefused => {
                    // Its session's later runs have the board's MCP server too.
                    run_rows::update(
                        tx,
                        &run.id,
                        &RunColumns {
                            board_tools: Some(false),
                            ..RunColumns::default()
                        },
                    )?;
                }
                // The rest follows the commit.
                CodexEffect::PreviewReset
                | CodexEffect::PreviewText { .. }
                | CodexEffect::SubagentEnded { .. }
                | CodexEffect::RateLimits { .. }
                | CodexEffect::TokenUsage { .. }
                | CodexEffect::Compacted { .. }
                | CodexEffect::ToolDone => {}
            }
        }
        Ok((agent_at, turn_ended))
    }

    /// What a notification writes, in its transaction: its events, what it tells the run, and the offset after it.
    /// None for a run that has ended (or is gone with its task), which is not written to.
    fn record_in(
        &self,
        tx: &mut Tx<'_>,
        run: &Run,
        line: &CodexLine,
        end: i64,
    ) -> Result<Option<After>, Failed> {
        let Some(now) = run_rows::get(tx, &run.id)?.filter(|r| r.is_live()) else {
            run_rows::save_offset(tx, &run.id, end, None)?;
            return Ok(None);
        };
        let before = self.current(tx, run)?;
        let task = task_rows::get(tx, &run.task_id)?;
        let ctx = |write_no| LineContext {
            session: task.as_ref().and_then(|t| t.session_id.clone()),
            compact: run.kind == RunKind::Compact,
            at: thread_store::now(),
            write_no,
            stopping: now.stop == StopState::Requested,
            saw_result: now.saw_result,
        };
        let mut seq = before.seq;
        let made: Translated = if numbered(line) {
            let mut translated = None;
            // The run's row is there, so its task is.
            let (_, saved) = self.threads.write_from_run(tx, &run.task_id, |n| {
                let t = translate(&before.state, line, &ctx(n));
                let write = AgentWrite {
                    events: t.events.clone(),
                    metas: t.metas.clone(),
                };
                translated = Some(t);
                write
            })?;
            if let Some(last) = saved.last() {
                seq = saved_seq(last);
            }
            translated
                .ok_or_else(|| Failed(format!("run={} the line was not translated", run.id)))?
        } else {
            let t = translate(&before.state, line, &ctx(0));
            if !t.events.is_empty() {
                let saved = self
                    .threads
                    .append_from_run(tx, &run.task_id, t.events.clone(), t.metas.clone())
                    .unwrap_or_default();
                if let Some(last) = saved.last() {
                    seq = saved_seq(last);
                }
            }
            t
        };
        for w in &made.warnings {
            tracing::warn!(module = "runs", "run={} {}: {}", run.id, w.code, w.text);
        }
        let (agent_at, turn_ended) = self.apply(tx, run, &made.effects, &now)?;
        let columns = agent_at.map(|a| RunColumns {
            agent_at: Some(Some(a)),
            ..RunColumns::default()
        });
        run_rows::save_offset(tx, &run.id, end, columns.as_ref())?;
        Ok(Some(After {
            kept: Kept {
                run: run.id.clone(),
                state: made.state,
                seq,
            },
            effects: made.effects,
            turn_ended,
        }))
    }

    /// The config the run's task runs on, if it has one.
    fn config_of(&self, run: &Run) -> Option<String> {
        self.db
            .read(|c| task_rows::get(c, &run.task_id))
            .ok()
            .flatten()
            .and_then(|t| t.claude_config_id)
    }

    /// The run's wait is over (`RunWaits.over`), in the line's transaction.
    fn wait_over(&self, tx: &mut Tx<'_>, run: &Run) -> Result<(), Failed> {
        if crate::waits::over(tx, &run.task_id, &run.id)? {
            self.tasks.changed(tx, &run.task_id)?;
        }
        Ok(())
    }

    /// A subagent (its Agent call `id`) ended: recorded on the run's wait, the first only (`RunWaits.subagentEnded`).
    fn subagent_ended(&self, run: &Run, id: &str, status: &str, summary: Option<&str>) {
        let written = self.db.tx(|tx| -> Result<(), Failed> {
            if crate::waits::subagent_finished(tx, run, Some(id), None, summary, status)? {
                self.tasks.changed(tx, &run.task_id)?;
            }
            Ok(())
        });
        if let Err(e) = written {
            tracing::warn!(
                module = "runs",
                "run={} a subagent's end for its wait: {e}",
                run.id
            );
        }
    }

    /// What follows the line's commit.
    fn follow(&self, run: &Run, after: &After) {
        self.kept
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(run.task_id.clone(), after.kept.clone());
        for effect in &after.effects {
            match effect {
                CodexEffect::PreviewReset => self.threads.end_preview(&run.task_id),
                CodexEffect::PreviewText { text } => {
                    if let Err(e) = self.threads.preview(&run.task_id, text) {
                        tracing::warn!(module = "runs", "run={} previewing its reply: {e}", run.id);
                    }
                }
                CodexEffect::RateLimits { rate_limits: rl } => {
                    if let (Some(usage), Some(config)) = (&self.usage, self.config_of(run)) {
                        usage.set_limits(&config, &rate_limits(rl), plan_type(rl));
                    }
                }
                CodexEffect::SubagentEnded {
                    id,
                    status,
                    summary,
                } => {
                    let status = match status {
                        SubagentStatus::Completed => Some("completed"),
                        SubagentStatus::Failed => Some("failed"),
                        SubagentStatus::Stopped => Some("stopped"),
                        SubagentStatus::Running => None,
                    };
                    if let Some(status) = status {
                        self.subagent_ended(run, id, status, summary.as_deref());
                    }
                }
                // Refused for the account's usage limit: the config is out until it resets, which the run's end reads.
                CodexEffect::TurnEnded {
                    usage_limit: true, ..
                } => {
                    if let (Some(usage), Some(config)) = (&self.usage, self.config_of(run)) {
                        usage.codex_refused(&config);
                        if let Some(until) = usage.out_until(&config) {
                            let written = self.db.tx(|tx| {
                                self.write_task(tx, &run.task_id, |t| {
                                    t.limit_reset_at = Some(until)
                                })
                            });
                            if let Err(e) = written {
                                tracing::warn!(
                                    module = "runs",
                                    "run={} keeping the usage limit's reset: {e}",
                                    run.id
                                );
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// One line, in a transaction of its own: a problem with it is logged, and its offset saved either way.
    async fn one(&self, run: &Run, raw: &str, end: u64) -> Result<(), HandleError> {
        let end = i64::try_from(end).unwrap_or(i64::MAX);
        let line = match decode_line(raw) {
            Ok(l) => l,
            Err(problem) => {
                if !matches!(problem, LineProblem::Ignored { .. }) {
                    tracing::warn!(
                        module = "runs",
                        "run={} skipping a line of its output: {}",
                        run.id,
                        problem_text(&problem)
                    );
                }
                self.db
                    .tx(|tx| run_rows::save_offset(tx, &run.id, end, None))?;
                return Ok(());
            }
        };
        match &line {
            CodexLine::Request(request) => {
                // Read again after a restart, it finds the same call (`stdio:<run>:codex:<id>`).
                self.db
                    .tx(|tx| run_rows::save_offset(tx, &run.id, end, None))?;
                self.hooks.request(run, request);
                return Ok(());
            }
            CodexLine::Resolved { request_id: id } => {
                // The app-server no longer wants it answered.
                self.db
                    .tx(|tx| run_rows::save_offset(tx, &run.id, end, None))?;
                if let Some(id) = id {
                    self.hooks.cancel(run, &request_id(id)).await;
                }
                return Ok(());
            }
            // For the board's count of the tokens each model used, which reads `out.jsonl` itself.
            CodexLine::Model { .. } => {
                self.db
                    .tx(|tx| run_rows::save_offset(tx, &run.id, end, None))?;
                return Ok(());
            }
            CodexLine::Notification { .. }
            | CodexLine::Echo { .. }
            | CodexLine::BoardTools { .. } => {}
        }
        match self.db.tx(|tx| self.record_in(tx, run, &line, end)) {
            Ok(Some(after)) => {
                self.follow(run, &after);
                self.hooks
                    .after_line(run, &after.effects, after.turn_ended)
                    .await;
            }
            Ok(None) => {}
            Err(e) => {
                // Recording it failed: a turn's end still closes the input (the line isn't read again), and the
                // state from before the line stays.
                if matches!(&line, CodexLine::Notification { method, .. } if method == "turn/completed" || method == "thread/compacted")
                {
                    self.hooks.after_line(run, &[], true).await;
                }
                tracing::error!(
                    module = "runs",
                    "run={} handling a line of output failed: {e}",
                    run.id
                );
                self.db
                    .tx(|tx| run_rows::save_offset(tx, &run.id, end, None))?;
            }
        }
        Ok(())
    }
}

/// A skipped line's reason as the TypeScript logs it: its tag, and its method as JSON.
fn problem_text(p: &LineProblem) -> String {
    match p {
        LineProblem::NotJson => "NotJson".into(),
        LineProblem::Unknown { method } => format!("Unknown {}", Value::String(method.clone())),
        LineProblem::Malformed { method, .. } => {
            format!("Malformed {}", Value::String(method.clone()))
        }
        LineProblem::Ignored { method } => format!("Ignored {}", Value::String(method.clone())),
    }
}

impl RunOutput for CodexOutput {
    fn handle<'a>(
        &'a self,
        run: &'a Run,
        line: &'a str,
        end: u64,
    ) -> BoxFuture<'a, Result<(), HandleError>> {
        crate::output::on_stack_for_line(
            line,
            Box::pin(async move { self.one(run, line, end).await }),
        )
    }

    fn released(&self, run: &Run) {
        let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        if kept.get(&run.task_id).is_some_and(|k| k.run == run.id) {
            kept.remove(&run.task_id);
        }
    }
}

/// The follower's line handler for every agent (`CodexOutput` over `ClaudeOutput`): a Codex run's lines (its folder
/// has `codex.json`) and an ACP agent's (`acp.json`, whose adapter writes Codex's lines) go to the Codex handler, the
/// others to the Claude one.
pub struct AgentOutput {
    claude: Arc<dyn RunOutput>,
    codex: Arc<CodexOutput>,
    dir: Arc<RunDir>,
    /// Whether each run being followed writes Codex's lines, read from its folder once.
    codex_runs: Mutex<HashMap<String, bool>>,
}

impl AgentOutput {
    pub fn new(
        claude: Arc<dyn RunOutput>,
        codex: Arc<CodexOutput>,
        dir: Arc<RunDir>,
    ) -> AgentOutput {
        AgentOutput {
            claude,
            codex,
            dir,
            codex_runs: Mutex::default(),
        }
    }

    fn is_codex(&self, run: &Run) -> bool {
        let mut known = self.codex_runs.lock().unwrap_or_else(|e| e.into_inner());
        *known.entry(run.id.clone()).or_insert_with(|| {
            let folder = self.dir.folder(&run.id);
            folder.is_codex() || folder.is_acp()
        })
    }
}

impl RunOutput for AgentOutput {
    fn handle<'a>(
        &'a self,
        run: &'a Run,
        line: &'a str,
        end: u64,
    ) -> BoxFuture<'a, Result<(), HandleError>> {
        if self.is_codex(run) {
            self.codex.handle(run, line, end)
        } else {
            self.claude.handle(run, line, end)
        }
    }

    fn handle_chunk<'a>(
        &'a self,
        run: &'a Run,
        lines: &'a [(String, u64)],
    ) -> Option<BoxFuture<'a, Result<(), HandleError>>> {
        if self.is_codex(run) {
            None
        } else {
            self.claude.handle_chunk(run, lines)
        }
    }

    fn released(&self, run: &Run) {
        self.codex_runs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&run.id);
        self.codex.released(run);
        self.claude.released(run);
    }
}

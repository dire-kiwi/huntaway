//! A Claude run's output, line by line (apps/server/src/runs/claude/output.ts; docs/plan/07-agents.md, Following;
//! inventory 01, sections 5 and 9): each line is decoded (`decode_line`; a problem is logged and skipped), translated
//! with the thread's translator state into thread events (`translate`), and written with what it tells the run (its
//! session, cost, turns, `agent_at`) **in one transaction with the run's offset at the end of the line**, so a line
//! read again after a crash adds nothing twice. What follows outside the database comes after the commit: the reply
//! being written (never stored), the `awaited` file, and [`ClaudeHooks::after_line`] (the agent's requests, the end of
//! a turn closing the input, the turn hooks).
//!
//! The translator's state is kept per thread while a run of it is followed, with the thread's `seq` it has seen; what
//! others wrote to the thread meanwhile (the board's messages, prompts) is taken in from the thread's log before each
//! line (`observe`), and a run followed afresh (a new run, a restart) rebuilds it from the stored items.
//!
//! Steers taken in are written in the line's transaction ([`ClaudeHooks::steered`]); a turn's end takes its checkpoint
//! after the commit ([`ClaudeHooks::turn_recorded`]). Background work, the context meter and rate limits follow the commit
//! too, through [`ClaudeHooks::after_line`] (`run_hooks.rs`). The tools a run had at `init` are recorded in its line's
//! transaction, and the output styles it lists after it ([`ClaudeOutput::set_agent_tools`]). Not here: several lines to a
//! transaction (`handleChunk`): each line is a transaction of its own, as the TypeScript's fallback is.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use huntaway_agents::claude::TranslatorState;
use huntaway_agents::claude::lines::{ClaudeLine, LineProblem, ResultLine, decode_line};
use huntaway_agents::claude::translate::{
    FallbackReason, LineContext, LineEffect, RunFacts, Translated, TurnFacts, is_foreign_result,
    observe, state_from_items, translate, turn_cost,
};
use huntaway_agents::json::flat;
use huntaway_platform::db::{Db, Tx};
use huntaway_protocol::thread::{AnyThreadEvent, NoticeLevel, ThreadEvent};
use huntaway_store::rows::checkpoint::TurnStatus;
use huntaway_store::rows::json::{FallbackReason as StoredReason, ModelFallback, TaskKind};
use huntaway_store::rows::run as run_rows;
use huntaway_store::rows::task::{self as task_rows, TaskRow};
use huntaway_threads::model::{AgentWrite, ItemMetas, legacy_id};
use huntaway_threads::store as thread_store;
use huntaway_threads::threads::{Error as ThreadError, Threads};
use huntaway_threads::{NewEvent, TaskChanged};
use serde_json::Value;

use crate::dir::RunDir;
use crate::output::{BoxFuture, HandleError, RunOutput};
use crate::{Run, RunColumns, RunKind, StopState};

/// What the rest of the board does with a line (R3.4's run input, the agent's requests, the checkpoints and turn
/// hooks: [`crate::run_hooks::RunHooks`]). None of it by default.
pub trait ClaudeHooks: Send + Sync + 'static {
    /// In the line's transaction: the agent took in (echoed) message `id`; if it is a steer, its user message is
    /// written and the run is in a turn again (`RunInput.steered`). Whether it was one.
    fn steered(&self, _tx: &mut Tx<'_>, _run: &Run, _id: &str) -> Result<bool, String> {
        Ok(false)
    }

    /// After the commit that recorded a turn's end: `run` as the turn left it (its `write_no`, `agent_at`), for the
    /// turn's checkpoint (`Checkpoints.afterTurn`).
    fn turn_recorded(&self, _run: Run, _status: TurnStatus) {}

    /// `line` of `run` was recorded, with what it did ([`LineDone`]; a turn's end also when recording it failed: its
    /// line is not read again, and an input left open would keep the agent waiting for good).
    fn after_line<'a>(
        &'a self,
        _run: &'a Run,
        _line: &'a ClaudeLine,
        _done: &'a LineDone<'a>,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}

/// What a recorded line did, for [`ClaudeHooks::after_line`].
pub struct LineDone<'a> {
    pub effects: &'a [LineEffect],
    /// It ended a turn.
    pub turn_ended: bool,
    /// It started a turn of the agent's own (the run was between turns).
    pub turn_started: bool,
    /// What the turn it ended cost, as the run's share of its session's (`RunRepo.addCost`'s answer); 0 for none.
    pub cost: f64,
    /// It was recorded (false when recording it failed: only the turn's end follows then).
    pub recorded: bool,
}

/// Nothing more.
pub struct NoHooks;

impl ClaudeHooks for NoHooks {}

/// A thread's translator state, as of `seq`, for the run being followed; and the prompt whose echo the run waits for.
#[derive(Clone)]
struct Kept {
    run: String,
    state: TranslatorState,
    seq: i64,
    awaited: Option<String>,
}

/// What `apply` found a line did to the run.
struct Applied {
    ended: bool,
    started: bool,
    agent_at: Option<String>,
    fallback: Option<Option<String>>,
}

/// What a line leaves to do after its transaction commits.
struct After {
    kept: Kept,
    /// The prompt the run waited for before the line.
    awaited_before: Option<String>,
    effects: Vec<LineEffect>,
    turn_ended: bool,
    turn_started: bool,
    cost: f64,
    /// The model the task's session fell back to, as the line left it (HE-59), if it changed it.
    fallback: Option<Option<String>>,
}

/// How Claude Code's error for a session started in Code Mode that this run can't have starts (HE-107).
const CODE_MODE_RESUME_REFUSED: &str =
    "Failed to resume session: This session was started in Code Mode";

/// The lines whose items take the board's write number (`legacy:<n>…` ids): the others make no items.
fn numbered(line: &ClaudeLine) -> bool {
    matches!(
        line,
        ClaudeLine::Assistant(_)
            | ClaudeLine::User(_)
            | ClaudeLine::Result(_)
            | ClaudeLine::CompactBoundary(_)
            | ClaudeLine::Task(_)
            | ClaudeLine::ModelFallback(_)
            | ClaudeLine::Notification(_)
    )
}

/// Whether the line says Claude Code took in the message `id`: its echo, or a frame naming it (`user_message_uuids`).
fn echoes(line: &ClaudeLine, raw: &str, id: &str) -> bool {
    if let ClaudeLine::User(u) = line
        && flat(&u.is_replay) == Some(&true)
        && u.uuid.as_deref() == Some(id)
    {
        return true;
    }
    // A line that names it has it in its text: the others aren't parsed again.
    if !raw.contains(id) {
        return false;
    }
    let Ok(v) = huntaway_store::json_text::from_str::<Value>(raw) else {
        return false;
    };
    v.get("user_message_uuids")
        .and_then(Value::as_array)
        .is_some_and(|u| u.iter().any(|x| x.as_str() == Some(id)))
}

/// Whether Claude Code's result ends a conversation this run started that the model never answered (`never_answered`):
/// it failed before reaching the API, with nothing spent.
fn never_answered(line: &ResultLine) -> bool {
    flat(&line.is_error) == Some(&true)
        && line.session_id.is_some()
        && flat(&line.duration_api_ms) == Some(&0.0)
        && flat(&line.total_cost_usd).copied().unwrap_or(0.0) == 0.0
}

/// The result says Claude Code refused to resume the session: it started in Code Mode, which this run can't have.
pub fn code_mode_resume_refused(line: &ResultLine) -> bool {
    line.errors
        .as_ref()
        .and_then(Value::as_array)
        .is_some_and(|e| {
            e.iter().any(|x| {
                x.as_str()
                    .is_some_and(|s| s.starts_with(CODE_MODE_RESUME_REFUSED))
            })
        })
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

/// The Claude driver's line handler (`ClaudeOutput`, the `RunOutput` of a Claude run).
pub struct ClaudeOutput {
    db: Arc<Db>,
    dir: Arc<RunDir>,
    threads: Arc<Threads>,
    tasks: Arc<dyn TaskChanged>,
    hooks: Arc<dyn ClaudeHooks>,
    /// Changed one key at a time (a line's run is the only writer of its task's entry), and emptied of a run's entry
    /// when the follower lets the run go (`released`).
    kept: Mutex<HashMap<String, Kept>>,
    /// HE-59: the model each followed task's session fell back to, None for none: read once, then kept as this handler
    /// commits.
    fallbacks: Mutex<HashMap<String, Option<String>>>,
    /// R7.2: what a run's `init` lists and the output styles its `initialize` answer has go to the agent tools.
    agent_tools: std::sync::OnceLock<Arc<huntaway_agents::agent_tools::AgentTools>>,
}

impl ClaudeOutput {
    /// Gives the output the agent tools (once), which record what each run had.
    pub fn set_agent_tools(&self, tools: Arc<huntaway_agents::agent_tools::AgentTools>) {
        let _ = self.agent_tools.set(tools);
    }

    pub fn new(
        db: Arc<Db>,
        dir: Arc<RunDir>,
        threads: Arc<Threads>,
        tasks: Arc<dyn TaskChanged>,
        hooks: Arc<dyn ClaudeHooks>,
    ) -> ClaudeOutput {
        ClaudeOutput {
            db,
            dir,
            threads,
            tasks,
            hooks,
            kept: Mutex::default(),
            fallbacks: Mutex::default(),
            agent_tools: std::sync::OnceLock::new(),
        }
    }

    /// The thread's state as stored, for a run followed afresh.
    fn rebuild(&self, tx: &Tx<'_>, run: &Run) -> Result<Kept, Failed> {
        let stored = Threads::stored_in(tx, &run.task_id)?;
        let state = if stored.entries.is_empty() && stored.requests.is_empty() {
            TranslatorState::default()
        } else {
            let metas: HashMap<String, huntaway_threads::model::ItemMeta> = stored
                .entries
                .iter()
                .map(|e| (e.item.id().to_owned(), e.meta.clone()))
                .collect();
            let items: Vec<_> = stored.entries.into_iter().map(|e| e.item).collect();
            state_from_items(&items, &stored.requests, |id| metas.get(id).cloned())
        };
        Ok(Kept {
            run: run.id.clone(),
            state,
            seq: stored.seq,
            awaited: self.dir.folder(&run.id).awaited(),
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
            let fresh = self.rebuild(tx, run)?;
            return Ok(Kept {
                awaited: base.awaited,
                ..fresh
            });
        };
        let seen: Vec<NewEvent> = since
            .iter()
            .filter_map(|e| match e {
                AnyThreadEvent::Known(ThreadEvent::Delta(_)) | AnyThreadEvent::Unknown(_) => None,
                AnyThreadEvent::Known(e) => saved_of(e).map(|s| NewEvent::of(&s)),
            })
            .collect();
        Ok(Kept {
            state: observe(&base.state, &seen, &ItemMetas::new()),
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

    /// A turn's end, recorded (the old `claude_result` and `record_turn_end`, but for closing the input).
    fn record_turn(
        &self,
        tx: &mut Tx<'_>,
        run: &Run,
        line: &ResultLine,
        error: Option<String>,
        cost: f64,
        stop: StopState,
    ) -> Result<(), Failed> {
        let Some(task) = task_rows::get(tx, &run.task_id)? else {
            return Ok(());
        };
        // Only a task's (its next run starts again from its description), not after a stop (it keeps its session to
        // resume), only the session's first run, and not after an earlier turn of this run that cost something.
        let mut dud = false;
        if never_answered(line)
            && task.kind == TaskKind::Task
            && stop == StopState::None
            && let Some(session) = &line.session_id
        {
            let first = run_rows::session_start(tx, &run.task_id, session)?.map(|s| s.id);
            let row = run_rows::get(tx, &run.id)?;
            dud = first.as_deref() == Some(run.id.as_str())
                && row.is_some_and(|r| r.cost_usd - cost == 0.0);
        }
        if dud {
            tracing::info!(
                module = "runs",
                "task={} run={} session {} was never answered, so the next run starts a new one",
                run.task_id,
                run.id,
                line.session_id.as_deref().unwrap_or("?")
            );
        }
        // HE-107: a Code Mode conversation Claude Code won't resume can't go on: the next message starts a new one.
        let refused = code_mode_resume_refused(line);
        if refused {
            tracing::warn!(
                module = "runs",
                "task={} run={} Claude Code refused to resume Code Mode session {}",
                run.task_id,
                run.id,
                task.session_id.as_deref().unwrap_or("?")
            );
            let at = thread_store::now();
            self.threads.write_from_run(tx, &run.task_id, |n| AgentWrite {
                events: vec![NewEvent::added(huntaway_protocol::thread::Item::Notice(
                    huntaway_protocol::thread::Notice {
                        id: legacy_id(n),
                        parent_id: None,
                        created_at: Some(at),
                        metadata: None,
                        r#type: Default::default(),
                        level: NoticeLevel::Warning,
                        text: "This conversation was started in Claude Code's Code Mode, which this run can't have, so it can't go on. Send your message again to start a new conversation.".into(),
                        code: None,
                        detail: None,
                    },
                ))],
                metas: ItemMetas::new(),
            })?;
        }
        let session = if dud || refused {
            None
        } else {
            line.session_id.clone().or(task.session_id.clone())
        };
        let total = task.cost_usd + cost;
        self.write_task(tx, &run.task_id, |t| {
            t.cost_usd = total;
            t.session_id = session;
        })?;
        // 4.3: a checkpoint of what the turn left, taken in the background once this commits, with the message the
        // turn started with.
        let ended = run_rows::get(tx, &run.id)?.unwrap_or_else(|| run.clone());
        let status = if stop == StopState::Requested {
            TurnStatus::Stopped
        } else if error.is_some() {
            TurnStatus::Failed
        } else {
            TurnStatus::Done
        };
        let hooks = self.hooks.clone();
        tx.after_commit(move || hooks.turn_recorded(ended, status));
        // The turn a stop interrupted: from here, a message it takes in starts a new one.
        run_rows::update(
            tx,
            &run.id,
            &RunColumns {
                stop: (stop == StopState::Requested).then_some(StopState::Interrupted),
                saw_result: Some(true),
                between_turns: Some(true),
                result_error: Some(error),
                write_no: Some(None),
                ..RunColumns::default()
            },
        )?;
        Ok(())
    }

    /// What a line tells the run, in its transaction, given its row as the line found it: whether it ended a turn, the
    /// `agent_at` to save with the offset, and the fallback it left.
    fn apply(
        &self,
        tx: &mut Tx<'_>,
        run: &Run,
        line: &ClaudeLine,
        effects: &[LineEffect],
        cost: f64,
        now: &Run,
    ) -> Result<Applied, Failed> {
        let mut ended = false;
        let mut started = false;
        // The follower is the only writer of `between_turns`: what the line itself does to it is all that changes it.
        let mut between = now.between_turns;
        let mut agent_at = None;
        let mut fallback = None;
        for effect in effects {
            match effect {
                LineEffect::SessionStarted {
                    session_id,
                    code_mode,
                } => {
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
                            code_mode: Some(*code_mode),
                            ..RunColumns::default()
                        },
                    )?;
                }
                LineEffect::TurnStarted { from } => {
                    // A turn starting, unless it's the one a message sent to the agent starts (it's echoed then).
                    if !between {
                        continue;
                    }
                    let steered = task_rows::steers(tx, &run.task_id)?
                        .iter()
                        .any(|s| s.run_id == run.id);
                    if !matches!(from, huntaway_agents::claude::translate::TurnFrom::Init)
                        || !steered
                    {
                        started = run_rows::start_turn(tx, &run.id)?;
                        between = false;
                    }
                }
                LineEffect::TurnEnded { error, .. } => {
                    if let ClaudeLine::Result(r) = line {
                        self.record_turn(tx, run, r, error.clone(), cost, now.stop)?;
                        between = true;
                    }
                    ended = true;
                }
                LineEffect::AgentAt { uuid } => agent_at = Some(uuid.clone()),
                LineEffect::ModelFallback { from, to, reason } => {
                    // HE-59: the task shows the model answering instead until the session is back on another.
                    let fell = ModelFallback {
                        from: from.clone(),
                        to: to.clone(),
                        reason: match reason {
                            FallbackReason::Refusal => StoredReason::Refusal,
                            FallbackReason::Error => StoredReason::Error,
                        },
                        at: thread_store::now(),
                        extra: Default::default(),
                    };
                    self.write_task(tx, &run.task_id, |t| t.model_fallback = Some(fell))?;
                    fallback = Some(Some(to.clone()));
                }
                LineEffect::ModelAnswered { model } => {
                    let known = match &fallback {
                        Some(f) => Some(f.clone()),
                        None => self
                            .fallbacks
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get(&run.task_id)
                            .cloned(),
                    };
                    let to = match known {
                        Some(to) => to,
                        None => {
                            let to = task_rows::get(tx, &run.task_id)?
                                .and_then(|t| t.model_fallback)
                                .map(|f| f.to);
                            self.fallbacks
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(run.task_id.clone(), to.clone());
                            to
                        }
                    };
                    if to.as_deref().is_some_and(|to| to != model) {
                        self.write_task(tx, &run.task_id, |t| t.model_fallback = None)?;
                        fallback = Some(None);
                    }
                }
                LineEffect::Echoed { uuid, .. } => {
                    // A background task's notification taken in is R3.7's (`BackgroundWork.tookIn`).
                    if let Some(uuid) = uuid
                        && self.hooks.steered(tx, run, uuid).map_err(Failed)?
                    {
                        between = false;
                    }
                }
                // Rate limits and compactions are R3.6's; the reply being written follows the commit.
                LineEffect::PreviewReset
                | LineEffect::PreviewText { .. }
                | LineEffect::RateLimit { .. }
                | LineEffect::Compacted { .. } => {}
            }
        }
        Ok(Applied {
            ended,
            started,
            agent_at,
            fallback,
        })
    }

    /// What a line writes, in its transaction: its events, what it tells the run, and the offset after it. None for a
    /// run that has ended (or is gone with its task), which is not written to.
    fn record_in(
        &self,
        tx: &mut Tx<'_>,
        run: &Run,
        line: &ClaudeLine,
        raw: &str,
        end: i64,
    ) -> Result<Option<After>, Failed> {
        let Some(now) = run_rows::get(tx, &run.id)?.filter(|r| r.is_live()) else {
            run_rows::save_offset(tx, &run.id, end, None)?;
            return Ok(None);
        };
        let before = self.current(tx, run)?;
        // Claude Code has taken in the run's prompt: from here, its results end the run's turns.
        let awaited = match &before.awaited {
            Some(id) if echoes(line, raw, id) => None,
            other => other.clone(),
        };
        if let ClaudeLine::Result(r) = line
            && is_foreign_result(
                r,
                RunFacts {
                    saw_result: now.saw_result,
                    awaiting: awaited.is_some(),
                },
            )
        {
            tracing::info!(
                module = "runs",
                "run={} a result of another turn than its prompt's, before it took the prompt in",
                run.id
            );
            run_rows::save_offset(tx, &run.id, end, None)?;
            return Ok(Some(After {
                awaited_before: before.awaited.clone(),
                kept: Kept { awaited, ..before },
                effects: vec![],
                turn_ended: false,
                turn_started: false,
                cost: 0.0,
                fallback: None,
            }));
        }
        let at = thread_store::now();
        // A running total for the session, which goes on over its turns and the runs that resume it.
        let cost = match line {
            ClaudeLine::Result(r) => match turn_cost(r) {
                Some(t) => {
                    run_rows::add_cost(tx, &run.id, t.session.as_deref(), t.total, t.counted)?
                }
                None => 0.0,
            },
            _ => 0.0,
        };
        let turn = TurnFacts {
            cost,
            stopping: now.stop == StopState::Requested,
            compact: run.kind == RunKind::Compact,
        };
        let context = |write_no| LineContext {
            write_no,
            at: at.clone(),
            turn: Some(turn),
        };
        let mut seq = before.seq;
        let made: Translated = if numbered(line) {
            let mut translated = None;
            // The run's row is there, so its task is.
            let (_, saved) = self.threads.write_from_run(tx, &run.task_id, |n| {
                let t = translate(&before.state, line, &context(n));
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
            translate(&before.state, line, &context(0))
        };
        for w in &made.warnings {
            tracing::warn!(module = "runs", "run={} {}: {}", run.id, w.code, w.text);
        }
        let Applied {
            ended: turn_ended,
            started: turn_started,
            agent_at,
            fallback,
        } = self.apply(tx, run, line, &made.effects, cost, &now)?;
        // The wait its agent is in: its own thread's other calls and its turn's end end it, a subagent's end is
        // recorded.
        if crate::waits::line(tx, run, line)? {
            self.tasks.changed(tx, &run.task_id)?;
        }
        if let ClaudeLine::ControlResponse(r) = line {
            self.init_answered(tx, run, r)?;
        }
        // 6.4: what the run's agent had (skills, MCP servers), for its project's settings.
        if let ClaudeLine::Init(init) = line
            && init.subtype == "init"
            && let Some(tools) = self.agent_tools.get()
        {
            let seen = huntaway_agents::agent_tools::effective::InitTools {
                skills: init.skills.clone(),
                mcp_servers: init.mcp_servers.clone(),
            };
            if let Err(e) = tools.record_seen(tx, &run.task_id, &seen) {
                tracing::error!(module = "runs", "run={} what it had: {e:?}", run.id);
            }
        }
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
                awaited,
            },
            awaited_before: before.awaited,
            effects: made.effects,
            turn_ended,
            turn_started,
            cost,
            fallback,
        }))
    }

    /// Claude Code's answer to the `initialize` that gives it the board's tools: taken, it lists the output styles the
    /// task's `/output-style` menu offers (HE-102); refused, the agent goes on without them.
    fn init_answered(
        &self,
        tx: &mut Tx<'_>,
        run: &Run,
        line: &huntaway_agents::claude::lines::ControlResponseLine,
    ) -> Result<(), Failed> {
        let Some(id) = &line.response.request_id else {
            return Ok(());
        };
        if !id.starts_with(huntaway_agents::claude::launch::INIT_PREFIX) {
            return Ok(());
        }
        if line.response.subtype == "success" {
            if let (Some(tools), Some(styles)) = (
                self.agent_tools.get(),
                line.response
                    .response
                    .as_ref()
                    .and_then(huntaway_agents::agent_tools::output_styles::reported_styles),
            ) {
                tools.record_output_styles(&run.task_id, styles);
            }
            return Ok(());
        }
        let why = match &line.response.error {
            Some(Value::String(e)) if !e.is_empty() => e.clone(),
            _ => "no reason given".into(),
        };
        tracing::warn!(
            module = "runs",
            "task={} run={} Claude Code refused the board's tools: {why}",
            run.task_id,
            run.id
        );
        let text = format!(
            "Claude Code didn't take the board's tools ({why}), so this run goes on without them."
        );
        match self
            .threads
            .notice_in(tx, &run.task_id, NoticeLevel::Warning, &text, None)
        {
            Ok(_) | Err(ThreadError::TaskNotFound(_)) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// What follows the line's commit.
    fn follow(&self, run: &Run, after: &After) {
        self.kept
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(run.task_id.clone(), after.kept.clone());
        if let Some(f) = &after.fallback {
            self.fallbacks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(run.task_id.clone(), f.clone());
        }
        if after.awaited_before.is_some()
            && after.kept.awaited.is_none()
            && let Err(e) = self.dir.folder(&run.id).set_awaited(None)
        {
            tracing::warn!(
                module = "runs",
                "run={} forgetting its awaited prompt: {e}",
                run.id
            );
        }
        // The reply being written, once the line is committed: after what the thread published then.
        for effect in &after.effects {
            match effect {
                LineEffect::PreviewReset => self.threads.end_preview(&run.task_id),
                LineEffect::PreviewText { text } => {
                    if let Err(e) = self.threads.preview(&run.task_id, text) {
                        tracing::warn!(module = "runs", "run={} previewing its reply: {e}", run.id);
                    }
                }
                _ => {}
            }
        }
    }

    /// One line, in a transaction of its own (`one`): a problem with it is logged, and its offset saved either way.
    async fn one(&self, run: &Run, raw: &str, end: u64) -> Result<(), HandleError> {
        let end = i64::try_from(end).unwrap_or(i64::MAX);
        let line = match decode_line(raw) {
            Ok(l) => l,
            Err(problem) => {
                if matches!(
                    problem,
                    LineProblem::Malformed { .. }
                        | LineProblem::Unknown { .. }
                        | LineProblem::NotJson
                ) {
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
        match self.db.tx(|tx| self.record_in(tx, run, &line, raw, end)) {
            Ok(Some(after)) => {
                self.follow(run, &after);
                self.hooks
                    .after_line(
                        run,
                        &line,
                        &LineDone {
                            effects: &after.effects,
                            turn_ended: after.turn_ended,
                            turn_started: after.turn_started,
                            cost: after.cost,
                            recorded: true,
                        },
                    )
                    .await;
            }
            Ok(None) => {}
            Err(e) => {
                // Recording it failed: a turn's end still ends the turn (the line isn't read again), and the state
                // from before the line stays.
                if matches!(line, ClaudeLine::Result(_)) {
                    let done = LineDone {
                        effects: &[],
                        turn_ended: true,
                        turn_started: false,
                        cost: 0.0,
                        recorded: false,
                    };
                    self.hooks.after_line(run, &line, &done).await;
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

/// A skipped line's reason as the TypeScript logs it: its tag, and its type as JSON.
fn problem_text(p: &LineProblem) -> String {
    match p {
        LineProblem::NotJson => "NotJson".into(),
        LineProblem::Unknown { r#type, .. } => format!("Unknown {}", Value::String(r#type.clone())),
        LineProblem::Malformed { r#type, .. } => {
            format!("Malformed {}", Value::String(r#type.clone()))
        }
        other => format!("{other:?}"),
    }
}

pub(crate) fn saved_seq(e: &huntaway_protocol::thread::SavedEvent) -> i64 {
    use huntaway_protocol::thread::SavedEvent;
    match e {
        SavedEvent::ItemAdded(e) => e.seq,
        SavedEvent::ItemUpdated(e) => e.seq,
        SavedEvent::RequestOpened(e) => e.seq,
        SavedEvent::RequestResolved(e) => e.seq,
    }
}

/// A thread event that is saved (not a delta) as the saved event it is.
pub(crate) fn saved_of(e: &ThreadEvent) -> Option<huntaway_protocol::thread::SavedEvent> {
    use huntaway_protocol::thread::SavedEvent;
    Some(match e {
        ThreadEvent::ItemAdded(e) => SavedEvent::ItemAdded(e.clone()),
        ThreadEvent::ItemUpdated(e) => SavedEvent::ItemUpdated(e.clone()),
        ThreadEvent::RequestOpened(e) => SavedEvent::RequestOpened(e.clone()),
        ThreadEvent::RequestResolved(e) => SavedEvent::RequestResolved(e.clone()),
        ThreadEvent::Delta(_) => return None,
    })
}

impl RunOutput for ClaudeOutput {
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

    /// The follower let `run` go: its thread's state goes, unless a later run of the task has it now.
    fn released(&self, run: &Run) {
        let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        if kept.get(&run.task_id).is_some_and(|k| k.run == run.id) {
            kept.remove(&run.task_id);
        }
        self.fallbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&run.task_id);
    }
}

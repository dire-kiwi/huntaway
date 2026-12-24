//! What Claude Code prints, taken into its task's thread a line at a time (docs/plan/07-runs.md): each line in one piece of
//! work on the database, and then what follows from it.

use serde_json::Value;

use super::run::{self, Kind, Run, Stop};
use super::{background, hooks, input, waits};
use crate::agents::claude::state::State;
use crate::agents::claude::translate::{self, Ctx, Effect, Problem, translate};
use crate::agents::codex;
use crate::agents::{context, tools};
use crate::app::App;
use crate::contract::types::{ModelFallback, ModelFallbackReason, Task, TaskKind};
use crate::error::Res;
use crate::platform::db::Tx;
use crate::platform::row::Cols;
use crate::platform::time;
use crate::profiles::usage;
use crate::tasks::repo::{self, Edit, put};
use crate::threads;
use crate::threads::store::{self, Metas, text};

pub const INIT_PREFIX: &str = "huntaway-init-";
const CODE_MODE_REFUSED: &str = "Failed to resume session: This session was started in Code Mode";

/// What is known of a thread as its run's output is taken in.
#[derive(Clone, Debug, Default)]
pub struct Kept {
    pub run: String,
    pub seq: i64,
    /// The prompt it was started with, until the agent has taken it in.
    pub awaited: Option<String>,
    pub state: State,
    /// The same of Codex's, whose lines are read against less.
    pub codex: codex::translate::State,
}

/// How a turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnEnd {
    Done,
    Failed,
    Stopped,
}

/// What a line that was taken in leads to.
struct After {
    kept: Kept,
    took_prompt_in: bool,
    effects: Vec<Effect>,
    started: bool,
    ended: bool,
    cost: f64,
    turn: Option<(Run, TurnEnd)>,
}

fn rebuild(t: &Tx<'_>, run: &Run, awaited: Option<String>) -> Res<Kept> {
    let entries = store::entries(t, &run.task_id)?;
    let items: Vec<_> = entries.iter().map(|e| (&e.item, Some(&e.meta))).collect();
    let state = State::from_items(&items, store::requests(t, &run.task_id)?);
    Ok(Kept { run: run.id.clone(), seq: store::seq(t, &run.task_id)?, awaited, state, ..Kept::default() })
}
fn current(app: &App, t: &Tx<'_>, run: &Run) -> Res<Kept> {
    let awaited = || app.run_dir(&run.id).read("awaited").and_then(|a| crate::platform::text::some(&a));
    let Some(mut kept) = app.runs.kept(&run.task_id, &run.id) else { return rebuild(t, run, awaited()) };
    let seq = store::seq(t, &run.task_id)?;
    if seq != kept.seq {
        match store::events_after(t, &run.task_id, kept.seq)? {
            Some(events) => kept.state.observe(&events, &Metas::default()),
            None => return rebuild(t, run, kept.awaited),
        }
        kept.seq = seq;
    }
    Ok(kept)
}

/// Whether a line gets a number of the thread's.
fn numbered(line: &Value) -> bool {
    match text(line, "type") {
        "assistant" | "user" | "result" => true,
        "system" => !matches!(text(line, "subtype"), "init" | "background_tasks_changed"),
        _ => false,
    }
}
/// Whether a line says that the agent took a message in.
fn echoes(line: &Value, id: &str) -> bool {
    (line["type"] == "user" && line["isReplay"] == true && line["uuid"] == id)
        || line["user_message_uuids"].as_array().is_some_and(|all| all.iter().any(|u| u == id))
}

/// Changes a run's task, and tells the clients.
pub fn write_task(t: &Tx<'_>, id: &str, change: impl FnOnce(&Task, &mut Edit)) -> Res<()> {
    let Some(task) = repo::get(t, id)? else { return Ok(()) };
    let mut edit = Edit::of(&task);
    change(&task, &mut edit);
    if edit.is_empty() { Ok(()) } else { repo::commit(t, id, &edit, &time::now()).map(drop) }
}
pub fn session_started(t: &Tx<'_>, run: &Run, session: &str, code_mode: Option<bool>) -> Res<()> {
    write_task(t, &run.task_id, |task, edit| {
        if task.session_id.as_deref() != Some(session) {
            put!(edit.session_id = Some(session.to_owned()));
        }
    })?;
    let mut cols = Cols::new().set("session_id", session);
    cols.put_given("code_mode", &code_mode);
    run::update(t, &run.id, &cols)
}
/// Writes that the turn is over to the run; what the turn's checkpoint is made with.
pub fn finish_turn(t: &Tx<'_>, run: &Run, stop: Stop, error: Option<&str>) -> Res<(Run, TurnEnd)> {
    let ended = run::get(t, &run.id)?.unwrap_or_else(|| run.clone());
    let mut cols = Cols::new().set("write_no", None::<i64>).set("saw_result", true).set("between_turns", true).set("result_error", error);
    if stop == Stop::Requested {
        cols.put("stop", Stop::Interrupted);
    }
    run::update(t, &run.id, &cols)?;
    let how = if stop == Stop::Requested {
        TurnEnd::Stopped
    } else if error.is_some() {
        TurnEnd::Failed
    } else {
        TurnEnd::Done
    };
    Ok((ended, how))
}

/// Keeps what a turn cost, and which conversation the task goes on with: a new one when this one can't.
fn record_turn(t: &Tx<'_>, run: &Run, line: &Value, error: Option<&str>, cost: f64, stop: Stop) -> Res<Option<(Run, TurnEnd)>> {
    let Some(task) = repo::get(t, &run.task_id)? else { return Ok(None) };
    let session = line["session_id"].as_str();
    let never_answered = line["is_error"] == true && line["duration_api_ms"] == 0 && line["total_cost_usd"].as_f64().unwrap_or(0.0) == 0.0;
    let dud = match session.filter(|_| never_answered && task.kind == TaskKind::Task && stop == Stop::None) {
        Some(session) => {
            let first = run::session_start(t, &task.id, session)?.is_some_and(|r| r.id == run.id);
            first && run::get(t, &run.id)?.is_some_and(|r| r.cost_usd - cost == 0.0)
        }
        None => false,
    };
    if dud {
        crate::info!("runs", "task={} run={} its session was never answered, so the next run starts a new one", task.id, run.id);
    }
    let refused = line["errors"].as_array().into_iter().flatten().any(|e| e.as_str().is_some_and(|e| e.starts_with(CODE_MODE_REFUSED)));
    if refused {
        crate::warn!("runs", "task={} run={} Claude Code refused to resume a Code Mode session", task.id, run.id);
        let why = "This conversation was started in Claude Code's Code Mode, which this run can't have, so it can't go on. Send your message again to start a new conversation.";
        threads::notice(t, &task.id, "warning", why)?;
    }
    let session = if dud || refused { None } else { session.map(str::to_owned).or(task.session_id) };
    write_task(t, &task.id, |task, edit| {
        put!(edit.cost_usd = task.cost_usd + cost);
        put!(edit.session_id = session);
    })?;
    finish_turn(t, run, stop, error).map(Some)
}

fn model_answered(app: &App, t: &Tx<'_>, task: &str, model: &str) -> Res<()> {
    let to = match app.runs.fallback(task) {
        Some(to) => to,
        None => {
            let to = repo::get(t, task)?.and_then(|x| x.model_fallback).map(|f| f.to);
            app.runs.set_fallback(task, to.clone());
            to
        }
    };
    if to.is_some_and(|to| to != model) {
        write_task(t, task, |_, edit| {
            put!(edit.model_fallback = None);
        })?;
        app.runs.set_fallback(task, None);
    }
    Ok(())
}

/// Claude Code's answer to having been given the board's own tools.
fn initialized(app: &App, t: &Tx<'_>, run: &Run, response: &Value) -> Res<()> {
    if !response["request_id"].as_str().is_some_and(|id| id.starts_with(INIT_PREFIX)) {
        return Ok(());
    }
    if response["subtype"] == "success" {
        tools::record_styles(app, &run.task_id, &response["response"]);
        return Ok(());
    }
    let why = response["error"].as_str().filter(|e| !e.is_empty()).unwrap_or("no reason given");
    crate::warn!("runs", "task={} run={} Claude Code refused the board's tools: {why}", run.task_id, run.id);
    let said = format!("Claude Code didn't take the board's tools ({why}), so this run goes on without them.");
    threads::notice(t, &run.task_id, "warning", &said).map(drop)
}

/// Takes a line in; nothing once the run is over.
fn record(app: &App, t: &Tx<'_>, run: &Run, line: &Value, end: u64) -> Res<Option<After>> {
    let Some(now) = run::get(t, &run.id)?.filter(Run::is_live) else {
        run::save_offset(t, &run.id, end)?;
        return Ok(None);
    };
    let mut kept = current(app, t, run)?;
    let took_prompt_in = kept.awaited.as_ref().is_some_and(|id| echoes(line, id));
    if took_prompt_in {
        kept.awaited = None;
    }
    let is_result = line["type"] == "result";
    if is_result && translate::is_foreign_result(line, now.saw_result, kept.awaited.is_some()) {
        crate::info!("runs", "run={} a result of another turn than its prompt's, before it took the prompt in", run.id);
        run::save_offset(t, &run.id, end)?;
        return Ok(Some(After { kept, took_prompt_in, effects: vec![], started: false, ended: false, cost: 0.0, turn: None }));
    }
    let cost = match translate::turn_cost(line).filter(|_| is_result) {
        Some((total, session, counted)) => run::add_cost(t, &run.id, session, total, counted)?,
        None => 0.0,
    };
    let ctx = |write_no, at: &str| Ctx { write_no, at: at.to_owned(), cost, stopping: now.stop == Stop::Requested, compact: run.kind == Kind::Compact };
    let (effects, warnings) = if numbered(line) {
        let mut rest = None;
        threads::write(t, &run.task_id, |n, at| {
            let made = translate(&mut kept.state, line, &ctx(n, at));
            rest = Some((made.effects, made.warnings));
            made.written
        })?;
        kept.seq = store::seq(t, &run.task_id)?;
        rest.unwrap_or_default()
    } else {
        let made = translate(&mut kept.state, line, &ctx(0, &time::now()));
        (made.effects, made.warnings)
    };
    for (code, why) in warnings {
        crate::warn!("runs", "run={} {code}: {why}", run.id);
    }

    let mut after = After { kept, took_prompt_in, effects: vec![], started: false, ended: false, cost, turn: None };
    let mut between = now.between_turns;
    let mut agent_at = None;
    for effect in &effects {
        match effect {
            Effect::SessionStarted { session, code_mode } => session_started(t, run, session, Some(*code_mode))?,
            // A message on its way starts the turn when it is taken in, not when the agent says it is there.
            Effect::TurnStarted(from) if between && (*from != translate::From::Init || repo::steers(t, &run.task_id, Some(&run.id))?.is_empty()) => {
                after.started = run::start_turn(t, &run.id)?;
                between = false;
            }
            Effect::TurnEnded { error, .. } => {
                if is_result {
                    after.turn = record_turn(t, run, line, error.as_deref(), cost, now.stop)?;
                    between = true;
                }
                after.ended = true;
            }
            Effect::Echoed { uuid: Some(uuid), .. } if input::steered(t, run, uuid)? => between = false,
            Effect::AgentAt(uuid) => agent_at = Some(uuid.clone()),
            Effect::ModelFallback { from, to, refusal } => {
                let reason = if *refusal { ModelFallbackReason::Refusal } else { ModelFallbackReason::Error };
                let fallback = ModelFallback { from: from.clone(), to: to.clone(), reason, at: time::now() };
                write_task(t, &run.task_id, |_, edit| {
                    put!(edit.model_fallback = Some(fallback));
                })?;
                app.runs.set_fallback(&run.task_id, Some(to.clone()));
            }
            Effect::ModelAnswered(model) => model_answered(app, t, &run.task_id, model)?,
            _ => {}
        }
    }
    after.effects = effects;
    waits::line(t, run, line)?;
    match (text(line, "type"), text(line, "subtype")) {
        ("control_response", _) => initialized(app, t, run, &line["response"])?,
        ("system", "init") => tools::record_seen(app, t, &run.task_id, line)?,
        _ => {}
    }
    let mut cols = Cols::new().set("out_offset", i64::try_from(end).unwrap_or(i64::MAX));
    if agent_at.is_some() {
        cols.put("agent_at", agent_at);
    }
    run::update(t, &run.id, &cols)?;
    Ok(Some(after))
}

pub fn config_of(app: &App, run: &Run) -> Res<Option<String>> {
    Ok(app.read(|t| repo::get(t, &run.task_id))?.and_then(|t| t.claude_config_id))
}
/// Notes until when the task's login is out of usage, for the run's end to wait for.
pub fn mark_limit_reset(app: &App, run: &Run, config: &str) -> Res<()> {
    let Some(until) = usage::out_until(app, config) else { return Ok(()) };
    app.tx(|t| {
        write_task(t, &run.task_id, |_, edit| {
            put!(edit.limit_reset_at = Some(until));
        })
    })
}

/// What a line that was taken in leads to, outside the database.
async fn follow(app: &App, run: &Run, line: &Value, after: After) -> Res<()> {
    let dir = app.run_dir(&run.id);
    app.runs.keep(&run.task_id, after.kept);
    if after.took_prompt_in {
        dir.remove_file("awaited")?;
    }
    let mut echoed = false;
    for effect in &after.effects {
        match effect {
            Effect::PreviewReset => app.live.end_preview(&run.task_id),
            Effect::PreviewText(more) => threads::preview(app, &run.task_id, more),
            Effect::RateLimit(info) => {
                if let Some(config) = config_of(app, run)? {
                    usage::on_rate_limit(app, &config, info)?;
                }
            }
            Effect::Compacted(about) => app.tx(|t| context::on_compacted(t, run, about))?,
            Effect::Echoed { task, .. } => {
                echoed = true;
                if let Some(job) = task {
                    input::took_in(app, run, job);
                }
            }
            _ => {}
        }
    }
    if let Some((ended, how)) = &after.turn {
        crate::git::checkpoints::after_turn(app, ended, *how).await;
    }
    let (kind, sub) = (text(line, "type"), text(line, "subtype"));
    match (kind, sub) {
        ("assistant", _) => {
            background::on_assistant(&dir, line);
            if let Some(tokens) = context::tokens_of(line) {
                app.tx(|t| context::on_tokens(t, run, tokens, None))?;
            }
        }
        ("system", "task_started") => background::started(app, run, line)?,
        ("system", "background_tasks_changed") => input::background_changed(app, run, line["tasks"].as_array().map_or(&[], Vec::as_slice)).await?,
        _ => {}
    }
    if after.started || after.ended || echoed {
        background::sync(app, &run.id)?;
    }
    match kind {
        "control_response" => {
            input::on_stop_response(app, run, &line["response"])?;
            app.tx(|t| context::on_response(t, &run.task_id, &line["response"]))?;
        }
        "result" if after.ended => {
            app.tx(|t| context::on_result(t, &run.task_id, line))?;
            dir.append_input(&context::request_line());
            app.tx(|t| context::record_turn(t, run, Some(after.cost)))?;
            if line["api_error"] == "usage_limit_reached"
                && let Some(config) = config_of(app, run)?
            {
                mark_limit_reset(app, run, &config)?;
            }
            hooks::turn_ended(app, &run.task_id, run.kind == Kind::Compact).await;
        }
        "user" if line["message"]["content"].as_array().is_some_and(|all| all.iter().any(|b| b["type"] == "tool_result")) => {
            hooks::tool_done(app, &run.task_id).await;
        }
        "control_request" => crate::permissions::requests::handle(app, run, line),
        "control_cancel_request" => crate::permissions::requests::cancel(app, run, text(line, "request_id"))?,
        _ => {}
    }
    Ok(())
}

async fn claude(app: &App, run: &Run, raw: &str, end: u64) -> Res<()> {
    let line = match translate::decode(raw) {
        Ok(line) => line,
        Err(problem) => {
            if !matches!(problem, Problem::Ignored | Problem::Codex) {
                crate::warn!("runs", "run={} skipping a line of its output: {problem:?}", run.id);
            }
            return app.tx(|t| run::save_offset(t, &run.id, end));
        }
    };
    let done = app.tx(|t| record(app, t, run, &line, end));
    // A turn is over even when keeping its result failed: its agent waits for the next message.
    let ended = done.as_ref().map_or(line["type"] == "result", |after| after.as_ref().is_some_and(|a| a.ended));
    let followed = match done {
        Ok(Some(after)) => follow(app, run, &line, after).await,
        Ok(None) => Ok(()),
        Err(e) => Err(e),
    };
    if ended {
        input::turn_ended(app, run).await?;
    }
    followed
}

/// Takes in a line of a run's output, which ends at `end`: one that can't be is left behind.
pub async fn handle(app: &App, run: &Run, line: &str, end: u64) {
    let dir = app.run_dir(&run.id);
    let done = if dir.is_codex() || dir.is_acp() { super::codex_output::handle(app, run, line, end).await } else { claude(app, run, line, end).await };
    if let Err(e) = done {
        crate::error!("runs", "run={} handling a line of output failed: {e}", run.id);
        if let Err(e) = app.tx(|t| run::save_offset(t, &run.id, end)) {
            crate::error!("runs", "run={} {e}", run.id);
        }
    }
}
/// The run's output is at its end.
pub fn released(app: &App, run: &Run) {
    app.runs.forget(&run.task_id, &run.id);
}

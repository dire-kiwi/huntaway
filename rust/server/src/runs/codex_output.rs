//! What Codex prints, and an ACP agent in Codex's words, taken into its task's thread a line at a time.

use serde_json::json;

use super::output::{Kept, TurnEnd, config_of, finish_turn, mark_limit_reset, session_started};
use super::run::{self, Kind, Run, Stop};
use super::{hooks, input, waits};
use crate::agents::claude::translate::Problem;
use crate::agents::codex::queries;
use crate::agents::codex::requests::request_id;
use crate::agents::codex::translate::{Ctx, Effect, Line, State, Translated, decode, translate};
use crate::agents::context;
use crate::app::App;
use crate::error::Res;
use crate::permissions::requests;
use crate::platform::db::Tx;
use crate::platform::row::Cols;
use crate::platform::time;
use crate::profiles::usage;
use crate::tasks::repo;
use crate::threads::{self, store};

fn rebuild(t: &Tx<'_>, run: &Run) -> Res<Kept> {
    let entries = store::entries(t, &run.task_id)?;
    let codex = State::from_items(entries.iter().map(|e| &e.item));
    Ok(Kept { run: run.id.clone(), seq: store::seq(t, &run.task_id)?, codex, ..Kept::default() })
}
fn current(app: &App, t: &Tx<'_>, run: &Run) -> Res<Kept> {
    let Some(mut kept) = app.runs.kept(&run.task_id, &run.id) else { return rebuild(t, run) };
    let seq = store::seq(t, &run.task_id)?;
    if seq != kept.seq {
        let Some(events) = store::events_after(t, &run.task_id, kept.seq)? else { return rebuild(t, run) };
        kept.codex.observe(&events);
        kept.seq = seq;
    }
    Ok(kept)
}

struct After {
    kept: Kept,
    effects: Vec<Effect>,
    turn: Option<(Run, TurnEnd)>,
}

/// Takes a line in; nothing once the run is over.
fn record(app: &App, t: &Tx<'_>, run: &Run, line: &Line, end: u64) -> Res<Option<After>> {
    let Some(now) = run::get(t, &run.id)?.filter(Run::is_live) else {
        run::save_offset(t, &run.id, end)?;
        return Ok(None);
    };
    let mut kept = current(app, t, run)?;
    let session = repo::get(t, &run.task_id)?.and_then(|t| t.session_id);
    let ctx = |write_no, at: &str| Ctx {
        session: session.clone(),
        compact: run.kind == Kind::Compact,
        at: at.to_owned(),
        write_no,
        stopping: now.stop == Stop::Requested,
        saw_result: now.saw_result,
    };
    let effects = if line.numbered() {
        let mut effects = vec![];
        threads::write(t, &run.task_id, |n, at| {
            let made = translate(&mut kept.codex, line, &ctx(n, at));
            effects = made.effects;
            made.written
        })?;
        effects
    } else {
        let Translated { written, effects } = translate(&mut kept.codex, line, &ctx(0, &time::now()));
        if !written.is_empty() {
            threads::append(t, &run.task_id, written)?;
        }
        effects
    };
    kept.seq = store::seq(t, &run.task_id)?;

    let mut cols = Cols::new().set("out_offset", i64::try_from(end).unwrap_or(i64::MAX));
    let mut turn = None;
    for effect in &effects {
        match effect {
            Effect::SessionStarted(session) => session_started(t, run, session, None)?,
            Effect::TurnStarted(at) => cols.put("agent_at", at),
            Effect::TurnEnded { error, .. } => {
                turn = Some(finish_turn(t, run, now.stop, error.as_deref())?);
                waits::over(t, &run.task_id, &run.id)?;
            }
            Effect::Echoed(uuid) => {
                input::steered(t, run, uuid)?;
            }
            Effect::Working => waits::over(t, &run.task_id, &run.id)?,
            Effect::Notice { text, detail } => {
                match detail {
                    Some(detail) => threads::notice_with(t, &run.task_id, "warning", text, detail)?,
                    None => threads::notice(t, &run.task_id, "warning", text)?,
                };
            }
            Effect::BoardToolsRefused => cols.put("board_tools", false),
            _ => {}
        }
    }
    run::update(t, &run.id, &cols)?;
    Ok(Some(After { kept, effects, turn }))
}

/// What a line that was taken in leads to, outside the database.
async fn follow(app: &App, run: &Run, after: After) -> Res<()> {
    app.runs.keep(&run.task_id, after.kept);
    if let Some((ended, how)) = &after.turn {
        crate::git::checkpoints::after_turn(app, ended, *how).await;
    }
    for effect in after.effects {
        match effect {
            Effect::PreviewReset => app.live.end_preview(&run.task_id),
            Effect::PreviewText(more) => threads::preview(app, &run.task_id, &more),
            Effect::RateLimits(limits) => {
                if let Some(config) = config_of(app, run)? {
                    usage::set_limits(app, &config, &queries::limits(&limits), queries::plan(&limits));
                }
            }
            Effect::TokenUsage(params) => app.tx(|t| context::on_codex_usage(t, run, &params))?,
            Effect::Compacted { by_user } => {
                let about = json!({"trigger": if by_user { "manual" } else { "auto" }});
                app.tx(|t| context::on_compacted(t, run, &about))?;
            }
            Effect::SubagentEnded { call, status, summary } => {
                app.tx(|t| waits::subagent_ended(t, run, Some(&call), None, status, summary.as_deref()))?;
            }
            Effect::TurnEnded { usage_limit, .. } => {
                app.tx(|t| context::record_turn(t, run, None))?;
                hooks::turn_ended(app, &run.task_id, run.kind == Kind::Compact).await;
                if let Some(config) = config_of(app, run)?.filter(|_| usage_limit) {
                    usage::codex_refused(app, &config);
                    mark_limit_reset(app, run, &config)?;
                }
            }
            Effect::ToolDone => hooks::tool_done(app, &run.task_id).await,
            _ => {}
        }
    }
    Ok(())
}

pub async fn handle(app: &App, run: &Run, raw: &str, end: u64) -> Res<()> {
    let offset = || app.tx(|t| run::save_offset(t, &run.id, end));
    let line = match decode(raw) {
        Ok(line) => line,
        Err(problem) => {
            if problem != Problem::Ignored {
                crate::warn!("runs", "run={} skipping a line of its output: {problem:?}", run.id);
            }
            return offset();
        }
    };
    match &line {
        Line::Request(asked) => {
            offset()?;
            requests::codex(app, run, asked);
            return Ok(());
        }
        Line::Resolved(id) => {
            offset()?;
            return if id.is_null() { Ok(()) } else { requests::cancel(app, run, &request_id(id)) };
        }
        Line::Model => return offset(),
        _ => {}
    }
    let done = app.tx(|t| record(app, t, run, &line, end));
    let ended = done.as_ref().map_or(line.numbered(), |after| after.as_ref().is_some_and(|a| a.turn.is_some()));
    let followed = match done {
        Ok(Some(after)) => follow(app, run, after).await,
        Ok(None) => Ok(()),
        Err(e) => Err(e),
    };
    if ended {
        input::turn_ended(app, run).await?;
    }
    followed
}

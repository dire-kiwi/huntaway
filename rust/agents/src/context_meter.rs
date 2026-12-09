//! How full each thread's context window is, like Claude Code's `/context` (apps/server/src/agents/ContextMeter.ts and
//! ContextStatsRepo.ts; docs/plan/07-agents.md, Titles, usage, tokens, context; HE-141, R3.6).
//!
//! The token count follows the agent's replies as it works: each reply's usage (Claude Code's `assistant` messages)
//! says how much the session sent the model. At the end of each Claude Code turn the board also asks the agent for the
//! breakdown `/context` shows (a `get_context_usage` control request on its input, [`ContextMeter::request_line`]), and
//! keeps the latest one for `tasks.context`. It asks for the summary: the total is the last reply's usage and the parts
//! are estimated locally.
//!
//! For statistics it also keeps a row for the end of each turn with the context it leaves, and one for each compaction,
//! in `context_stats`, which outlive the session. The run's line handler calls these methods
//! (`huntaway_runs::run_hooks`); nothing here reads a run's files or writes its input.
//!
//! The context and the breakdown are written with a `task` event in one transaction, not through the tasks' change:
//! nothing the reactor does depends on them, and they change on every reply. Codex says its thread's usage itself
//! (`thread/tokenUsage/updated`, [`ContextMeter::on_codex_usage`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use huntaway_board::tasks::columns::TaskColumns;
use huntaway_platform::db::{Db, Tx};
use huntaway_protocol::contracts::Context;
use huntaway_store::rows::run::{RunKind, RunRow};
use huntaway_threads::readers::ThreadReaders;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

use crate::claude::lines::{AssistantLine, CompactMetadata, ControlResponseLine, ResultLine};
use crate::json::flat;

/// Prefix of the control requests' ids, so their responses can be told from others.
pub const REQUEST_PREFIX: &str = "context-";

/// A failure to read or write the board's rows.
#[derive(Debug, thiserror::Error)]
pub enum MeterError {
    #[error("task {0} not found")]
    TaskNotFound(String),
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error("{0}")]
    Board(String),
}

impl From<huntaway_board::Fail> for MeterError {
    fn from(f: huntaway_board::Fail) -> Self {
        MeterError::Board(format!("{f:?}"))
    }
}

/// What `tasks.context` answers: the summary on the task and the latest breakdown, each null if there's none.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextView {
    pub context: Option<Context>,
    /// Shaped like Claude Code's `get_context_usage` response, without `gridRows`.
    pub detail: Value,
}

/// serde's `as_u64` as the TypeScript reads it: a non-negative whole number.
fn u64_of(v: Option<&Value>) -> Option<i64> {
    let n = v?.as_f64()?;
    (n.fract() == 0.0 && (0.0..9_007_199_254_740_992.0).contains(&n)).then_some(n as i64)
}

/// serde's `as_i64`.
fn i64_of(v: Option<&Value>) -> Option<i64> {
    let n = v?.as_f64()?;
    (n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0).then_some(n as i64)
}

fn i64_flat(v: &Option<Option<f64>>) -> Option<i64> {
    flat(v).and_then(|n| i64_of(Some(&json!(n))))
}

/// A thread's context before anything said it.
fn fresh(at: &str) -> Context {
    Context {
        tokens: 0,
        max_tokens: None,
        compact_at: None,
        model: None,
        updated_at: at.into(),
        detail_at: None,
    }
}

// ---- ContextStatsRepo's statements ----------------------------------------------------------------------------

/// A request in the run's current turn: the first says what the turn started from, the latest what it's got to.
pub fn turn_usage(c: &Connection, run: &str, tokens: i64) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE runs SET turn_start_tokens = COALESCE(turn_start_tokens, ?1), turn_tokens = ?1 WHERE id = ?2",
        params![tokens, run],
    )?;
    Ok(())
}

/// A turn the agent compacted in leaves the summary, unless the model goes on after it.
pub fn compacted_turn(c: &Connection, run: &str, tokens: i64) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE runs SET turn_tokens = ?1 WHERE id = ?2 AND turn_tokens IS NOT NULL",
        params![tokens, run],
    )?;
    Ok(())
}

/// The run's current turn's sizes (start, end), cleared for the next turn; None for a run that isn't there.
pub fn take_turn(
    c: &Connection,
    run: &str,
) -> rusqlite::Result<Option<(Option<i64>, Option<i64>)>> {
    let turn = c
        .query_row(
            "SELECT turn_start_tokens, turn_tokens FROM runs WHERE id = ?1",
            [run],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if turn.is_none() {
        return Ok(None);
    }
    c.execute(
        "UPDATE runs SET turn_start_tokens = NULL, turn_tokens = NULL WHERE id = ?1",
        [run],
    )?;
    Ok(turn)
}

/// A turn's end: the context it started from and leaves, and what it cost.
pub struct TurnStat<'a> {
    pub task_id: &'a str,
    pub run_id: &'a str,
    pub at: &'a str,
    pub tokens: i64,
    pub start_tokens: Option<i64>,
    pub max_tokens: Option<i64>,
    pub model: Option<&'a str>,
    pub cost_usd: Option<f64>,
}

pub fn insert_turn(c: &Connection, s: &TurnStat<'_>) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO context_stats (task_id, run_id, kind, at, tokens, start_tokens, max_tokens, model, cost_usd)
            VALUES (?1, ?2, 'turn', ?3, ?4, ?5, ?6, ?7, ?8)",
        params![s.task_id, s.run_id, s.at, s.tokens, s.start_tokens, s.max_tokens, s.model, s.cost_usd],
    )?;
    Ok(())
}

/// A compaction: how big the context was and what it left, where it came from (`auto`, `idle`, `user`).
pub struct CompactStat<'a> {
    pub task_id: &'a str,
    pub run_id: &'a str,
    pub at: &'a str,
    pub tokens: Option<i64>,
    pub post_tokens: Option<i64>,
    pub max_tokens: Option<i64>,
    pub model: Option<&'a str>,
    pub source: &'a str,
    pub duration_ms: Option<i64>,
}

pub fn insert_compaction(c: &Connection, s: &CompactStat<'_>) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO context_stats (task_id, run_id, kind, at, tokens, post_tokens, max_tokens, model, source, duration_ms)
            VALUES (?1, ?2, 'compact', ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            s.task_id,
            s.run_id,
            s.at,
            s.tokens,
            s.post_tokens,
            s.max_tokens,
            s.model,
            s.source,
            s.duration_ms
        ],
    )?;
    Ok(())
}

/// The task's latest breakdown, as JSON text.
pub fn detail(c: &Connection, task: &str) -> rusqlite::Result<Option<String>> {
    Ok(c.query_row(
        "SELECT context_detail FROM tasks WHERE id = ?1",
        [task],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()?
    .flatten())
}

pub fn set_detail(c: &Connection, task: &str, text: Option<&str>) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE tasks SET context_detail = ?1 WHERE id = ?2",
        params![text, task],
    )?;
    Ok(())
}

/// When the task's conversation was last compacted, if ever.
pub fn last_compaction(c: &Connection, task: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT MAX(at) AS at FROM context_stats WHERE task_id = ?1 AND kind = 'compact'",
        [task],
        |r| r.get(0),
    )
}

// ---- the meter ------------------------------------------------------------------------------------------------

/// The task's context as its row has it.
fn current_in(c: &Connection, task: &str) -> Result<Option<Context>, MeterError> {
    Ok(huntaway_board::tasks::repo::get(c, task)?.and_then(|t| t.context))
}

/// Writes the task's context (and breakdown, unless `None`) and publishes the task, in the caller's transaction.
pub fn save_in(
    tx: &mut Tx<'_>,
    task: &str,
    ctx: Option<Context>,
    detail: Option<Option<&str>>,
    at: &str,
) -> Result<(), MeterError> {
    if huntaway_board::tasks::repo::get(tx, task)?.is_none() {
        return Ok(());
    }
    huntaway_board::tasks::repo::write(
        tx,
        task,
        &TaskColumns {
            context: Some(ctx),
            ..TaskColumns::default()
        },
        at,
    )?;
    if let Some(d) = detail {
        set_detail(tx, task, d)?;
    }
    if let Some(after) = huntaway_board::tasks::repo::get(tx, task)?
        && let Ok(v) = serde_json::to_value(&after)
    {
        tx.emit("task", [("task".to_owned(), v)]);
    }
    Ok(())
}

pub struct ContextMeter {
    db: Arc<Db>,
    readers: Arc<ThreadReaders>,
    /// The tokens each task's run last reported on an assistant line, and noted: one reply comes as several lines
    /// with the same usage. Forgotten whenever the context or the turn's sizes change another way.
    noted: Mutex<HashMap<String, (String, i64)>>,
    now: Arc<dyn Fn() -> String + Send + Sync>,
}

impl ContextMeter {
    pub fn new(db: Arc<Db>, readers: Arc<ThreadReaders>) -> Arc<ContextMeter> {
        Arc::new(ContextMeter {
            db,
            readers,
            noted: Mutex::default(),
            now: Arc::new(huntaway_board::now),
        })
    }

    fn forget(&self, task: &str) {
        self.noted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(task);
    }

    fn current(&self, task: &str) -> Result<Option<Context>, MeterError> {
        self.db.read(|c| current_in(c, task))
    }

    fn save(
        &self,
        task: &str,
        ctx: Option<Context>,
        detail: Option<Option<&str>>,
    ) -> Result<(), MeterError> {
        self.forget(task);
        let at = (self.now)();
        self.db.tx(|tx| save_in(tx, task, ctx, detail, &at))
    }

    fn set_tokens(
        &self,
        task: &str,
        tokens: i64,
        max_tokens: Option<i64>,
    ) -> Result<(), MeterError> {
        let old = self.current(task)?;
        let at = (self.now)();
        let mut ctx = old.clone().unwrap_or_else(|| fresh(&at));
        ctx.tokens = tokens;
        ctx.max_tokens = max_tokens.or(old.as_ref().and_then(|o| o.max_tokens));
        // One reply comes as several messages with the same usage.
        if let Some(o) = &old
            && o.tokens == ctx.tokens
            && o.max_tokens == ctx.max_tokens
        {
            return Ok(());
        }
        ctx.updated_at = at;
        self.save(task, Some(ctx), None)
    }

    /// A Claude Code `assistant` message: its usage is what the session sent the model for it. Subagents' are in
    /// their own context.
    pub fn on_assistant(&self, run: &RunRow, line: &AssistantLine) -> Result<(), MeterError> {
        if flat(&line.parent_tool_use_id).is_some() {
            return Ok(());
        }
        let Some(Value::Object(u)) = &line.message.usage else {
            return Ok(());
        };
        // Synthetic messages (an error, a stop) weren't sent to the model.
        if line
            .message
            .model
            .as_deref()
            .is_some_and(|m| m.starts_with('<'))
        {
            return Ok(());
        }
        let n = |k: &str| u64_of(u.get(k)).unwrap_or(0);
        // Counted as `/context` counts it.
        let tokens =
            n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens");
        if tokens == 0 {
            return Ok(());
        }
        let same = self
            .noted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&run.task_id)
            .is_some_and(|(r, t)| *r == run.id && *t == tokens);
        if same {
            return Ok(());
        }
        self.db.tx(|tx| turn_usage(tx, &run.id, tokens))?;
        self.set_tokens(&run.task_id, tokens, None)?;
        self.noted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(run.task_id.clone(), (run.id.clone(), tokens));
        Ok(())
    }

    /// A Codex (or ACP agent's) `thread/tokenUsage/updated` (R6.1: `onCodexUsage`): its last request's total is the
    /// context, the model's window its size. A child thread's isn't the task's.
    pub fn on_codex_usage(&self, run: &RunRow, params: &Value) -> Result<(), MeterError> {
        let session = self
            .db
            .read(|c| huntaway_store::rows::task::get(c, &run.task_id))
            .map_err(|e| MeterError::Board(e.to_string()))?
            .and_then(|t| t.session_id);
        if let (Some(Value::String(thread)), Some(session)) = (params.get("threadId"), &session)
            && thread != session
        {
            return Ok(());
        }
        let usage = params.get("tokenUsage");
        let Some(tokens) = u64_of(
            usage
                .and_then(|u| u.get("last"))
                .and_then(|l| l.get("totalTokens")),
        ) else {
            return Ok(());
        };
        self.db.tx(|tx| turn_usage(tx, &run.id, tokens))?;
        self.set_tokens(
            &run.task_id,
            tokens,
            u64_of(usage.and_then(|u| u.get("modelContextWindow"))),
        )
    }

    /// Where a compaction came from: the agent's own (`auto`), the board's after a session sat idle (a `/compact` run
    /// no user message started), or the user's.
    fn compaction_source(&self, run: &RunRow, trigger: &str) -> Result<&'static str, MeterError> {
        if trigger == "auto" {
            return Ok("auto");
        }
        let prompted = self
            .readers
            .user_messaged_since(&run.task_id, &run.created_at)
            .map_err(|e| MeterError::Board(e.to_string()))?;
        Ok(if run.kind == RunKind::Compact && !prompted {
            "idle"
        } else {
            "user"
        })
    }

    /// After compacting, the session starts again from the summary; the compaction gets a row with where it came from.
    pub fn on_compacted(
        &self,
        run: &RunRow,
        meta: Option<&CompactMetadata>,
    ) -> Result<(), MeterError> {
        let before = self.current(&run.task_id)?;
        let trigger = meta
            .and_then(|m| flat(&m.trigger))
            .map(String::as_str)
            .unwrap_or("");
        let source = self.compaction_source(run, trigger)?;
        let at = (self.now)();
        let pre = meta.and_then(|m| i64_flat(&m.pre_tokens));
        let post = meta.and_then(|m| i64_flat(&m.post_tokens));
        self.db.tx(|tx| {
            insert_compaction(
                tx,
                &CompactStat {
                    task_id: &run.task_id,
                    run_id: &run.id,
                    at: &at,
                    // Codex doesn't say how big the context was: it's the latest count.
                    tokens: pre.or(before.as_ref().map(|b| b.tokens)),
                    post_tokens: post,
                    max_tokens: before.as_ref().and_then(|b| b.max_tokens),
                    model: before.as_ref().and_then(|b| b.model.as_deref()),
                    source,
                    duration_ms: meta.and_then(|m| i64_flat(&m.duration_ms)),
                },
            )
        })?;
        let Some(tokens) = post.filter(|t| *t >= 0) else {
            return Ok(());
        };
        self.db.tx(|tx| compacted_turn(tx, &run.id, tokens))?;
        self.set_tokens(&run.task_id, tokens, None)?;
        self.forget(&run.task_id);
        Ok(())
    }

    /// The end of one of the agent's turns: the context it started from (its first request) and leaves, and what the
    /// turn cost, as a `context_stats` row. Only for a turn the model answered, and never a `/compact`'s.
    pub fn record_turn(&self, run: &RunRow, cost_usd: Option<f64>) -> Result<(), MeterError> {
        if run.kind == RunKind::Compact {
            return Ok(());
        }
        self.forget(&run.task_id);
        let Some((start, Some(end))) = self.db.tx(|tx| take_turn(tx, &run.id))? else {
            return Ok(());
        };
        let ctx = self.current(&run.task_id)?;
        let at = (self.now)();
        self.db.tx(|tx| {
            insert_turn(
                tx,
                &TurnStat {
                    task_id: &run.task_id,
                    run_id: &run.id,
                    at: &at,
                    tokens: end,
                    start_tokens: start,
                    max_tokens: ctx.as_ref().and_then(|c| c.max_tokens),
                    model: ctx.as_ref().and_then(|c| c.model.as_deref()),
                    cost_usd,
                },
            )
        })?;
        Ok(())
    }

    /// A turn's `result`: the model's context window from its `modelUsage`, until a breakdown says it.
    pub fn on_result(&self, task: &str, line: &ResultLine) -> Result<(), MeterError> {
        let Some(mut cur) = self.current(task)? else {
            return Ok(());
        };
        if cur.max_tokens.is_some() {
            return Ok(());
        }
        let Some(Value::Object(models)) = &line.model_usage else {
            return Ok(());
        };
        let window_of = |m: &Value| u64_of(m.as_object().and_then(|o| o.get("contextWindow")));
        let window = match cur.model.as_ref().and_then(|m| models.get(m)) {
            Some(m) => window_of(m),
            // Otherwise the biggest: subagents may have run on smaller models.
            None => models.values().filter_map(window_of).max(),
        };
        let Some(window) = window else {
            return Ok(());
        };
        cur.max_tokens = Some(window);
        self.save(task, Some(cur), None)
    }

    /// The line that asks the agent for its context's (summary) breakdown, for the run's input.
    pub fn request_line(&self) -> String {
        let id = format!("{REQUEST_PREFIX}{}", uuid::Uuid::new_v4());
        let line = json!({"type": "control_request", "request_id": id, "request": {"subtype": "get_context_usage", "detail": "summary"}});
        serde_json::to_string(&line).unwrap_or_default()
    }

    /// A `control_response`: the breakdown, if it answers `request_line`'s request. Whether it was one of those.
    pub fn on_control_response(
        &self,
        task: &str,
        line: &ControlResponseLine,
    ) -> Result<bool, MeterError> {
        let r = &line.response;
        if !r
            .request_id
            .as_deref()
            .is_some_and(|id| id.starts_with(REQUEST_PREFIX))
        {
            return Ok(false);
        }
        // Claude Code versions without it say so; the token count still works.
        if r.subtype != "success" {
            return Ok(true);
        }
        let Some(Value::Object(resp)) = &r.response else {
            return Ok(true);
        };
        // The board draws its own grid from the categories.
        let detail: Map<String, Value> = resp
            .iter()
            .filter(|(k, _)| k.as_str() != "gridRows")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let at = (self.now)();
        let old = self.current(task)?;
        let mut ctx = old.clone().unwrap_or_else(|| fresh(&at));
        if let Some(total) = u64_of(detail.get("totalTokens")) {
            ctx.tokens = total;
        }
        ctx.max_tokens =
            u64_of(detail.get("maxTokens")).or(old.as_ref().and_then(|o| o.max_tokens));
        ctx.compact_at = if detail.get("isAutoCompactEnabled") == Some(&Value::Bool(false)) {
            None
        } else {
            u64_of(detail.get("autoCompactThreshold"))
        };
        if let Some(Value::String(m)) = detail.get("model") {
            ctx.model = Some(m.clone());
        }
        ctx.updated_at = at.clone();
        ctx.detail_at = Some(at);
        let text = serde_json::to_string(&Value::Object(detail)).unwrap_or_default();
        self.save(task, Some(ctx), Some(Some(&text)))?;
        Ok(true)
    }

    /// Forget the session's context, when the thread starts a new one.
    pub fn clear(&self, task: &str) -> Result<(), MeterError> {
        self.save(task, None, Some(None))
    }

    /// `clear` in the caller's transaction (`/new`'s).
    pub fn clear_in(&self, tx: &mut Tx<'_>, task: &str) -> Result<(), MeterError> {
        self.forget(task);
        save_in(tx, task, None, Some(None), &(self.now)())
    }

    /// For `tasks.context`.
    pub fn get(&self, task: &str) -> Result<ContextView, MeterError> {
        self.db.read(|c| {
            let t = huntaway_board::tasks::repo::get(c, task)?
                .ok_or_else(|| MeterError::TaskNotFound(task.into()))?;
            let raw = detail(c, task)?;
            Ok(ContextView {
                context: t.context,
                detail: raw
                    .and_then(|r| huntaway_store::json_text::from_str(&r).ok())
                    .unwrap_or(Value::Null),
            })
        })
    }
}

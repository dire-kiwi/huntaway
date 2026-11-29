//! The tokens of the board's own model calls that are not runs (agents/SideCalls.ts; huntaway's
//! agent/tokens/calls.ts), in `call_usage`: task titles ([`crate::titles`]) and the prompts that restart 5-hour
//! windows. Each call is counted as it ends, from what its reply says it used, and sent as telemetry's `side_call`
//! (6.9).

use std::sync::Arc;

use huntaway_platform::db::Db;
use rusqlite::params;
use rusqlite::types::Value as SqlValue;

use super::calls::Spent;
use super::counts::split_columns;
use super::repo::sql_number;

/// What a side call was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Title,
    Window,
}

impl Purpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Purpose::Title => "title",
            Purpose::Window => "window",
        }
    }
}

pub struct SideCalls {
    db: Arc<Db>,
}

impl SideCalls {
    pub fn new(db: Arc<Db>) -> SideCalls {
        SideCalls { db }
    }

    /// Keep what a call for `purpose` used, for task `task` or with config `config`: a row for each model it used,
    /// which share the call's id. Nothing for a model that used nothing, nor for a task deleted while the call ran.
    /// Logs rather than fails: the call's own work is done.
    pub fn record(
        &self,
        purpose: Purpose,
        task: Option<&str>,
        config: Option<&str>,
        spent: &Spent,
    ) {
        let at = huntaway_store::columns::now_timestamp();
        // The call's rows (one for each model) share it, so they're counted as one call.
        let call_id = uuid::Uuid::new_v4().to_string();
        for (model, n) in &spent.models {
            if !(n.total() > 0.0 || n.cost > 0.0) {
                continue;
            }
            let (one_hour, five_minutes) = split_columns(&spent.runtime, n);
            let cost = if spent.runtime == "claude" {
                SqlValue::Real(n.cost)
            } else {
                SqlValue::Null
            };
            let done = self.db.tx(|tx| {
                tx.execute(
                    "INSERT INTO call_usage (at, purpose, task_id, config_id, model, runtime, input_tokens, output_tokens, cache_read_tokens,
              cache_write_tokens, reasoning_tokens, cost_usd, call_id, cache_write_1h_tokens, cache_write_5m_tokens)
            SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15
            WHERE ?3 IS NULL OR EXISTS (SELECT 1 FROM tasks WHERE id = ?3)",
                    params![
                        at,
                        purpose.as_str(),
                        task,
                        config,
                        model,
                        spent.runtime,
                        sql_number(n.input),
                        sql_number(n.output),
                        sql_number(n.cache_read),
                        sql_number(n.cache_write),
                        sql_number(n.reasoning),
                        cost,
                        call_id,
                        one_hour.map_or(SqlValue::Null, sql_number),
                        five_minutes.map_or(SqlValue::Null, sql_number),
                    ],
                )
            });
            if let Err(e) = done {
                tracing::warn!(
                    module = "tokens",
                    "tokens: purpose={} keeping a model call's tokens: {e}",
                    purpose.as_str()
                );
            }
            // 6.9: telemetry's `side_call`: a task's call with its task, a config's with the first profile that sends
            // and has it.
            if let Some(t) = self.db.telemetry() {
                use huntaway_platform::telemetry::{js_num, row};
                let r = row(serde_json::json!({
                    "ts": at, "event": "side_call", "kind": purpose.as_str(), "runtime": spent.runtime, "model": model,
                    "input_tokens": js_num(n.input), "output_tokens": js_num(n.output),
                    "cache_read_tokens": js_num(n.cache_read), "cache_write_tokens": js_num(n.cache_write),
                    "reasoning_tokens": js_num(n.reasoning),
                    "cost_usd": js_num(if spent.runtime == "claude" { n.cost } else { 0.0 }),
                }));
                match (task, config) {
                    (Some(task), _) => t.task_event(task, r),
                    (None, Some(config)) => t.config_event(config, r),
                    _ => {}
                }
            }
        }
    }
}

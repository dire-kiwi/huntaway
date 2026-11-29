//! The `mcp_calls` table (mcp/McpCallRepo.ts; docs/plan/inventory/03-mcp.md 3): every board call, recorded `executing`
//! before it runs and `done` with its result after, so a call runs at most once per call id. Statements only.
//!
//! `find` and `begin` give their error: a call the board cannot record is not run, and the agent is told so.

use std::sync::Arc;

use huntaway_platform::db::Db;
use rusqlite::{OptionalExtension, params};

/// The id prefix of calls that came on a run's own output (Claude's `mcp_message`; Codex's dynamic tools).
pub const CONTROL_PREFIX: &str = "stdio:";

/// A call as recorded. `args` and `result` are JSON text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallRow {
    pub run_id: String,
    pub task_id: String,
    pub tool: String,
    pub args: String,
    pub status: String,
    pub result: Option<String>,
    pub error: Option<String>,
}

/// An executing call that came on a run's output, to be taken up again after a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCall {
    pub id: String,
    pub run_id: String,
    pub tool: String,
    pub args: String,
}

/// What a new call is recorded with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCall {
    pub id: String,
    pub run_id: String,
    pub task_id: String,
    pub tool: String,
    /// JSON text.
    pub args: String,
    pub created_at: String,
}

/// What the database said, down to SQLite's own words ("disk full").
pub fn sql_message(e: &rusqlite::Error) -> String {
    match e {
        rusqlite::Error::SqliteFailure(_, Some(m)) => m.clone(),
        e => e.to_string(),
    }
}

pub struct McpCallRepo {
    db: Arc<Db>,
}

impl McpCallRepo {
    pub fn new(db: Arc<Db>) -> McpCallRepo {
        McpCallRepo { db }
    }

    pub fn find(&self, id: &str) -> rusqlite::Result<Option<CallRow>> {
        self.db.read(|c| {
            c.query_row(
                "SELECT run_id, task_id, tool, args, status, result, error FROM mcp_calls WHERE id = ?1",
                [id],
                |r| {
                    Ok(CallRow {
                        run_id: r.get(0)?,
                        task_id: r.get(1)?,
                        tool: r.get(2)?,
                        args: r.get(3)?,
                        status: r.get(4)?,
                        result: r.get(5)?,
                        error: r.get(6)?,
                    })
                },
            )
            .optional()
        })
    }

    fn write(
        &self,
        call: &NewCall,
        status: &str,
        result: Option<&str>,
        error: Option<&str>,
    ) -> rusqlite::Result<()> {
        self.db.tx(|tx| {
            tx.execute(
                "INSERT INTO mcp_calls (id, run_id, task_id, tool, args, status, result, error, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(id) DO UPDATE SET status = excluded.status, result = excluded.result, error = excluded.error",
                params![call.id, call.run_id, call.task_id, call.tool, call.args, status, result, error, call.created_at],
            )?;
            Ok(())
        })
    }

    /// Records the call `executing` (a new row, or one found executing again).
    pub fn begin(&self, call: &NewCall) -> rusqlite::Result<()> {
        self.write(call, "executing", None, None)
    }

    /// Records the call `done` with its result (JSON text) or its error.
    pub fn finish(
        &self,
        call: &NewCall,
        result: Option<&str>,
        error: Option<&str>,
    ) -> rusqlite::Result<()> {
        self.write(call, "done", result, error)
    }

    /// Calls that came on the output of a run that has not exited and are recorded `executing`, of one run or of all.
    pub fn open_on_output(&self, run: Option<&str>) -> Vec<OpenCall> {
        let found = self.db.read(|c| {
            let mut s = c.prepare(
                "SELECT m.id, m.run_id, m.tool, m.args FROM mcp_calls m JOIN runs r ON r.id = m.run_id
                 WHERE m.status = 'executing' AND substr(m.id, 1, ?1) = ?2 AND r.status != 'exited'
                   AND (?3 IS NULL OR m.run_id = ?3)
                 ORDER BY m.created_at, m.id",
            )?;
            let rows = s.query_map(params![CONTROL_PREFIX.len() as i64, CONTROL_PREFIX, run], |r| {
                Ok(OpenCall {
                    id: r.get(0)?,
                    run_id: r.get(1)?,
                    tool: r.get(2)?,
                    args: r.get(3)?,
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        });
        found.unwrap_or_else(|e| {
            tracing::error!("reading the board calls left executing: {e}");
            Vec::new()
        })
    }

    fn status(&self, sql: &str, args: &[&dyn rusqlite::ToSql]) -> Option<String> {
        self.db
            .read(|c| c.query_row(sql, args, |r| r.get::<_, String>(0)).optional())
            .unwrap_or_else(|e| {
                tracing::error!("reading a board call's prompt: {e}");
                None
            })
    }

    /// The status of the prompt an approval rule raised for the call (`permission_requests`, kind `tool` with a rule).
    pub fn ruled_prompt(&self, id: &str) -> Option<String> {
        self.status(
            "SELECT status FROM permission_requests WHERE call_id = ?1 AND kind = 'tool' AND rule IS NOT NULL LIMIT 1",
            &[&id],
        )
    }

    /// The status of the approval of `kind` the call asked for, if any.
    pub fn approval(&self, id: &str, kind: &str) -> Option<String> {
        self.status(
            "SELECT status FROM permission_requests WHERE call_id = ?1 AND kind = ?2 LIMIT 1",
            &[&id, &kind],
        )
    }

    /// Deletes up to `batch` calls made before `before` whose run is gone or exited before then; how many.
    pub fn prune(&self, before: &str, batch: i64) -> usize {
        self.db
            .tx(|tx| {
                tx.execute(
                    "DELETE FROM mcp_calls WHERE rowid IN (
                       SELECT m.rowid FROM mcp_calls m LEFT JOIN runs r ON r.id = m.run_id
                       WHERE m.created_at < ?1 AND (r.id IS NULL OR (r.status = 'exited' AND COALESCE(r.ended_at, r.created_at) < ?1))
                       LIMIT ?2)",
                    params![before, batch],
                )
            })
            .unwrap_or_else(|e| {
                tracing::error!("pruning board calls: {e}");
                0
            })
    }
}

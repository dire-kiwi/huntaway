//! `runs` and `run_grants`: one agent process working on one thread, and the worktrees a set's lead's run was given
//! (`RunRepo`, apps/server/src/runs/RunRepo.ts and Run.ts; docs/plan/07-agents.md, The run). Statements only, so each
//! may run inside the caller's transaction. The token columns (`usage_*`) are `Tokens`' and are neither read nor written
//! here, as `Run` leaves them out.

use rusqlite::types::ToSql;
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::text_enum;
use crate::Result;
use crate::columns::bit;

text_enum! {
    /// `preparing` (registered, being set up) → `running` (the shim has started it) → `exited`: the `status` column.
    RunPhase { Preparing = "preparing", Running = "running", Exited = "exited" }
}

text_enum! {
    /// `none`; `requested` (a stop was asked and its turn hasn't ended); `interrupted` (the interrupted turn ended).
    StopState { None = "none", Requested = "requested", Interrupted = "interrupted" }
}

text_enum! {
    /// `prompt` (a message), `compact` (`/compact`: takes no input, never moves the card), `review` (a reviewer's run).
    RunKind { Prompt = "prompt", Compact = "compact", Review = "review" }
}

/// A `runs` row as `Run` reads it (`status AS phase`), every column but the `usage_*` ones, in `Run`'s order.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRow {
    /// Order of starting: "a later run" is a higher seq.
    pub seq: i64,
    pub id: String,
    pub task_id: String,
    pub kind: RunKind,
    pub phase: RunPhase,
    /// Bytes of `out.jsonl` applied.
    pub out_offset: i64,
    pub stop: StopState,
    /// `stop-<uuid>`: the latest stop's id, also its interrupt's `request_id`.
    pub stop_id: Option<String>,
    /// Its last turn has ended and nothing has started another.
    pub between_turns: bool,
    /// At least one turn ended.
    pub saw_result: bool,
    /// The error of the last turn's result (None: it was fine).
    pub result_error: Option<String>,
    /// The agent asked the user something: the run ends in Needs attention with it.
    pub attention: Option<String>,
    /// The agent called `finish_work`.
    pub finished: bool,
    pub session_id: Option<String>,
    /// The session's running total at its last result ([`add_cost`]).
    pub session_cost: Option<f64>,
    /// What this run added.
    pub cost_usd: f64,
    /// The config folder it was started with ("" for the agent's default).
    pub config_dir: Option<String>,
    /// Effort as given to the agent ("" for its default).
    pub effort: Option<String>,
    /// Codex: this run gave the new session the board's tools as dynamic tools.
    pub board_tools: bool,
    /// Claude: its session works in Code Mode (HE-107).
    pub code_mode: bool,
    /// Claude: the uuid of the latest top-level message; Codex: the current turn's id.
    pub agent_at: Option<String>,
    /// The thread write its current turn started with.
    pub write_no: Option<i64>,
    pub turn_start_tokens: Option<i64>,
    pub turn_tokens: Option<i64>,
    /// The hops of the message its current turn took in last.
    pub hops: i64,
    pub created_at: String,
    pub ended_at: Option<String>,
}

impl RunRow {
    /// It hasn't exited: it is being prepared, or its agent is (or may be) working (`isLive`).
    pub fn is_live(&self) -> bool {
        self.phase != RunPhase::Exited
    }

    /// It may take a message as it works: live and not a compaction (`acceptsInput`). Whether its agent still reads
    /// input is the folder's to say.
    pub fn accepts_input(&self) -> bool {
        self.is_live() && self.kind != RunKind::Compact
    }

    pub fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(RunRow {
            seq: row.get("seq")?,
            id: row.get("id")?,
            task_id: row.get("task_id")?,
            kind: row.get("kind")?,
            phase: row.get("phase")?,
            out_offset: row.get("out_offset")?,
            stop: row.get("stop")?,
            stop_id: row.get("stop_id")?,
            between_turns: bit(row, "between_turns")?,
            saw_result: bit(row, "saw_result")?,
            result_error: row.get("result_error")?,
            attention: row.get("attention")?,
            finished: bit(row, "finished")?,
            session_id: row.get("session_id")?,
            session_cost: row.get("session_cost")?,
            cost_usd: row.get("cost_usd")?,
            config_dir: row.get("config_dir")?,
            effort: row.get("effort")?,
            board_tools: bit(row, "board_tools")?,
            code_mode: bit(row, "code_mode")?,
            agent_at: row.get("agent_at")?,
            write_no: row.get("write_no")?,
            turn_start_tokens: row.get("turn_start_tokens")?,
            turn_tokens: row.get("turn_tokens")?,
            hops: row.get("hops")?,
            created_at: row.get("created_at")?,
            ended_at: row.get("ended_at")?,
        })
    }
}

/// The columns `Run` reads, `status` as `phase`.
const SELECT: &str = "SELECT seq, id, task_id, kind, status AS phase, out_offset, stop, stop_id, between_turns, saw_result,
  result_error, attention, finished, session_id, session_cost, cost_usd, config_dir, effort, board_tools, code_mode,
  agent_at, write_no, turn_start_tokens, turn_tokens, hops, created_at, ended_at FROM runs";

/// A new run, inserted `preparing`.
#[derive(Debug, Clone, PartialEq)]
pub struct NewRun {
    pub id: String,
    pub task_id: String,
    pub kind: RunKind,
    /// The hops of the message it starts with.
    pub hops: i64,
    pub created_at: String,
}

/// The progress columns a write may set (`RunColumns`); a None field is left as it is. A nullable column's
/// `Some(None)` writes NULL.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RunColumns {
    pub stop: Option<StopState>,
    pub stop_id: Option<Option<String>>,
    pub between_turns: Option<bool>,
    pub saw_result: Option<bool>,
    pub result_error: Option<Option<String>>,
    pub attention: Option<Option<String>>,
    pub finished: Option<bool>,
    pub session_id: Option<Option<String>>,
    pub config_dir: Option<Option<String>>,
    pub effort: Option<Option<String>>,
    pub board_tools: Option<bool>,
    pub code_mode: Option<bool>,
    pub agent_at: Option<Option<String>>,
    pub write_no: Option<Option<i64>>,
    pub turn_start_tokens: Option<Option<i64>>,
    pub turn_tokens: Option<Option<i64>>,
    pub out_offset: Option<i64>,
    pub hops: Option<i64>,
}

impl RunColumns {
    /// The columns set, with their values as SQLite stores them (booleans as 0/1).
    fn set(&self) -> Vec<(&'static str, Box<dyn ToSql + '_>)> {
        let mut out: Vec<(&'static str, Box<dyn ToSql + '_>)> = Vec::new();
        macro_rules! col {
            ($name:ident) => {
                if let Some(v) = &self.$name {
                    out.push((stringify!($name), Box::new(v)));
                }
            };
        }
        macro_rules! flag {
            ($name:ident) => {
                if let Some(v) = self.$name {
                    out.push((stringify!($name), Box::new(i64::from(v))));
                }
            };
        }
        col!(stop);
        col!(stop_id);
        flag!(between_turns);
        flag!(saw_result);
        col!(result_error);
        col!(attention);
        flag!(finished);
        col!(session_id);
        col!(config_dir);
        col!(effort);
        flag!(board_tools);
        flag!(code_mode);
        col!(agent_at);
        col!(write_no);
        col!(turn_start_tokens);
        col!(turn_tokens);
        col!(out_offset);
        col!(hops);
        out
    }
}

/// Inserts a run `preparing` and reads it back (`RunRepo.insert`).
pub fn insert(conn: &Connection, run: &NewRun) -> Result<RunRow> {
    conn.prepare_cached(
        "INSERT INTO runs (id, task_id, kind, status, hops, created_at) VALUES (?1, ?2, ?3, 'preparing', ?4, ?5)",
    )?
    .execute(params![run.id, run.task_id, run.kind, run.hops, run.created_at])?;
    get(conn, &run.id)?.ok_or_else(|| rusqlite::Error::QueryReturnedNoRows.into())
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<RunRow>> {
    Ok(conn
        .prepare_cached(&format!("{SELECT} WHERE id = ?1"))?
        .query_row([id], RunRow::from_row)
        .optional()?)
}

/// The runs that haven't exited, in the order they started (`RunRepo.active`).
pub fn active(conn: &Connection) -> Result<Vec<RunRow>> {
    let mut statement =
        conn.prepare_cached(&format!("{SELECT} WHERE status != 'exited' ORDER BY seq"))?;
    let rows = statement
        .query_map([], RunRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn exists(conn: &Connection, sql: &str, params: &[&dyn ToSql]) -> Result<bool> {
    let found: i64 = conn.prepare_cached(sql)?.query_row(params, |r| r.get(0))?;
    Ok(found != 0)
}

/// Whether a run of the task hasn't exited (`hasActive`).
pub fn has_active(conn: &Connection, task_id: &str) -> Result<bool> {
    exists(
        conn,
        "SELECT EXISTS(SELECT 1 FROM runs WHERE task_id = ?1 AND status != 'exited') AS found",
        &[&task_id],
    )
}

/// The task's latest run, of `kind` if given (`latest`).
pub fn latest(conn: &Connection, task_id: &str, kind: Option<RunKind>) -> Result<Option<RunRow>> {
    Ok(conn
        .prepare_cached(&format!(
            "{SELECT} WHERE task_id = ?1 AND (?2 IS NULL OR kind = ?2) ORDER BY seq DESC LIMIT 1"
        ))?
        .query_row(params![task_id, kind], RunRow::from_row)
        .optional()?)
}

/// Whether a run of the same task has started since `run` (`laterThan`): the latest run's start and end set the
/// task's running state and column.
pub fn later_than(conn: &Connection, run: &RunRow) -> Result<bool> {
    exists(
        conn,
        "SELECT EXISTS(SELECT 1 FROM runs WHERE task_id = ?1 AND seq > ?2) AS found",
        &[&run.task_id, &run.seq],
    )
}

/// What the first run of the task's conversation `session` was started with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStart {
    pub id: String,
    pub config_dir: Option<String>,
    pub board_tools: bool,
    pub code_mode: bool,
}

/// The first run of the task's conversation `session` (`firstOfSession`, `sessionStartedBy`): its folder
/// (`sessionConfigDir`, None when not known), Code Mode (`sessionCodeMode`) and board tools (`sessionBoardTools`).
pub fn session_start(
    conn: &Connection,
    task_id: &str,
    session: &str,
) -> Result<Option<SessionStart>> {
    Ok(conn
        .prepare_cached(
            "SELECT id, config_dir, board_tools, code_mode FROM runs WHERE task_id = ?1 AND session_id = ?2 ORDER BY seq LIMIT 1",
        )?
        .query_row([task_id, session], |row| {
            Ok(SessionStart {
                id: row.get("id")?,
                config_dir: row.get("config_dir")?,
                board_tools: row.get::<_, i64>("board_tools")? == 1,
                code_mode: row.get::<_, i64>("code_mode")? == 1,
            })
        })
        .optional()?)
}

/// Adds what the run's agent has cost since it last said, from `total` (a Claude `result`'s `total_cost_usd` in
/// `session`), and returns that (`addCost`). The run is charged the increase over the session's last total, the run's
/// own or else its task's latest earlier run's in that session. A new session starts from nothing, as does one whose
/// total went down in a result that `counted` the model's use; a lower total in one that didn't charges nothing. Read
/// and written together: call it inside a transaction.
pub fn add_cost(
    conn: &Connection,
    run_id: &str,
    session: Option<&str>,
    total: f64,
    counted: bool,
) -> Result<f64> {
    let before: Option<f64> = conn
        .prepare_cached(
            "SELECT o.session_cost FROM runs r JOIN runs o ON o.task_id = r.task_id AND o.seq <= r.seq
              WHERE r.id = ?1 AND o.session_cost IS NOT NULL AND (o.session_id = ?2 OR (o.id = r.id AND ?2 IS NULL))
              ORDER BY o.seq DESC LIMIT 1",
        )?
        .query_row(params![run_id, session], |r| r.get(0))
        .optional()?;
    if let Some(b) = before
        && b > total
        && !counted
    {
        return Ok(0.0);
    }
    let cost = match before {
        Some(b) if b <= total => total - b,
        _ => total,
    };
    conn.prepare_cached(
        "UPDATE runs SET cost_usd = cost_usd + ?1, session_id = COALESCE(?2, session_id), session_cost = ?3 WHERE id = ?4",
    )?
    .execute(params![cost, session, total, run_id])?;
    Ok(cost)
}

/// Sets progress columns (`update`); nothing when none is given.
pub fn update(conn: &Connection, run_id: &str, columns: &RunColumns) -> Result<()> {
    let set = columns.set();
    if set.is_empty() {
        return Ok(());
    }
    let assignments: Vec<String> = set
        .iter()
        .enumerate()
        .map(|(i, (name, _))| format!("{name} = ?{}", i + 2))
        .collect();
    let sql = format!("UPDATE runs SET {} WHERE id = ?1", assignments.join(", "));
    let mut values: Vec<&dyn ToSql> = vec![&run_id];
    values.extend(set.iter().map(|(_, v)| v.as_ref() as &dyn ToSql));
    conn.prepare_cached(&sql)?.execute(values.as_slice())?;
    Ok(())
}

/// Bytes of `out.jsonl` applied, with the progress columns the line set, in one statement (`saveOffset`).
pub fn save_offset(
    conn: &Connection,
    run_id: &str,
    offset: i64,
    columns: Option<&RunColumns>,
) -> Result<i64> {
    match columns {
        None => {
            conn.prepare_cached("UPDATE runs SET out_offset = ?1 WHERE id = ?2")?
                .execute(params![offset, run_id])?;
        }
        Some(c) => update(
            conn,
            run_id,
            &RunColumns {
                out_offset: Some(offset),
                ..c.clone()
            },
        )?,
    }
    Ok(offset)
}

pub fn set_phase(conn: &Connection, run_id: &str, phase: RunPhase) -> Result<()> {
    conn.prepare_cached("UPDATE runs SET status = ?1 WHERE id = ?2")?
        .execute(params![phase, run_id])?;
    Ok(())
}

/// A live run between turns is in a turn again (`startTurn`): false when it wasn't between turns.
pub fn start_turn(conn: &Connection, run_id: &str) -> Result<bool> {
    let changed = conn
        .prepare_cached(
            "UPDATE runs SET between_turns = 0 WHERE id = ?1 AND between_turns = 1 AND status != 'exited' RETURNING id",
        )?
        .query_map([run_id], |r| r.get::<_, String>(0))?
        .count();
    Ok(changed > 0)
}

/// Records the run as exited at `at` (`end`): false when it had already ended.
pub fn end(conn: &Connection, run_id: &str, at: &str) -> Result<bool> {
    let changed = conn
        .prepare_cached(
            "UPDATE runs SET status = 'exited', ended_at = ?1 WHERE id = ?2 AND status != 'exited' RETURNING id",
        )?
        .query_map([at, run_id], |r| r.get::<_, String>(0))?
        .count();
    Ok(changed > 0)
}

/// The tasks whose conversation has been idle since `idle_since` but not since before `not_before` (`idleSessions`:
/// what idle-session compaction compacts).
pub fn idle_sessions(conn: &Connection, idle_since: &str, not_before: &str) -> Result<Vec<String>> {
    let mut statement = conn.prepare_cached(
        "SELECT t.id FROM tasks t JOIN runs r ON r.id = (SELECT id FROM runs WHERE task_id = t.id ORDER BY seq DESC LIMIT 1)
            WHERE t.session_id IS NOT NULL AND t.running = 0 AND t.status != 'done' AND t.last_activity_at <= ?1
              AND NOT (t.merging = 1 AND t.status = 'ready_for_merge')
              AND (t.review IS NULL OR json_extract(t.review, '$.state') IS NOT 'running')
              AND (t.project_id IS NULL OR t.project_id NOT IN (SELECT id FROM projects WHERE archived_at IS NOT NULL))
              AND r.kind = 'prompt' AND r.status = 'exited' AND r.ended_at <= ?1 AND r.ended_at > ?2",
    )?;
    let rows = statement
        .query_map([idle_since, not_before], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// The tasks marked running with no run that hasn't exited, oldest first (`idleRunning`): their last run ended as the
/// server stopped.
pub fn idle_running(conn: &Connection) -> Result<Vec<String>> {
    let mut statement = conn.prepare_cached(
        "SELECT t.id FROM tasks t WHERE t.running = 1
          AND NOT EXISTS (SELECT 1 FROM runs r WHERE r.task_id = t.id AND r.status != 'exited') ORDER BY t.created_at",
    )?;
    let rows = statement
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// The run took in the messages of these automation runs, so they are its for their cost (`chargeAutomationRuns`).
pub fn charge_automation_runs(
    conn: &Connection,
    run_id: &str,
    automation_runs: &[String],
) -> Result<()> {
    if automation_runs.is_empty() {
        return Ok(());
    }
    let marks: Vec<String> = (2..automation_runs.len() + 2)
        .map(|i| format!("?{i}"))
        .collect();
    let sql = format!(
        "UPDATE automation_runs SET agent_run_id = ?1 WHERE id IN ({})",
        marks.join(", ")
    );
    let mut values: Vec<&dyn ToSql> = vec![&run_id];
    values.extend(automation_runs.iter().map(|id| id as &dyn ToSql));
    conn.prepare(&sql)?.execute(values.as_slice())?;
    Ok(())
}

/// HE-118: the run is given the worktree of `task_id` (a set's follower's) while it is live (`grant`).
pub fn grant(conn: &Connection, run_id: &str, task_id: &str) -> Result<()> {
    conn.prepare_cached("INSERT OR IGNORE INTO run_grants (run_id, task_id) VALUES (?1, ?2)")?
        .execute([run_id, task_id])?;
    Ok(())
}

/// The tasks whose worktrees the run was given, in the order they were (`granted`).
pub fn granted(conn: &Connection, run_id: &str) -> Result<Vec<String>> {
    let mut statement =
        conn.prepare_cached("SELECT task_id FROM run_grants WHERE run_id = ?1 ORDER BY rowid")?;
    let rows = statement
        .query_map([run_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

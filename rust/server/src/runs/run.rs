//! A run and its row.

use rusqlite::{Connection, ToSql, params};
use serde::Deserialize;

use crate::error::{Res, defect};
use crate::platform::changes::ReviewOutcome;
use crate::platform::row::{Cols, Rows};

macro_rules! words {
    ($(#[$about:meta])* $name:ident { $($(#[$one:meta])* $variant:ident = $word:literal),+ $(,)? }) => {
        $(#[$about])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
        pub enum $name { $($(#[$one])* #[serde(rename = $word)] $variant),+ }
        impl $name {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $word),+ }
            }
        }
        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                Ok(self.as_str().into())
            }
        }
    };
}

words!(Phase { #[default] Preparing = "preparing", Running = "running", Exited = "exited" });
words!(
    /// `Requested` until the agent ends the turn it was asked to stop, and `Interrupted` from then on.
    Stop { #[default] None = "none", Requested = "requested", Interrupted = "interrupted" }
);
words!(Kind { #[default] Prompt = "prompt", Compact = "compact", Review = "review" });

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Run {
    pub seq: i64,
    pub id: String,
    pub task_id: String,
    pub kind: Kind,
    pub phase: Phase,
    /// How much of its output was taken in, in bytes.
    pub out_offset: u64,
    pub stop: Stop,
    pub stop_id: Option<String>,
    pub between_turns: bool,
    pub saw_result: bool,
    pub result_error: Option<String>,
    /// What it asked the user for, which its task needs attention for once it ends.
    pub attention: Option<String>,
    /// Whether its agent said its work is done.
    pub finished: bool,
    pub session_id: Option<String>,
    pub session_cost: Option<f64>,
    pub cost_usd: f64,
    pub config_dir: Option<String>,
    pub effort: Option<String>,
    pub board_tools: bool,
    pub code_mode: bool,
    pub agent_at: Option<String>,
    pub write_no: Option<i64>,
    pub turn_start_tokens: Option<i64>,
    pub turn_tokens: Option<i64>,
    /// How many agents' messages led to it: a chain of agents messaging each other ends somewhere.
    pub hops: i64,
    pub created_at: String,
    pub ended_at: Option<String>,
}

impl Run {
    pub fn is_live(&self) -> bool {
        self.phase != Phase::Exited
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Ok,
    Cancelled,
    Failed(String),
}
impl From<Outcome> for ReviewOutcome {
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Ok => Self::Ok,
            Outcome::Cancelled => Self::Cancelled,
            Outcome::Failed(why) => Self::Failed(why),
        }
    }
}

const COLUMNS: &str = "seq, id, task_id, kind, status AS phase, out_offset, stop, stop_id, between_turns, saw_result, result_error, attention, finished,
  session_id, session_cost, cost_usd, config_dir, effort, board_tools, code_mode, agent_at, write_no, turn_start_tokens, turn_tokens, hops, created_at, ended_at";

fn wanted(c: &Connection, rest: &str, with: impl rusqlite::Params) -> Res<Vec<Run>> {
    c.rows(&format!("SELECT {COLUMNS} FROM runs WHERE {rest}"), with)
}
fn first(c: &Connection, rest: &str, with: impl rusqlite::Params) -> Res<Option<Run>> {
    Ok(wanted(c, rest, with)?.into_iter().next())
}

pub fn insert(c: &Connection, id: &str, task: &str, kind: Kind, hops: i64, at: &str) -> Res<Run> {
    c.run("INSERT INTO runs (id, task_id, kind, status, hops, created_at) VALUES (?, ?, ?, 'preparing', ?, ?)", params![id, task, kind, hops, at])?;
    get(c, id)?.ok_or_else(|| defect(format!("run {id} was not inserted")))
}
pub fn get(c: &Connection, id: &str) -> Res<Option<Run>> {
    first(c, "id = ?", [id])
}
pub fn active(c: &Connection) -> Res<Vec<Run>> {
    wanted(c, "status != 'exited' ORDER BY seq", [])
}
pub fn has_active(c: &Connection, task: &str) -> Res<bool> {
    Ok(c.count("SELECT EXISTS(SELECT 1 FROM runs WHERE task_id = ? AND status != 'exited')", [task])? == 1)
}
pub fn latest(c: &Connection, task: &str) -> Res<Option<Run>> {
    first(c, "task_id = ? ORDER BY seq DESC LIMIT 1", [task])
}
pub fn latest_of(c: &Connection, task: &str, kind: Kind) -> Res<Option<Run>> {
    first(c, "task_id = ? AND kind = ? ORDER BY seq DESC LIMIT 1", params![task, kind])
}
pub fn live(c: &Connection, task: &str) -> Res<Option<Run>> {
    Ok(latest(c, task)?.filter(Run::is_live))
}
pub fn later_than(c: &Connection, run: &Run) -> Res<bool> {
    Ok(c.count("SELECT EXISTS(SELECT 1 FROM runs WHERE task_id = ? AND seq > ?)", params![run.task_id, run.seq])? == 1)
}
/// The run a conversation began in.
pub fn session_start(c: &Connection, task: &str, session: &str) -> Res<Option<Run>> {
    first(c, "task_id = ? AND session_id = ? ORDER BY seq LIMIT 1", [task, session])
}

/// Adds a turn's cost, of which the agent tells the session's sum so far: what of it is new.
pub fn add_cost(c: &Connection, run: &str, session: Option<&str>, total: f64, counted: bool) -> Res<f64> {
    let before: Option<f64> = c.one(
        "SELECT o.session_cost FROM runs r JOIN runs o ON o.task_id = r.task_id AND o.seq <= r.seq
          WHERE r.id = ?1 AND o.session_cost IS NOT NULL AND (o.session_id = ?2 OR (o.id = r.id AND ?2 IS NULL)) ORDER BY o.seq DESC LIMIT 1",
        params![run, session],
    )?;
    if before.is_some_and(|b| b > total) && !counted {
        return Ok(0.0);
    }
    let cost = before.filter(|b| *b <= total).map_or(total, |b| total - b);
    c.run(
        "UPDATE runs SET cost_usd = cost_usd + ?2, session_id = COALESCE(?3, session_id), session_cost = ?4 WHERE id = ?1",
        params![run, cost, session, total],
    )?;
    Ok(cost)
}

pub fn update(c: &Connection, run: &str, cols: &Cols) -> Res<()> {
    if !cols.is_empty() {
        c.update("runs", run, cols)?;
    }
    Ok(())
}
pub fn save_offset(c: &Connection, run: &str, offset: u64) -> Res<()> {
    update(c, run, &Cols::new().set("out_offset", i64::try_from(offset).unwrap_or(i64::MAX)))
}
pub fn set_phase(c: &Connection, run: &str, phase: Phase) -> Res<()> {
    update(c, run, &Cols::new().set("status", phase))
}
/// Whether a turn started: not while one goes on, or once the run ended.
pub fn start_turn(c: &Connection, run: &str) -> Res<bool> {
    Ok(c.run("UPDATE runs SET between_turns = 0 WHERE id = ? AND between_turns = 1 AND status != 'exited'", [run])? > 0)
}
/// Whether this ended it.
pub fn end(c: &Connection, run: &str, at: &str) -> Res<bool> {
    Ok(c.run("UPDATE runs SET status = 'exited', ended_at = ? WHERE id = ? AND status != 'exited'", [at, run])? > 0)
}

/// The tasks whose conversation has been idle for a while, but not since before `not_before`.
pub fn idle_sessions(c: &Connection, since: &str, not_before: &str) -> Res<Vec<String>> {
    c.list(
        "SELECT t.id FROM tasks t JOIN runs r ON r.id = (SELECT id FROM runs WHERE task_id = t.id ORDER BY seq DESC LIMIT 1)
          WHERE t.session_id IS NOT NULL AND t.running = 0 AND t.status != 'done' AND t.last_activity_at <= ?1
            AND NOT (t.merging = 1 AND t.status = 'ready_for_merge')
            AND (t.review IS NULL OR json_extract(t.review, '$.state') IS NOT 'running')
            AND (t.project_id IS NULL OR t.project_id NOT IN (SELECT id FROM projects WHERE archived_at IS NOT NULL))
            AND r.kind = 'prompt' AND r.status = 'exited' AND r.ended_at <= ?1 AND r.ended_at > ?2",
        [since, not_before],
    )
}
/// The tasks that say an agent works on them, where none does.
pub fn idle_running(c: &Connection) -> Res<Vec<String>> {
    c.list(
        "SELECT t.id FROM tasks t WHERE t.running = 1 AND NOT EXISTS (SELECT 1 FROM runs r WHERE r.task_id = t.id AND r.status != 'exited') ORDER BY t.created_at",
        [],
    )
}

pub fn charge_automation_runs(c: &Connection, run: &str, automation_runs: &[String]) -> Res<()> {
    automation_runs.iter().try_for_each(|a| c.run("UPDATE automation_runs SET agent_run_id = ? WHERE id = ?", [run, a]).map(drop))
}
pub fn grant(c: &Connection, run: &str, task: &str) -> Res<()> {
    c.run("INSERT OR IGNORE INTO run_grants (run_id, task_id) VALUES (?, ?)", [run, task]).map(drop)
}
pub fn granted(c: &Connection, run: &str) -> Res<Vec<String>> {
    c.list("SELECT task_id FROM run_grants WHERE run_id = ? ORDER BY rowid", [run])
}

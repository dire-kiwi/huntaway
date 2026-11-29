//! The `runs` table for the services (`RunRepo`, apps/server/src/runs/RunRepo.ts): each statement of
//! `huntaway_store::rows::run` in a transaction (writes) or a read of its own. A caller already in a transaction (a
//! line handler saving its offset with what the line said) calls the store's functions on its `Tx`.

use std::sync::Arc;

use huntaway_platform::db::Db;
use huntaway_store::rows::run as rows;

use crate::{NewRun, Run, RunColumns, RunKind, RunPhase};

pub type Result<T> = huntaway_store::Result<T>;

pub struct RunRepo {
    db: Arc<Db>,
}

impl RunRepo {
    pub fn new(db: Arc<Db>) -> RunRepo {
        RunRepo { db }
    }

    pub fn db(&self) -> &Arc<Db> {
        &self.db
    }

    /// A new run, `preparing`.
    pub fn insert(&self, run: &NewRun) -> Result<Run> {
        self.db.tx(|tx| rows::insert(tx, run))
    }

    pub fn get(&self, id: &str) -> Result<Option<Run>> {
        self.db.read(|c| rows::get(c, id))
    }

    /// Runs that haven't exited, in the order they started.
    pub fn active(&self) -> Result<Vec<Run>> {
        self.db.read(rows::active)
    }

    pub fn has_active(&self, task: &str) -> Result<bool> {
        self.db.read(|c| rows::has_active(c, task))
    }

    pub fn latest(&self, task: &str, kind: Option<RunKind>) -> Result<Option<Run>> {
        self.db.read(|c| rows::latest(c, task, kind))
    }

    pub fn later_than(&self, run: &Run) -> Result<bool> {
        self.db.read(|c| rows::later_than(c, run))
    }

    /// The folder the task's conversation `session` is kept in: its first run's ("" for the agent's default). None
    /// when not known (a session from before runs kept their folder).
    pub fn session_config_dir(&self, task: &str, session: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .read(|c| rows::session_start(c, task, session))?
            .and_then(|s| s.config_dir))
    }

    /// The first run of the task's conversation `session`.
    pub fn session_started_by(&self, task: &str, session: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .read(|c| rows::session_start(c, task, session))?
            .map(|s| s.id))
    }

    /// HE-107: whether the session works in Code Mode (its first run's `init` listed the REPL tool).
    pub fn session_code_mode(&self, task: &str, session: &str) -> Result<bool> {
        Ok(self
            .db
            .read(|c| rows::session_start(c, task, session))?
            .is_some_and(|s| s.code_mode))
    }

    /// Codex: whether the session has the board's tools as dynamic tools.
    pub fn session_board_tools(&self, task: &str, session: &str) -> Result<bool> {
        Ok(self
            .db
            .read(|c| rows::session_start(c, task, session))?
            .is_some_and(|s| s.board_tools))
    }

    /// What the run's agent has cost since it last said, added in one transaction ([`rows::add_cost`]).
    pub fn add_cost(
        &self,
        run: &str,
        session: Option<&str>,
        total: f64,
        counted: bool,
    ) -> Result<f64> {
        self.db
            .tx(|tx| rows::add_cost(tx, run, session, total, counted))
    }

    /// Bytes of `out.jsonl` applied, with the progress columns given; returns `offset`.
    pub fn save_offset(&self, run: &str, offset: u64, columns: Option<&RunColumns>) -> Result<u64> {
        let at = i64::try_from(offset).unwrap_or(i64::MAX);
        self.db.tx(|tx| rows::save_offset(tx, run, at, columns))?;
        Ok(offset)
    }

    pub fn set_phase(&self, run: &str, phase: RunPhase) -> Result<()> {
        self.db.tx(|tx| rows::set_phase(tx, run, phase))
    }

    pub fn update(&self, run: &str, columns: &RunColumns) -> Result<()> {
        self.db.tx(|tx| rows::update(tx, run, columns))
    }

    pub fn idle_sessions(&self, idle_since: &str, not_before: &str) -> Result<Vec<String>> {
        self.db
            .read(|c| rows::idle_sessions(c, idle_since, not_before))
    }

    /// The tasks marked running with no run that hasn't exited.
    pub fn idle_running(&self) -> Result<Vec<String>> {
        self.db.read(rows::idle_running)
    }

    pub fn start_turn(&self, run: &str) -> Result<bool> {
        self.db.tx(|tx| rows::start_turn(tx, run))
    }

    /// Records the run as exited at `at`: false when it had already ended.
    pub fn end(&self, run: &str, at: &str) -> Result<bool> {
        self.db.tx(|tx| rows::end(tx, run, at))
    }

    pub fn charge_automation_runs(&self, run: &str, automation_runs: &[String]) -> Result<()> {
        self.db
            .tx(|tx| rows::charge_automation_runs(tx, run, automation_runs))
    }

    pub fn grant(&self, run: &str, task: &str) -> Result<()> {
        self.db.tx(|tx| rows::grant(tx, run, task))
    }

    pub fn granted(&self, run: &str) -> Result<Vec<String>> {
        self.db.read(|c| rows::granted(c, run))
    }
}

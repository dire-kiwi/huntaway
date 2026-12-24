//! What a task's files were before and after each run.

use crate::app::App;
use crate::contract::types::Task;
use crate::error::Res;
use crate::runs::output::TurnEnd;
use crate::runs::run::Run;

pub async fn after_turn(_app: &App, _run: &Run, _how: TurnEnd) {}

pub async fn before_run(_app: &App, _task: &Task, _run: &Run) {}

/// Whether a run only wrote its task's plan, and changed nothing in its repository.
pub async fn plan_only(_app: &App, _task: &Task, _run: &Run) -> Res<bool> {
    Ok(false)
}

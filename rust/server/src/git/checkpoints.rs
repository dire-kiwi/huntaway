//! What a task's files were before and after each run.

use crate::app::App;
use crate::runs::output::TurnEnd;
use crate::runs::run::Run;

pub async fn after_turn(_app: &App, _run: &Run, _how: TurnEnd) {}

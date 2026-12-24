//! What a run's agent asks the board over its output.

use serde_json::Value;

use crate::app::App;
use crate::error::Res;
use crate::runs::run::Run;

pub fn handle(_app: &App, _run: &Run, _line: &Value) {}
pub fn cancel(_app: &App, _run: &Run, _id: &str) -> Res<()> {
    Ok(())
}

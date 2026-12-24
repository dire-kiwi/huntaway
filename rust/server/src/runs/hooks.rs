//! What else goes on when an agent used a tool or ended its turn.

use crate::app::App;

pub async fn tool_done(_app: &App, _task: &str) {}

pub async fn turn_ended(_app: &App, _task: &str, _compact: bool) {}

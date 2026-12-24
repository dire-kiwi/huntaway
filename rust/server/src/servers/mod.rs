//! Dev servers: what the tasks' agents start and leave running for the user to look at.

use crate::app::App;

pub async fn run_ended(_app: &App, _task: &str) {}
/// Stops what a task left running, which its thread is told the reason of.
pub async fn stop_left(_app: &App, _task: &str, _why: &str) {}

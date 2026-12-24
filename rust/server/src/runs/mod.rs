//! Runs: an agent at work in a thread.

pub mod background;
pub mod dir;
pub mod finish;
pub mod hooks;
pub mod input;
pub mod listen;
pub mod output;
pub mod queue;
pub mod repick;
pub mod run;
pub mod shim;
pub mod state;
pub mod waits;

use crate::app::App;
use crate::contract::types::Task;
use crate::error::{Res, unavailable};
use queue::Outgoing;

/// Sends a message to a thread's agent.
#[allow(clippy::unused_async, reason = "it is being written")]
pub async fn send(_app: &App, _task: &str, _message: Outgoing) -> Res<Task> {
    Err(unavailable("agents", "agents can't be started here yet"))
}

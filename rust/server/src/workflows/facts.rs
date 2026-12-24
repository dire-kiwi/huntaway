//! What a project's workflow says about a task that starts, merges or finishes.

use rusqlite::Connection;

use crate::contract::types::Task;
use crate::error::Res;

/// What its workflow starts it with, instead of the project's instructions.
pub fn start_instructions(_c: &Connection, _task: &Task) -> Res<Option<String>> {
    Ok(None)
}
/// Whether the board opens its pull request itself.
pub fn board_opens_pr(_c: &Connection, _task: &Task) -> Res<bool> {
    Ok(false)
}

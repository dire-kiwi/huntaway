//! What a project's workflow says about a task that starts, merges or finishes.

use rusqlite::Connection;

use crate::contract::types::{Status, Task};
use crate::error::Res;

/// What its workflow does once the task's agent is done in a column.
#[derive(Clone, Debug)]
pub struct FinishDue {
    pub workflow_id: String,
    pub node: String,
    pub status: Status,
    pub run_id: Option<String>,
    /// Whether the agent must say that it is done.
    pub asks_finish: bool,
    pub note: String,
}

/// What its workflow starts it with, instead of the project's instructions.
pub fn start_instructions(_c: &Connection, _task: &Task) -> Res<Option<String>> {
    Ok(None)
}
/// Whether the board opens its pull request itself.
pub fn board_opens_pr(_c: &Connection, _task: &Task) -> Res<bool> {
    Ok(false)
}
/// How its workflow has its agent merge it.
pub fn merge_instructions(_c: &Connection, _task: &Task) -> Res<Option<String>> {
    Ok(None)
}
/// The step its workflow's merge ends in, once its agent says it's merged.
pub fn merge_finish(_c: &Connection, _task: &Task) -> Res<Option<String>> {
    Ok(None)
}
pub fn finish_due(_c: &Connection, _task: &Task) -> Res<Option<FinishDue>> {
    Ok(None)
}
/// A message to its agent, with how to say that the work is done.
pub fn with_finish(c: &Connection, task: &Task, text: String) -> Res<String> {
    let due = finish_due(c, task)?;
    Ok(noted(due.as_ref().filter(|d| d.asks_finish), text))
}
pub fn with_due_finish(c: &Connection, task: &Task, due: Option<&FinishDue>, text: String) -> Res<String> {
    match due.filter(|d| d.asks_finish) {
        Some(due) => Ok(noted(Some(due), text)),
        None => with_finish(c, task, text),
    }
}
fn noted(due: Option<&FinishDue>, text: String) -> String {
    match due.filter(|d| !d.note.is_empty() && !text.contains(&d.note)) {
        Some(due) => format!("{text}\n\n{}", due.note),
        None => text,
    }
}

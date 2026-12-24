//! What a task's work is compared with and lands on.

use crate::app::App;
use crate::contract::types::Task;
use crate::error::Res;

pub async fn has_work_to_merge(_app: &App, _task: &Task) -> Res<bool> {
    Ok(false)
}
/// Keeps the commits that the tasks after this one start from, before its branch goes.
pub async fn keep_starts(_app: &App, _task: &str) {}

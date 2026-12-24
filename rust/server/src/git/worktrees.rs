//! Each task's own worktree.

use crate::app::App;
use crate::contract::types::Task;
use crate::error::{Res, external};

/// The task with its worktree there; `idle` refuses while an agent works in it.
pub async fn setup(_app: &App, _id: &str, _idle: bool) -> Res<Task> {
    Err(external("git", "worktrees can't be made here yet"))
}

/// Takes down the worktree of a task that is being deleted, and its branch if asked.
pub async fn for_deletion(_app: &App, _task: &Task, _delete_branch: bool) -> Res<()> {
    Ok(())
}

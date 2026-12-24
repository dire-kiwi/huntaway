//! Deleting a task with all it has: its agents at work, its worktree, its threads.

use super::abort;
use crate::app::App;
use crate::contract::types::{ConflictReason, TaskType};
use crate::error::{Res, conflict};
use crate::platform::changes::Actor;
use crate::tasks::{self, repo, stack_threads};

pub async fn delete(app: &App, id: &str, delete_branch: bool, by: Actor) -> Res<()> {
    let (task, reviews) = app.read(|t| Ok((repo::need(t, id)?, repo::review_threads(t, id)?)))?;
    if task.task_type == Some(TaskType::Assistant) {
        return Err(conflict(ConflictReason::InUse, "the profile's assistant can't be deleted"));
    }
    abort(app, id).await?;
    for r in &reviews {
        abort(app, &r.id).await?;
    }
    let stack = app.tx(|t| stack_threads::before_delete(t, &task))?;
    crate::git::worktrees::for_deletion(app, &task, delete_branch).await?;
    if let Some(homeless) = stack_threads::rehome(app, &task, &stack).await? {
        abort(app, &homeless).await?;
    }
    tasks::delete(app, id, by).await?;
    let is_learning = task.task_type == Some(TaskType::Learning);
    for thread in reviews.iter().chain(is_learning.then_some(&task)) {
        crate::agents::tools::remove_thread_skills(app, thread);
    }
    Ok(())
}

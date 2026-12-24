//! Bringing a branch up to date with what it lands after.

use crate::app::App;

/// Until no rebase of the task's worktree is going on.
pub async fn settled(_app: &App, _task: &str) {}
/// A run ended, and its task's branch may have waited for that.
pub async fn after_run(_app: &App, _task: &str) {}
/// Brings the branches that start from a merged task's onto where it went.
pub async fn dependants(_app: &App, _merged: &crate::contract::types::Task) {}

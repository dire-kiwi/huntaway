//! What reviews and summaries read of a task's worktree (apps/server/src/review/work.ts; huntaway's review.ts
//! `rev_parse` and the start's git reads): the commit, where its own work starts, and whether the branch has no commits
//! of its own.

use huntaway_git::{Git, TaskBase};
use huntaway_prompts::js;
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::task::TaskRow;

/// A commit `rev` names in `dir`, or None.
pub async fn rev_parse(git: &Git, dir: &str, rev: &str) -> Option<String> {
    match git.run(dir, &["rev-parse", "--verify", rev]).await {
        Ok(o) if o.ok && !js::trim(&o.stdout).is_empty() => Some(js::trim(&o.stdout).to_owned()),
        _ => None,
    }
}

/// Where the work to review or summarise is.
#[derive(Debug, Clone, PartialEq)]
pub struct Work {
    /// The ref its changes are diffed against (`TaskBase.workScope`).
    pub base: Option<String>,
    /// It starts later than where the branch left its base branch, which its pull request's diff would include.
    pub own_start: bool,
    /// The branch has no commits of its own (HEAD is where it left its base): the agent's changes, if any, are
    /// elsewhere.
    pub elsewhere: bool,
}

pub async fn read_work(
    base: &TaskBase,
    dir: &str,
    task: &TaskRow,
    project: &ProjectRow,
    head: &str,
) -> Work {
    let scope = base.work_scope(dir, task, Some(project)).await;
    let mut elsewhere = false;
    if let Some(r) = &scope.r#ref
        && let Ok(o) = base.git.run(dir, &["merge-base", r, "HEAD"]).await
    {
        // The agent may have made its changes somewhere else, such as in another repository.
        elsewhere = o.ok && js::trim(&o.stdout) == head;
    }
    Work {
        base: scope.r#ref,
        own_start: scope.own_start,
        elsewhere,
    }
}

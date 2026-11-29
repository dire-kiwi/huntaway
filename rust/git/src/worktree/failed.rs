//! `WorktreeFailed` (apps/server/src/git/worktree/failed.ts).

use crate::git::GitFailed;

/// A worktree could not be set up or removed, or where a task starts could not be worked out: `reason` is what the old
/// server's error said (git's own message, "… is in the way", "worktree has uncommitted changes: …"), shown in the
/// thread and returned by the RPCs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct WorktreeFailed {
    pub reason: String,
}

impl WorktreeFailed {
    pub fn new(reason: impl Into<String>) -> WorktreeFailed {
        WorktreeFailed {
            reason: reason.into(),
        }
    }

    /// The old `context(what, e)`: "<what>: <reason>".
    pub fn within(self, what: &str) -> WorktreeFailed {
        WorktreeFailed::new(format!("{what}: {}", self.reason))
    }
}

/// Fail with `reason`.
pub fn fail<T>(reason: impl Into<String>) -> Result<T, WorktreeFailed> {
    Err(WorktreeFailed::new(reason))
}

/// A `GitFailed` as the old `git_ok`'s error: `git <args> failed: <stderr>` (`fromGit`).
impl From<GitFailed> for WorktreeFailed {
    fn from(e: GitFailed) -> WorktreeFailed {
        WorktreeFailed::new(match e.code {
            None => format!("{}: {}", e.command, e.reason),
            Some(_) => format!("{} failed: {}", e.command, e.reason),
        })
    }
}

//! Locks by what they are for: one piece of work at a time on a task, a run, a repository. Taken in the order they are
//! listed here, so that no two wait for each other, and never taken again by who holds one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::OwnedMutexGuard;

/// What a plain lock keeps, for a moment, whatever became of who held it before.
pub fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Lock {
    Folder,
    Project,
    Merges,
    Restack,
    Worktree,
    Checkpoints,
    Review,
    Summary,
    Workspace,
    Workflows,
    WorkflowRun,
    Suggestions,
    Forward,
    Task,
    Run,
    SshKey,
}

type Held = Arc<tokio::sync::Mutex<()>>;

#[derive(Default)]
pub struct Locks(Mutex<HashMap<(Lock, String), Held>>);

impl Locks {
    pub async fn hold(&self, kind: Lock, id: &str) -> OwnedMutexGuard<()> {
        let lock = {
            let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if all.len() > 256 {
                all.retain(|_, l| Arc::strong_count(l) > 1);
            }
            all.entry((kind, id.to_owned())).or_default().clone()
        };
        lock.lock_owned().await
    }
}

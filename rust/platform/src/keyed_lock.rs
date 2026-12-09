//! Per-entity locks for work that spans a wait (apps/server/src/platform/KeyedLock.ts; docs/plan/06-server.md,
//! KeyedLock): one holder per key at a time, waiters in order, released when the guard is dropped (on any exit, a
//! panic or a cancelled task included). An entry is dropped when nobody holds or waits for it.
//!
//! Locks are taken in the order of [`LockKey`]'s documentation and never across a wait for a person.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

/// What a lock is taken on. Locks are taken in this order (project, then worktree, then task, then run).
/// `Worktree(task)` serialises a task's worktree setup, teardown and restack, which can take minutes, so its
/// `Task(task)` lock is only taken for each write meanwhile. `Review` and `Summary` (4.6) let one review and one summary
/// start on a task at a time; they come before its task lock. `Merges(project)` (4.7) is a project's merge lanes; it
/// comes after the project's and before any task's. `Restack(repo)` (4.8) runs a repository's restacks one at a time;
/// it comes before the level's worktree lock.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LockKey {
    Project(String),
    Merges(String),
    Restack(String),
    Worktree(String),
    Review(String),
    Summary(String),
    Task(String),
    Run(String),
    Workspace(String),
    /// 6.11: a folder a clone or a new GitHub repository goes into, until its project is added.
    Folder(String),
    /// 6.6: one workflow start per task at a time (before the task's lock).
    Workflows(String),
    /// 6.6: a workflow run's state, changed by one at a time.
    WorkflowRun(String),
    /// HE-61: a thread's suggestions cards, one row acted on at a time.
    Suggestions(String),
    /// HE-84: a task's server on one port shared with tailcat (`task:port`), one start at a time.
    Forward(String),
}

impl LockKey {
    /// `<kind>:<id>`, as the TypeScript names its entries.
    pub fn name(&self) -> String {
        let (kind, id) = match self {
            LockKey::Project(id) => ("project", id),
            LockKey::Merges(id) => ("merges", id),
            LockKey::Restack(id) => ("restack", id),
            LockKey::Worktree(id) => ("worktree", id),
            LockKey::Review(id) => ("review", id),
            LockKey::Summary(id) => ("summary", id),
            LockKey::Task(id) => ("task", id),
            LockKey::Run(id) => ("run", id),
            LockKey::Workspace(id) => ("workspace", id),
            LockKey::Folder(id) => ("folder", id),
            LockKey::Workflows(id) => ("workflows", id),
            LockKey::WorkflowRun(id) => ("workflowRun", id),
            LockKey::Suggestions(id) => ("suggestions", id),
            LockKey::Forward(id) => ("forward", id),
        };
        format!("{kind}:{id}")
    }
}

struct Entry {
    mutex: Arc<AsyncMutex<()>>,
    /// Holders and waiters.
    users: usize,
}

type Entries = Arc<Mutex<HashMap<String, Entry>>>;

#[derive(Clone, Default)]
pub struct KeyedLock {
    entries: Entries,
}

/// One user of an entry: counted from before it waits until after it releases.
struct User {
    entries: Entries,
    name: String,
}

impl Drop for User {
    fn drop(&mut self) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = entries.get_mut(&self.name) {
            entry.users -= 1;
            if entry.users == 0 {
                entries.remove(&self.name);
            }
        }
    }
}

/// A held lock, released when dropped.
pub struct KeyedGuard {
    // Fields drop in order: the lock is released before the entry is let go of.
    _held: OwnedMutexGuard<()>,
    _user: User,
}

impl std::fmt::Debug for KeyedGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyedGuard")
            .field("key", &self._user.name)
            .finish()
    }
}

impl KeyedLock {
    pub fn new() -> KeyedLock {
        KeyedLock::default()
    }

    /// Waits for `key`'s lock and holds it until the guard is dropped.
    pub async fn lock(&self, key: LockKey) -> KeyedGuard {
        let name = key.name();
        let mutex = {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let entry = entries.entry(name.clone()).or_insert_with(|| Entry {
                mutex: Arc::new(AsyncMutex::new(())),
                users: 0,
            });
            entry.users += 1;
            entry.mutex.clone()
        };
        // Counted before waiting, so a waiter that is cancelled is let go of too.
        let user = User {
            entries: self.entries.clone(),
            name,
        };
        let held = mutex.lock_owned().await;
        KeyedGuard {
            _held: held,
            _user: user,
        }
    }

    /// Runs `work` holding `key`'s lock (`withLock`).
    pub async fn with_lock<F: Future>(&self, key: LockKey, work: F) -> F::Output {
        let _guard = self.lock(key).await;
        work.await
    }

    /// How many keys are held or waited for.
    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    fn task(id: &str) -> LockKey {
        LockKey::Task(id.into())
    }

    #[tokio::test]
    async fn one_holder_per_key_other_keys_go_ahead() {
        let locks = KeyedLock::new();
        let log = Arc::new(Mutex::new(Vec::<&str>::new()));
        let note = |s: &'static str| log.lock().unwrap().push(s);
        let (release, released) = oneshot::channel::<()>();
        let (held_tx, held) = oneshot::channel::<()>();
        let first = {
            let (locks, log) = (locks.clone(), log.clone());
            tokio::spawn(async move {
                locks
                    .with_lock(task("a"), async {
                        held_tx.send(()).unwrap();
                        released.await.unwrap();
                        log.lock().unwrap().push("first done");
                    })
                    .await
            })
        };
        held.await.unwrap();
        let second = {
            let (locks, log) = (locks.clone(), log.clone());
            tokio::spawn(async move {
                locks
                    .with_lock(task("a"), async { log.lock().unwrap().push("second") })
                    .await
            })
        };
        locks
            .with_lock(task("b"), async { note("other key") })
            .await;
        tokio::task::yield_now().await;
        assert_eq!(*log.lock().unwrap(), ["other key"]);
        release.send(()).unwrap();
        first.await.unwrap();
        second.await.unwrap();
        assert_eq!(*log.lock().unwrap(), ["other key", "first done", "second"]);
        assert!(locks.is_empty(), "nobody holds or waits: no entries");
    }

    #[tokio::test]
    async fn released_when_the_work_fails_or_its_task_is_cancelled() {
        let locks = KeyedLock::new();
        let failed: Result<(), &str> = locks
            .with_lock(LockKey::Project("p".into()), async { Err("boom") })
            .await;
        assert!(failed.is_err());
        let value = locks
            .with_lock(LockKey::Project("p".into()), async { 1 })
            .await;
        assert_eq!(value, 1);
        // A holder whose task is aborted, and a waiter behind it, both let go.
        let guard = locks.lock(task("c")).await;
        let waiter = {
            let locks = locks.clone();
            tokio::spawn(async move { locks.lock(task("c")).await })
        };
        tokio::task::yield_now().await;
        waiter.abort();
        assert!(waiter.await.unwrap_err().is_cancelled());
        drop(guard);
        assert!(locks.is_empty());
        assert_eq!(task("x").name(), "task:x");
        assert_eq!(LockKey::WorkflowRun("r".into()).name(), "workflowRun:r");
    }
}

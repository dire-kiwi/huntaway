//! Who drives the desktop (apps/server/src/desktop/DesktopClaims.ts): one task at a time, since tasks' agents share
//! one keyboard, pointer and focus. A task holds it for [`LEASE_MS`] after its last action. And the window each task's
//! agent last looked at or acted on, which the board's viewer shows. Both are lost with the process: the journal
//! (`desktop_ops`) is the durable part.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use huntaway_protocol::contracts::DesktopTarget;
use huntaway_store::columns::now_timestamp;

/// How long a task keeps the desktop after its last action, before another may drive it.
pub const LEASE_MS: i64 = 120_000;

/// The time leases and caches are measured on, in milliseconds: the wall clock, or a test's.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;
}

/// Milliseconds since the epoch.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }
}

/// The task driving the desktop, and when it last acted (ms on the clock).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub task_id: String,
    pub at: i64,
}

pub struct DesktopClaims {
    clock: Arc<dyn Clock>,
    holder: Mutex<Option<Holder>>,
    targets: Mutex<HashMap<String, DesktopTarget>>,
}

impl DesktopClaims {
    pub fn new(clock: Arc<dyn Clock>) -> DesktopClaims {
        DesktopClaims {
            clock,
            holder: Mutex::new(None),
            targets: Mutex::new(HashMap::new()),
        }
    }

    pub fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    /// Lets task `task` drive the desktop: None if it may (it holds it now, from `at`, the clock's time by default), or
    /// the task that holds it (for `LEASE_MS` after that task's last action).
    pub fn claim(&self, task: &str, at: Option<i64>) -> Option<Holder> {
        let now = at.unwrap_or_else(|| self.clock.now_ms());
        let mut h = self.holder.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(held) = h.as_ref()
            && held.task_id != task
            && now - held.at < LEASE_MS
        {
            return Some(held.clone());
        }
        *h = Some(Holder {
            task_id: task.to_owned(),
            at: now,
        });
        None
    }

    /// The task driving the desktop now, if any.
    pub fn holder(&self) -> Option<Holder> {
        let now = self.clock.now_ms();
        self.holder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .filter(|h| now - h.at < LEASE_MS)
    }

    /// Lets the desktop go: `task`'s hold, or anyone's.
    pub fn release(&self, task: Option<&str>) {
        let mut h = self.holder.lock().unwrap_or_else(|e| e.into_inner());
        if task.is_none() || h.as_ref().map(|h| h.task_id.as_str()) == task {
            *h = None;
        }
    }

    /// Task `task`'s agent looked at or acted on this window.
    pub fn set_target(&self, task: &str, pid: i64, window_id: Option<i64>) {
        self.targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                task.to_owned(),
                DesktopTarget {
                    pid,
                    window_id,
                    at: now_timestamp(),
                },
            );
    }

    /// The window task `task`'s agent last used.
    pub fn target(&self, task: &str) -> Option<DesktopTarget> {
        self.targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(task)
            .cloned()
    }
}

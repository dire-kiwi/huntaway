//! What a service tells the reactor after its commit (apps/server/src/platform/Changes.ts; docs/plan/06-server.md, How
//! an area reaches upward): a [`Change`] offered on [`Changes`], which `lifecycle::Reactor` in `huntaway-server` takes
//! and acts on. In memory: what must survive a restart is reconciled at startup.
//!
//! [`Changes`] is generic over what it carries so a test can queue its own; the server's is `Changes<Change>`.

use std::collections::VecDeque;
use std::sync::Mutex;

use huntaway_protocol::domain::{Project, Task};
use tokio::sync::{Notify, watch};

/// Who asked for a change: decides what may be set, and is recorded as its cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    User,
    Device {
        device_id: String,
    },
    /// An agent: its thread here, or None for an agent on another host (its board tool call came over a link).
    Agent {
        task_id: Option<String>,
    },
    Automation {
        automation_id: String,
    },
    Board,
    /// 6.6: a step of workflow run `run`, which `chain` runs in a row started by workflows' moves led to.
    Workflow {
        run: String,
        chain: i64,
    },
}

/// How a run's process ended: its folder's `exit` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunExitStatus {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub error: Option<String>,
}

/// A notice a change leaves in its task's thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeNote {
    pub level: NoteLevel,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteLevel {
    Info,
    Warning,
}

/// How a review or summary thread's run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewOutcome {
    Ok,
    Cancelled,
    Failed { reason: String },
}

/// Where a workflow's column held a task (`WorkflowWorkDone.due`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowDue {
    pub workflow_id: String,
    pub node: String,
    pub run_id: Option<String>,
}

/// What a service tells the reactor after its commit, variant for variant the TypeScript's `Change`.
#[derive(Debug, Clone)]
pub enum Change {
    TaskChanged {
        /// None for a new task.
        before: Option<Box<Task>>,
        /// None for a deleted task.
        after: Option<Box<Task>>,
        cause: Actor,
        /// What the change tells the task's thread (the reactor writes them first).
        notes: Vec<ChangeNote>,
    },
    /// A run's agent exited and its follower has applied all its output; or its launch ended before the agent
    /// started, with `code` and `signal` None and `error` saying why.
    RunExited {
        run: String,
        task: String,
        exit: RunExitStatus,
        /// The last 4000 bytes of its `err.log`, for a failure's reason.
        error_tail: String,
    },
    /// 4.6: a review or summary thread's run ended, with what its agent asked the user, if anything.
    ReviewFinished {
        thread: String,
        run: String,
        outcome: ReviewOutcome,
        attention: Option<String>,
    },
    /// 4.6: a task's agent finished in a project that reviews its work, the task left in In progress for it.
    ReviewDue { task: String },
    /// 4.6: a prompt run of a task was registered: its review and summaries in progress are out of date.
    PromptStarted { task: String, run: String },
    /// 4.8: the board couldn't restack a stack level, for the first time: its agent is asked to (`text`).
    RestackAsk {
        task: String,
        text: String,
        reason: String,
    },
    /// 6.6: a task's agent's run ended with its work in a workflow's column done, or its merging agent said it's
    /// merged.
    WorkflowWorkDone {
        task: String,
        due: Option<WorkflowDue>,
        merge_finished: bool,
    },
    /// 6.6: a workflow run ended (done or stopped), unless it stopped because the task's agent started again.
    WorkflowRunSettled {
        run: String,
        task: String,
        why: Option<String>,
    },
    /// A project's settings changed: its tasks follow what they take from them.
    ProjectChanged {
        before: Box<Project>,
        after: Box<Project>,
    },
}

/// The queue the reactor reads.
pub struct Changes<C = Change> {
    queue: Mutex<VecDeque<C>>,
    arrived: Notify,
    /// Offered and not yet `done`.
    outstanding: watch::Sender<usize>,
}

impl<C> Changes<C> {
    pub fn new() -> Changes<C> {
        Changes {
            queue: Mutex::new(VecDeque::new()),
            arrived: Notify::new(),
            outstanding: watch::Sender::new(0),
        }
    }

    /// After a commit: hands a change to the reactor. Never waits.
    pub fn offer(&self, change: C) {
        self.outstanding.send_modify(|n| *n += 1);
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(change);
        self.arrived.notify_one();
    }

    /// The reactor's side: the next change, waiting for one. Call [`Changes::done`] when it is handled.
    pub async fn take(&self) -> C {
        loop {
            if let Some(c) = self
                .queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop_front()
            {
                return c;
            }
            self.arrived.notified().await;
        }
    }

    pub fn done(&self) {
        self.outstanding.send_modify(|n| *n = n.saturating_sub(1));
    }

    /// Waits until every change offered so far has been handled: what tests wait on (`Reactor.idle`).
    pub async fn idle(&self) {
        let mut seen = self.outstanding.subscribe();
        // The sender lives as long as `self`, so this only ends at zero.
        let _ = seen.wait_for(|n| *n == 0).await;
    }
}

impl<C> Default for Changes<C> {
    fn default() -> Self {
        Changes::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn offered_changes_are_taken_in_order_and_idle_waits_for_their_handling() {
        let changes = Arc::new(Changes::<u32>::new());
        // Idle with nothing offered.
        changes.idle().await;
        changes.offer(1);
        changes.offer(2);
        let reactor = {
            let changes = changes.clone();
            tokio::spawn(async move {
                let mut seen = vec![];
                for _ in 0..3 {
                    seen.push(changes.take().await);
                    changes.done();
                }
                seen
            })
        };
        changes.offer(3);
        changes.idle().await;
        assert_eq!(reactor.await.unwrap(), [1, 2, 3]);
    }

    #[tokio::test]
    async fn take_waits_for_an_offer() {
        let changes = Arc::new(Changes::<&str>::new());
        let taker = {
            let changes = changes.clone();
            tokio::spawn(async move { changes.take().await })
        };
        tokio::task::yield_now().await;
        changes.offer("late");
        assert_eq!(taker.await.unwrap(), "late");
    }
}

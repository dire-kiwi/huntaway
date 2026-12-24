//! What the board reacts to (docs/plan/01-architecture.md, Reconcile): each committed change, taken one at a time by
//! `lifecycle::reactor`.

use std::sync::{Mutex, PoisonError};

use tokio::sync::{mpsc, watch};

use crate::contract::types::{Project, Task};

/// Who did it.
#[derive(Clone, Debug, PartialEq)]
pub enum Actor {
    User,
    Device(String),
    Agent(Option<String>),
    Automation(String),
    Board,
    Workflow { run: String, chain: i64 },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunExit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReviewOutcome {
    Ok,
    Cancelled,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkflowDue {
    pub workflow_id: String,
    pub node: String,
    pub run_id: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Change {
    /// A task as it was and as it is: `None` before it was made and after it was deleted.
    Task {
        before: Option<Box<Task>>,
        after: Option<Box<Task>>,
        cause: Actor,
        /// Lines for the task's thread: whether each is a warning, and its text.
        notes: Vec<(bool, String)>,
    },
    RunExited {
        run: String,
        task: String,
        exit: RunExit,
        error_tail: String,
    },
    ReviewFinished {
        thread: String,
        run: String,
        outcome: ReviewOutcome,
        attention: Option<String>,
    },
    ReviewDue(String),
    PromptStarted {
        task: String,
        run: String,
    },
    RestackAsk {
        task: String,
        text: String,
        reason: String,
    },
    WorkflowWorkDone {
        task: String,
        due: Option<WorkflowDue>,
        merge_finished: bool,
    },
    WorkflowRunSettled {
        run: String,
        task: String,
        why: Option<String>,
    },
    Project {
        before: Box<Project>,
        after: Box<Project>,
    },
}

pub struct Changes {
    sender: mpsc::UnboundedSender<Change>,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<Change>>>,
    waiting: watch::Sender<usize>,
}

impl Default for Changes {
    fn default() -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        Self { sender, receiver: Mutex::new(Some(receiver)), waiting: watch::Sender::new(0) }
    }
}

impl Changes {
    pub fn offer(&self, change: Change) {
        self.waiting.send_modify(|n| *n += 1);
        let _ = self.sender.send(change);
    }

    /// The changes, for the one who reacts to them.
    pub fn take(&self) -> Option<mpsc::UnboundedReceiver<Change>> {
        self.receiver.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    pub fn done(&self) {
        self.waiting.send_modify(|n| *n = n.saturating_sub(1));
    }

    /// Until every change offered so far was reacted to.
    pub async fn idle(&self) {
        let _ = self.waiting.subscribe().wait_for(|n| *n == 0).await;
    }
}

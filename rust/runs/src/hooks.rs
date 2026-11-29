//! What the runs area tells the areas that keep something of a run, and asks of those not ported yet.
//!
//! - [`TurnHooks`] (apps/server/src/runs/TurnHooks.ts): what hears of a run's tool calls and the ends of its turns
//!   (the task's documents, 6.2, register here). Every hook registered hears of each, in the order registered.
//! - [`Background`]: what the runs area reads and keeps of a run's background work (`BackgroundWork`, R3.7):
//!   [`crate::background::BackgroundWork`], or [`NoBackground`] where a test leaves it out.

use std::sync::{Arc, RwLock};

use huntaway_agents::claude::lines::{AssistantLine, TaskLine};
use huntaway_prompts::texts::common::LostWork;
use huntaway_store::datadir::run::{BackgroundEnded, BackgroundTask};

use crate::Run;
use crate::requests::BoxFuture;

/// An area's turn hooks (`TurnHook`).
pub trait TurnHook: Send + Sync + 'static {
    /// A tool call of the task's agent finished (it may have written a file the area keeps). After the line commits.
    fn tool_done(&self, task: String) -> BoxFuture;
    /// A turn of the task's agent ended (`compact`: whether it was a compaction's), or its run did (`None`).
    fn turn_ended(&self, task: String, compact: Option<bool>) -> BoxFuture;
}

#[derive(Default)]
pub struct TurnHooks {
    hooks: RwLock<Vec<Arc<dyn TurnHook>>>,
}

impl TurnHooks {
    pub fn register(&self, hook: Arc<dyn TurnHook>) {
        self.hooks
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .push(hook);
    }

    fn all(&self) -> Vec<Arc<dyn TurnHook>> {
        self.hooks.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub async fn tool_done(&self, task: &str) {
        for h in self.all() {
            h.tool_done(task.to_owned()).await;
        }
    }

    pub async fn turn_ended(&self, task: &str, compact: Option<bool>) {
        for h in self.all() {
            h.turn_ended(task.to_owned(), compact).await;
        }
    }
}

/// A run's background work as the runs area reads and keeps it (`BackgroundWork`'s calls from `Runs`, `RunInput`,
/// `RunEnds`, `LaunchFacts` and the line handler): [`crate::background::BackgroundWork`] is the runs area's. Every method
/// has a default that keeps nothing ([`NoBackground`]): no run has background tasks, nothing is kept killed, nothing
/// was lost.
pub trait Background: Send + Sync + 'static {
    /// The background tasks the run's agent has going, as Claude Code last listed them.
    fn tasks(&self, _run: &str) -> Vec<BackgroundTask> {
        vec![]
    }
    fn set_tasks(&self, _run: &str, _tasks: &[BackgroundTask]) {}
    /// The ids of the shells the agent said it waits on (`background_wait`, which writes `background-waited`).
    fn waited(&self, _run: &str) -> Vec<String> {
        vec![]
    }
    /// What the board stopped of them (`background-killed`).
    fn killed(&self, _run: &str) -> Vec<BackgroundTask> {
        vec![]
    }
    fn add_killed(&self, _run: &str, _tasks: &[BackgroundTask]) {}
    /// What the run had going is stopped with it, which its agent never hears of: its next prompt says so.
    fn keep_killed(&self, _run: &str) {}
    /// HA-409: the background tasks the board left running when it ended the run at its turn's end.
    fn detached(&self, _run: &str) -> Vec<BackgroundTask> {
        vec![]
    }
    fn set_detached(&self, _run: &str, _tasks: &[BackgroundTask]) {}
    /// What ended during the agent's turn, for a turn on their outcome (`background-ended`).
    fn ended(&self, _run: &str) -> Option<BackgroundEnded> {
        None
    }
    fn set_ended(&self, _run: &str, _ended: Option<&BackgroundEnded>) {}
    /// An assistant message: the calls in it that may start a background shell, kept until Claude Code says which.
    fn on_assistant(&self, _run: &Run, _line: &AssistantLine) {}
    /// Claude Code started a background shell (`task_started`): what started it, and its command.
    fn started(&self, _run: &Run, _line: &TaskLine) {}
    /// Show the run's background work on its task, if it changed and the run is the task's latest.
    fn sync(&self, _run: &str) {}
    /// The run ended: what it had going is done with, and the agent's next prompt says what it stopped.
    fn run_ended(&self, _run: &Run) {}
    /// What the task's last run stopped of its background work, which its agent wasn't told of: taken, once.
    fn take_lost(&self, _task: &str) -> Vec<LostWork> {
        vec![]
    }
}

/// No background work (tests that leave it out).
pub struct NoBackground;

impl Background for NoBackground {}

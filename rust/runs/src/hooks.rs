//! What the runs area tells the areas that keep something of a run, and asks of those not ported yet.
//!
//! - [`TurnHooks`] (apps/server/src/runs/TurnHooks.ts): what hears of a run's tool calls and the ends of its turns
//!   (the task's documents, 6.2, register here). Every hook registered hears of each, in the order registered.
//! - [`Background`]: what the runs area reads of a run's background work (`BackgroundWork`, R3.7): nothing until it
//!   is ported ([`NoBackground`]): no run has background tasks, nothing is kept killed, nothing was lost.

use std::sync::{Arc, RwLock};

use huntaway_prompts::texts::common::LostWork;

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

/// A run's background work as the runs area reads it (`BackgroundWork`'s calls from `Runs`, `RunInput`, `RunEnds`
/// and `LaunchFacts`), for R3.7 to implement.
pub trait Background: Send + Sync + 'static {
    /// The background tasks the run's agent has going (as Claude Code last listed them): their ids.
    fn tasks(&self, _run: &str) -> Vec<Option<String>> {
        vec![]
    }
    /// What the run had going is stopped with it, which its agent never hears of: its next prompt says so.
    fn keep_killed(&self, _run: &str) {}
    /// The run ended: what it had going is done with.
    fn run_ended(&self, _run: &Run) {}
    /// HA-409: the background tasks the board left running when it ended the run at its turn's end.
    fn detached(&self, _run: &str) -> usize {
        0
    }
    /// What the task's last run stopped of its background work, which its agent wasn't told of: taken, once.
    fn take_lost(&self, _task: &str) -> Vec<LostWork> {
        vec![]
    }
}

/// No background work (until R3.7).
pub struct NoBackground;

impl Background for NoBackground {}

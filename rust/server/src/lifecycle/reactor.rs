//! The reactor (apps/server/src/lifecycle/Reactor.ts): the one consumer of `Changes`. Changes are handled one at a
//! time, in the order they were committed; a failure is logged and doesn't stop the loop; `Changes::idle` is what
//! tests wait on.
//!
//! What it does so far, of the TypeScript's: a task that moved, was deleted or changed what it waits for may unblock
//! the tasks waiting on its project (`Dependencies.reconcile`, which only finds them until agents run). The rest joins
//! with its area: a change's notes in its thread (threads, R3), runs' ends, reviews, merges, restacks, stack threads
//! and titles, workflows, status scripts, terminals, temp folders, permissions, telemetry, previews following a
//! project's template (the `match` below names each).

use std::sync::Arc;

use huntaway_board::Areas;
use huntaway_platform::changes::Change;
use tokio::task::JoinHandle;

/// Starts the reactor's loop on `areas`' changes. It runs until the handle is aborted (the server's end).
pub fn spawn(areas: Arc<Areas>) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let change = areas.changes.take().await;
            handle(&areas, change);
            areas.changes.done();
        }
    })
}

/// One change, as `Reactor.handle` does what this host has of it.
pub fn handle(areas: &Areas, change: Change) {
    match change {
        Change::TaskChanged {
            before,
            after,
            cause: _,
            notes: _,
        } => {
            let Some(task) = after.as_deref().or(before.as_deref()) else {
                return;
            };
            // What the change tells its thread comes with threads (R3).
            let moved = before.as_ref().map(|t| t.status) != after.as_ref().map(|t| t.status);
            let deps_changed =
                before.as_ref().map(|t| &t.depends_on) != after.as_ref().map(|t| &t.depends_on);
            if (moved || deps_changed || after.is_none())
                && let Err(e) = areas.dependencies_reconcile(task.project_id.as_deref())
            {
                tracing::error!(module = "reactor", "handling a change failed: {e:?}");
            }
        }
        // Runs' ends (R3.5), restacks (R5), reviews (R4), workflows (R7), previews and workflow settings (R5, R7).
        Change::RunExited { .. }
        | Change::RestackAsk { .. }
        | Change::ReviewFinished { .. }
        | Change::ReviewDue { .. }
        | Change::WorkflowWorkDone { .. }
        | Change::WorkflowRunSettled { .. }
        | Change::PromptStarted { .. }
        | Change::ProjectChanged { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_platform::changes::Actor;

    #[tokio::test]
    async fn handles_every_change_offered_and_idle_waits_for_them() {
        let areas = Arc::new(Areas::test(
            std::env::temp_dir().join("huntaway-reactor-tests"),
        ));
        let reactor = spawn(areas.clone());
        areas.changes.idle().await;
        for _ in 0..3 {
            areas.changes.offer(Change::TaskChanged {
                before: None,
                after: None,
                cause: Actor::User,
                notes: vec![],
            });
        }
        areas.changes.idle().await;
        reactor.abort();
    }
}

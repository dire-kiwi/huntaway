//! The reactor (apps/server/src/lifecycle/Reactor.ts; docs/plan/06-server.md, How an area reaches upward): the one
//! consumer of the server's `Changes`. A service that changed state offers a [`Change`] after its commit; the reactor
//! takes them one at a time, in commit order (which keeps one task's in order too), and calls the reconcilers each
//! could affect, in the order below. A failure is logged and doesn't stop the loop. A command's RPC returns after its
//! own commit without waiting for this: the board redraws from events. Tests wait with [`Reactor::idle`].
//!
//! A skeleton (R1.5): no area it calls is ported yet, so each step is the TS call it stands for, as a comment, in its
//! place. The task that ports an area replaces its comments with the calls.

use std::sync::Arc;

use huntaway_platform::changes::{Change, Changes};
use tokio::task::JoinHandle;

/// The running reactor: its loop, stopped when this is dropped.
pub struct Reactor {
    changes: Arc<Changes<Change>>,
    task: JoinHandle<()>,
}

impl Drop for Reactor {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Why handling a change failed: logged, and the loop goes on.
pub type Failed = String;

impl Reactor {
    /// Starts the loop over `changes` (Main.ts builds `Reactor.layer`, which forks it, in startup step 4).
    pub fn start(changes: Arc<Changes<Change>>) -> Reactor {
        let queue = changes.clone();
        let task = tokio::spawn(async move {
            loop {
                let change = queue.take().await;
                if let Err(why) = handle(&change).await {
                    tracing::error!(
                        module = "reactor",
                        "reactor: handling a change failed: {why}"
                    );
                }
                queue.done();
            }
        });
        Reactor { changes, task }
    }

    /// Waits until every change offered so far has been handled.
    pub async fn idle(&self) {
        self.changes.idle().await;
    }
}

/// One change, as `Reactor.handle` takes it.
pub async fn handle(change: &Change) -> Result<(), Failed> {
    match change {
        // A run's end (docs/plan/07-agents.md, When a run ends).
        Change::RunExited { .. } => {
            // runEnds.ended(change): its task's column, under its lock; then a TaskChanged.
            // routines.runEnded(change): what the automation runs it took messages from cost, a routine's report.
            // taskBase.keepStarts(task): what its agent took in of the branch it's stacked on.
            // restack.afterRun(task): a restack held off while an agent was in the worktree.
        }
        // 4.8: the board couldn't restack a level: mergeTargets.askToRestack(change).
        Change::RestackAsk { .. } => {}
        Change::ReviewFinished { .. } => {
            // reviews.finished(thread, run, outcome, attention): its part of the review, then the review's outcome.
            // engine.stepEnded(thread, run, outcome, attention): a workflow agent step's output.
        }
        // 4.6: reviews.held(task).
        Change::ReviewDue { .. } => {}
        // 6.6: engine.workDone(change).
        Change::WorkflowWorkDone { .. } => {}
        // 6.6: engine.release(run, why).
        Change::WorkflowRunSettled { .. } => {}
        Change::PromptStarted { .. } => {
            // reviews.supersede(task); engine.supersede(task).
        }
        Change::ProjectChanged { before, after } => {
            // pullRequests.followPreviews(before, after).
            // A project that starts using workflows has its Review tab's reviews moved into one.
            if after.use_workflows && !before.use_workflows {
                // workflows.moveReviewSettings(after).
            }
        }
        Change::TaskChanged {
            before,
            after,
            cause: _,
            notes: _,
        } => {
            let Some(task) = after.as_deref().or(before.as_deref()) else {
                return Ok(());
            };
            // threads.notice(after.id, level, text) for each note, first.
            let moved = before.as_ref().map(|t| t.status) != after.as_ref().map(|t| t.status);
            let deps_changed =
                before.as_ref().map(|t| &t.depends_on) != after.as_ref().map(|t| &t.depends_on);
            if moved || deps_changed || after.is_none() {
                // runs.startUnblocked(task.project_id).
                let _ = &task.project_id;
            }
            // On being merged: restack.reconcileDependants(after).
            // mergeTargets.taskChanged(change); merges.taskChanged(change); stackTitles.changed(change).
            // stackThreads.settle(before, after), deleting the stack threads with no stack left.
            match after {
                None => {
                    // taskTmp.deleted(id); terminals.killAll(id); devServers.stopLeft(id) for a task;
                    // permissions.expireFor(Task), permissions.expireFor(DeletionsOf).
                }
                Some(_after) => {
                    // The mode changed: permissions.applyMode(id). Done: taskBase.keepStarts, terminals.killAll.
                    // A pull request set: ghStacks.link(id). Moved: statusScripts.changed, telemetry's task_status.
                    // Moved or its agent stopped: taskTmp.changed; done with no agent: devServers.stopLeft.
                    // Entered In review (not after its review in In progress), or its run ended there:
                    // reviews.reconcile(id). Moved: engine.onStatus(change). Unpinned: titles.refreshLater(id).
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_platform::changes::Actor;

    // Reactor.test.ts: handles every change offered, and `idle` waits for them.
    #[tokio::test]
    async fn handles_every_change_offered_and_idle_waits_for_them() {
        let changes = Arc::new(Changes::new());
        let reactor = Reactor::start(changes.clone());
        reactor.idle().await;
        for _ in 0..3 {
            changes.offer(Change::TaskChanged {
                before: None,
                after: None,
                cause: Actor::User,
                notes: vec![],
            });
        }
        reactor.idle().await;
    }
}

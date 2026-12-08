//! Startup step 5 (apps/server/src/lifecycle/Recovery.ts): every reconciler called once, which is how the server
//! recovers from stopping between a commit and what should have followed it. So far, in the TypeScript's order:
//! re-attaching runs (`Runs.reattach`), the merge queues (`Merges.reconcileAll`), then `startUnblocked` (the waiting
//! tasks whose dependencies merged; with no runs area, found and left waiting), the reviews and summaries left running
//! (`Reviews.reconcileAll`), the runs whose tokens weren't counted (`Tokens.countPending`) and the stack titles' pass a
//! minute on (`StackTitles.resume`, R3.6), then 4.8's restacks that were due (`Restack.resume`) and the stack levels to
//! link on GitHub (`GhStacks.linkAll`, in the background), and the workflow runs a restart interrupted
//! (`WorkflowEngine.resume`, R7.4, after the reviews). First of all, the worktrees a stopped server left in flux
//! (`Worktrees.recover`).

use huntaway_board::Areas;

use crate::flow_area::FlowArea;
use crate::git_area::GitArea;
use crate::runs_area::RunsArea;

/// Runs the reconcilers this host has, once.
pub async fn run(
    areas: &Areas,
    runs: Option<&RunsArea>,
    git: Option<&GitArea>,
    flow: Option<&FlowArea>,
) {
    // Worktrees a stopped server left half set up or half removed (4.1): marked failed, or ready or gone by their
    // folder, before anything sets one up again.
    if let Some(git) = git {
        git.worktrees.recover().await;
    }
    match runs {
        Some(runs) => {
            runs.runs.reattach().await;
            // 4.7: the merges queued when the server stopped start where their lanes are free.
            if let Some(flow) = flow {
                flow.merges.reconcile_all().await;
            }
            runs.runs.start_unblocked(None).await;
            // 4.6: reviews and summaries left running whose threads have no run going end as their runs did.
            if let Some(flow) = flow {
                flow.reviews.reconcile_all().await;
                // 6.6: workflow runs a restart interrupted go on (`WorkflowEngine.resume`).
                if let Err(e) = flow.engine.resume().await {
                    tracing::error!(
                        module = "recovery",
                        "resuming the workflow runs failed: {e:?}"
                    );
                }
            }
            // The runs that ended and weren't counted (R3.6).
            runs.tokens.count_pending(None).await;
            // 4.8: a minute on, the open stacks whose titles weren't written from what their levels say now.
            runs.stack_titles.resume();
        }
        None => {
            if let Err(e) = areas.dependencies_reconcile(None) {
                tracing::error!(
                    module = "recovery",
                    "the dependencies' reconcile failed: {e:?}"
                );
            }
        }
    }
    if let Some(git) = git {
        // 4.8: the restacks that were due when the server stopped, and the stack levels to link on GitHub (both in the
        // background; the port is bound already, so the links' gh calls don't hold up the start).
        git.restack.resume().await;
        git.github.stacks.link_all();
    }
}

//! Startup step 5 (apps/server/src/lifecycle/Recovery.ts): every reconciler called once, which is how the server
//! recovers from stopping between a commit and what should have followed it. So far, in the TypeScript's order:
//! re-attaching runs (`Runs.reattach`), the merge queues (`Merges.reconcileAll`), then `startUnblocked` (the waiting
//! tasks whose dependencies merged; with no runs area, found and left waiting), the reviews and summaries left running
//! (`Reviews.reconcileAll`), then 4.8's restacks that were due (`Restack.resume`) and the stack levels to link on
//! GitHub (`GhStacks.linkAll`, in the background), and last the stack titles not written from what their levels say
//! now (`StackTitles.resume`, a minute on). The rest join with their areas: worktrees in flux (R5), workflow runs (R7),
//! pending token counts (R3.6).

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
            }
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
    // 4.8: a minute on, the open stacks whose titles weren't written from what their levels say now (in the
    // background).
    if let Some(flow) = flow {
        flow.stack_titles.resume();
    }
}

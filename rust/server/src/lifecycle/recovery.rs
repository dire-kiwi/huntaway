//! Startup step 5 (apps/server/src/lifecycle/Recovery.ts): every reconciler called once, which is how the server
//! recovers from stopping between a commit and what should have followed it. So far, in the TypeScript's order:
//! re-attaching runs (`Runs.reattach`), then `startUnblocked` (the waiting tasks whose dependencies merged; with no runs
//! area, found and left waiting), the runs whose tokens weren't counted (`Tokens.countPending`) and the stack titles'
//! pass a minute on (`StackTitles.resume`, R3.6). The rest join with their areas: worktrees in flux (R5), the merge
//! queues (R5), reviews (R4), workflow runs (R7), restacks and GitHub stacks (R5).

use huntaway_board::Areas;

use crate::runs_area::RunsArea;

/// Runs the reconcilers this host has, once.
pub async fn run(areas: &Areas, runs: Option<&RunsArea>) {
    match runs {
        Some(runs) => {
            runs.runs.reattach().await;
            runs.runs.start_unblocked(None).await;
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
}

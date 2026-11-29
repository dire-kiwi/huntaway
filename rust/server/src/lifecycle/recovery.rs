//! Startup step 5 (apps/server/src/lifecycle/Recovery.ts): every reconciler called once, which is how the server
//! recovers from stopping between a commit and what should have followed it. So far, in the TypeScript's order:
//! re-attaching runs (`Runs.reattach`), then `startUnblocked` (the waiting tasks whose dependencies merged; with no runs
//! area, found and left waiting), then 4.8's restacks that were due (`Restack.resume`) and the stack levels to link on
//! GitHub (`GhStacks.linkAll`, in the background). The rest join with their areas: worktrees in flux (R5), orphaned
//! prompts (R4), the merge queues (R5), reviews (R4), workflow runs (R7), tool calls (R4), pending token counts (R3.6),
//! stack titles (R5).

use huntaway_board::Areas;

use crate::git_area::GitArea;
use crate::runs_area::RunsArea;

/// Runs the reconcilers this host has, once.
pub async fn run(areas: &Areas, runs: Option<&RunsArea>, git: Option<&GitArea>) {
    match runs {
        Some(runs) => {
            runs.runs.reattach().await;
            runs.runs.start_unblocked(None).await;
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

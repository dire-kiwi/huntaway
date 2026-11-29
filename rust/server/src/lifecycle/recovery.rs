//! Startup step 5 (apps/server/src/lifecycle/Recovery.ts): every reconciler called once, which is how the server
//! recovers from stopping between a commit and what should have followed it. So far the dependencies (the waiting tasks
//! whose dependencies merged, found and left waiting until agents run). In the TypeScript's order, the rest join with
//! their areas: worktrees in flux (R5), orphaned prompts (R4), re-attaching runs (R3), the merge queues (R5),
//! `startUnblocked` (here), reviews (R4), workflow runs (R7), restacks and GitHub stacks (R5), tool calls (R4),
//! pending token counts (R3), stack titles (R5).

use huntaway_board::Areas;

/// Runs the reconcilers this host has, once.
pub fn run(areas: &Areas) {
    if let Err(e) = areas.dependencies_reconcile(None) {
        tracing::error!(
            module = "recovery",
            "the dependencies' reconcile failed: {e:?}"
        );
    }
}

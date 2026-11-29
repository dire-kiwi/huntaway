//! Startup step 5 (apps/server/src/lifecycle/Recovery.ts; docs/plan/06-server.md, Startup): every reconciler, once,
//! after the areas are built and the reactor runs and before the server listens. It is how the server recovers from
//! stopping between a commit and what should have followed it.
//!
//! A skeleton (R1.5): none of the areas it calls is ported yet. Each step is the TS call, as a comment, in its order;
//! the task that ports an area puts the call in its place. A read-only server runs none of this.

use crate::rpc::Server;

/// Runs every reconciler once, in the TS server's order.
pub async fn recover(_server: &Server) {
    // 4.1: worktrees.recover: worktrees left half set up are marked failed; half removed, ready or gone by their folder.
    // permissions.expireOrphans: prompts whose run had already ended expire.
    // runs.reattach: the runs that had not exited are adopted (their open prompts asked again) or ended.
    // 4.7: merges.reconcileAll: the merges queued when the server stopped start where their lanes are free.
    // runs.startUnblocked(null): the waiting tasks whose dependencies merged start.
    // 4.6: reviews.reconcileAll: reviews and summaries left running with no run going end as their runs did.
    // 6.6: workflowEngine.resume: workflow runs a restart interrupted go on.
    // 4.8: restack.resume, and ghStacks.linkAll once the server listens (in the background).
    // toolCalls.resume: board calls cut short are run again if safe, else answered that they were interrupted.
    // tokens.countPending(null): the runs that ended while the server was down have their tokens counted.
    // 4.8: stackTitles.resume, a minute on (in the background).
    tracing::debug!(
        module = "recovery",
        "recovery: nothing to reconcile on this host yet"
    );
}

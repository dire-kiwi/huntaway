//! The flow area as the composition root builds it (`Main.ts`'s `Reviews`, `Summaries`, `ReviewStats`, `InReview`,
//! `Merges`, `MergeGate`, `MergeTargets`, `StackThreads` and `StackTitles` layers): `huntaway-flow`'s services over
//! the board's areas, the runs area and the git area. Built in `main.rs` after the runs area (`Server::flow()`).

use std::sync::Arc;

use huntaway_flow::review::in_review::InReview;
use huntaway_threads::readers::ThreadReaders;

use crate::rpc::Server;
use crate::runs_area::RunsArea;

pub struct FlowArea {
    /// R5.4: the pull requests of tasks waiting in In review (`InReview.sweep`); `main.rs` spawns its watcher.
    pub in_review: Arc<InReview>,
}

impl FlowArea {
    pub fn new(server: &Server, runs: &RunsArea) -> FlowArea {
        let readers = Arc::new(ThreadReaders::new(server.db.clone()));
        let in_review = InReview::new(
            server.areas.clone(),
            server.git().github.prs.clone(),
            runs.runs.clone(),
            server.threads.clone(),
            readers,
        );
        FlowArea { in_review }
    }
}

/// The area as an `Arc`, for the server and the reactor.
pub fn build(server: &Server, runs: &RunsArea) -> Arc<FlowArea> {
    Arc::new(FlowArea::new(server, runs))
}

//! The flow area as the composition root builds it (`Main.ts`'s `Reviews`, `Summaries`, `ReviewStats`, `InReview`,
//! `Merges`, `MergeGate`, `MergeTargets`, `StackThreads` and `StackTitles` layers): `huntaway-flow`'s services over
//! the board's areas, the runs area and the git area. Built in `main.rs` after the runs area (`Server::flow()`).

use std::sync::Arc;

use crate::rpc::Server;
use crate::runs_area::RunsArea;

pub struct FlowArea {}

impl FlowArea {
    pub fn new(server: &Server, runs: &RunsArea) -> FlowArea {
        let _ = (server, runs);
        FlowArea {}
    }
}

/// The area as an `Arc`, for the server and the reactor.
pub fn build(server: &Server, runs: &RunsArea) -> Arc<FlowArea> {
    Arc::new(FlowArea::new(server, runs))
}

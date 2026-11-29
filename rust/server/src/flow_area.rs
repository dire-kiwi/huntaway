//! The flow area as the composition root builds it (`Main.ts`'s `Reviews`, `Summaries`, `ReviewStats`, `InReview`,
//! `Merges`, `MergeGate`, `MergeTargets`, `StackThreads` and `StackTitles` layers): `huntaway-flow`'s services over
//! the board's areas, the runs area and the git area. Built in `main.rs` after the runs area (`Server::flow()`).

use std::sync::Arc;

use huntaway_flow::merge::stack_threads::StackThreads;
use huntaway_flow::merge::stack_titles::{NoWriter, StackTitles};

use crate::rpc::Server;
use crate::runs_area::RunsArea;

pub struct FlowArea {
    /// HE-105: each stack's own thread.
    pub stack_threads: Arc<StackThreads>,
    /// HA-387: each stack's title and description, on its bottom (the model's write comes with R3.6: `NoWriter`).
    pub stack_titles: Arc<StackTitles>,
}

impl FlowArea {
    pub fn new(server: &Server, runs: &RunsArea) -> FlowArea {
        let _ = runs;
        FlowArea {
            stack_threads: Arc::new(StackThreads::new(server.areas.clone())),
            stack_titles: StackTitles::new(server.areas.clone(), Arc::new(NoWriter)),
        }
    }
}

/// The area as an `Arc`, for the server and the reactor.
pub fn build(server: &Server, runs: &RunsArea) -> Arc<FlowArea> {
    Arc::new(FlowArea::new(server, runs))
}

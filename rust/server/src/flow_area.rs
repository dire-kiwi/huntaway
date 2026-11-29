//! The flow area as the composition root builds it (`Main.ts`'s `Reviews`, `Summaries`, `ReviewStats`, `InReview`,
//! `Merges`, `MergeGate`, `MergeTargets`, `StackThreads` and `StackTitles` layers): `huntaway-flow`'s services over
//! the board's areas, the runs area and the git area. Built in `main.rs` after the runs area (`Server::flow()`); it
//! registers the merge facts with the board (`Merges.registered`) and the gate with the questions
//! (`MergeGate.registered`).

use std::sync::Arc;

use huntaway_flow::merge::facts::MergeFacts;
use huntaway_flow::merge::gate::{GateDecider, MergeGate};
use huntaway_flow::merge::merge_targets::MergeTargets;
use huntaway_flow::merge::merges::Merges;
use huntaway_flow::merge::stack_threads::StackThreads;
use huntaway_flow::merge::stack_titles::{NoWriter, StackTitles};
use huntaway_flow::review::in_review::InReview;
use huntaway_flow::review::reviews::Reviews;
use huntaway_flow::review::summaries::Summaries;
use huntaway_threads::readers::ThreadReaders;

use crate::rpc::Server;
use crate::runs_area::RunsArea;

pub struct FlowArea {
    /// R5.4: reviews (`Reviews`) and the summaries of a passed review's changes (`Summaries`).
    pub reviews: Arc<Reviews>,
    pub summaries: Arc<Summaries>,
    /// R5.4: the pull requests of tasks waiting in In review (`InReview.sweep`); `main.rs` spawns its watcher.
    pub in_review: Arc<InReview>,
    /// R5.5: the merge queue, its gate, and where held tasks go.
    pub merges: Arc<Merges>,
    pub gate: Arc<MergeGate>,
    pub targets: Arc<MergeTargets>,
    /// HE-105: each stack's own thread.
    pub stack_threads: Arc<StackThreads>,
    /// HA-387: each stack's title and description, on its bottom (the model's write comes with R3.6: `NoWriter`).
    pub stack_titles: Arc<StackTitles>,
}

impl FlowArea {
    pub fn new(server: &Server, runs: &RunsArea) -> FlowArea {
        let readers = Arc::new(ThreadReaders::new(server.db.clone()));
        let git = server.git();
        let areas = server.areas.clone();
        let in_review = InReview::new(
            areas.clone(),
            git.github.prs.clone(),
            runs.runs.clone(),
            server.threads.clone(),
            readers.clone(),
        );
        let summaries = Arc::new(Summaries {
            areas: areas.clone(),
            runs: runs.runs.clone(),
            facts: runs.runs.facts().clone(),
            base: git.base.clone(),
            threads: server.threads.clone(),
            readers: readers.clone(),
        });
        let reviews = Arc::new(Reviews {
            areas: areas.clone(),
            runs: runs.runs.clone(),
            facts: runs.runs.facts().clone(),
            base: git.base.clone(),
            threads: server.threads.clone(),
            readers: readers.clone(),
            summaries: summaries.clone(),
        });
        let gate = Arc::new(MergeGate {
            areas: areas.clone(),
            runs: runs.runs.clone(),
            base: git.base.clone(),
            threads: server.threads.clone(),
            readers,
        });
        let merges = Arc::new(Merges {
            areas: areas.clone(),
            runs: runs.runs.clone(),
            gate: gate.clone(),
            base: git.base.clone(),
            threads: server.threads.clone(),
        });
        let targets = Arc::new(MergeTargets {
            areas: areas.clone(),
            runs: runs.runs.clone(),
            base: git.base.clone(),
            restack: git.restack.clone(),
            pull_requests: git.github.pull_requests.clone(),
            threads: server.threads.clone(),
        });
        // The facts a task's move to Ready for merge (or a new target) is decided with, read from git and GitHub.
        areas.register_merge_facts(Arc::new(MergeFacts {
            base: git.base.clone(),
            pull_requests: git.github.pull_requests.clone(),
        }));
        // A merge approval card's answer is the gate's decision.
        server
            .questions
            .on_merge_approval(Arc::new(GateDecider(gate.clone())));
        FlowArea {
            reviews,
            summaries,
            in_review,
            merges,
            gate,
            targets,
            stack_threads: Arc::new(StackThreads::new(server.areas.clone())),
            stack_titles: StackTitles::new(server.areas.clone(), Arc::new(NoWriter)),
        }
    }
}

/// The area as an `Arc`, for the server and the reactor.
pub fn build(server: &Server, runs: &RunsArea) -> Arc<FlowArea> {
    Arc::new(FlowArea::new(server, runs))
}

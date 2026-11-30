//! Huntaway's runs (apps/server/src/runs; docs/plan/07-agents.md, The run folder and The run; HE-141, R3.1): an agent
//! process working on one thread, started under `ia-shim` so that it outlives the server, and followed through the
//! files of its folder. The server never holds a pipe to an agent.
//!
//! - [`dir::RunDir`]: the run folders (`<data dir>/runs/<run id>/`), this boot's id, `run.json`; each folder's files
//!   are `huntaway_store::datadir::run::RunFolder`'s, byte for byte the TypeScript's.
//! - [`shim::Shim`]: finding `ia-shim`, starting a run under it (detached, with the agent's environment), and the
//!   signals the server sends a run's process group, guarded by the boot id; stopping a vanished shim's agent
//!   (`orphan`) and an agent a launch gave up on (`reap`), also after a restart.
//! - [`repo::RunRepo`]: the `runs` table over [`huntaway_platform::db::Db`] (the statements are
//!   `huntaway_store::rows::run`'s, for a caller's own transaction).
//! - [`output::RunOutput`]: what the follower does with each line (the drivers' line handlers, R3.2), and
//!   [`output::LogOutput`], which logs and drops.
//! - [`follower::RunFollower`]: one task per live run reading its output from the saved offset, handing on whole lines,
//!   and offering `Change::RunExited` once it has exited and everything is read.
//! - [`recovery::Recovery`]: what a starting server does with the runs it finds (`Runs.reattach`'s run half).
//!
//! The binary `fake-claude` (src/bin/fake-claude.rs) is a stand-in `claude` for tests, as packages/testing's.

pub mod background;
pub mod claude;
pub mod codex;
pub mod dev_servers;
pub mod dir;
pub mod ends;
pub mod finish;
pub mod follower;
pub mod hooks;
pub mod input;
pub mod launch;
pub mod leftovers;
pub mod output;
pub mod permissions;
pub mod port_forwards;
pub mod queue;
pub mod recovery;
pub mod repo;
pub mod requests;
pub mod run_hooks;
pub mod service;
pub mod sets;
pub mod shim;
pub mod task_tmp;
pub mod waits;

pub use huntaway_store::rows::run::{
    NewRun, RunColumns, RunKind, RunPhase, RunRow as Run, StopState,
};

/// How a run ended (docs/plan/07-agents.md, When a run ends).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    Cancelled,
    Failed { reason: String },
}

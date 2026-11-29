//! Codex (apps/server/src/agents/codex; docs/plan/07-agents.md, Codex; HE-141, R6.1): what a run is started with
//! ([`spec`], [`launch`], [`servers`]), the adapter between a run's files and `codex app-server` ([`adapter`], over
//! [`rpc`]), the lines it writes ([`lines`]) and what they make of the thread ([`translate`], over [`items`]), its
//! requests to the board ([`requests`]), and the one-off questions the board asks Codex ([`queries`]).

pub mod adapter;
pub mod items;
pub mod launch;
pub mod lines;
pub mod queries;
pub mod requests;
pub mod rpc;
pub mod servers;
pub mod spec;
pub mod translate;

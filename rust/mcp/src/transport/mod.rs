//! How agents reach the board's MCP servers: over HTTP ([`http`]), in process on a Claude run's output and input
//! ([`control`]), and as Codex's dynamic tools ([`codex`]).

pub mod codex;
pub mod control;
pub mod http;

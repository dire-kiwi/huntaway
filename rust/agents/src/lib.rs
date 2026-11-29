//! Huntaway's agent drivers (apps/server/src/agents; docs/plan/07-agents.md, The two drivers; HE-141, R3.2).
//!
//! - [`agent_tools`]: skills and MCP servers for agents (R7.2).
//! - [`claude`]: Claude Code's launch, its stream-json lines and their translation into thread events, all pure.
//! - [`rules`]: the approval rules' Claude half (the defaults, the hooks a run is launched with).
//! - [`prompts`]: what a run is told (`Prompts.ts`): the facts the prompt builders read, gathered from the board.
//! - [`json`]: JSON as the TypeScript handles it (numbers as JavaScript writes them, Effect's optional keys).

pub mod agent_tools;
pub mod claude;
pub mod json;
pub mod prompts;
pub mod rules;

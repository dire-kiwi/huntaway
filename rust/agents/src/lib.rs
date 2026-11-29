//! Huntaway's agent drivers (apps/server/src/agents; docs/plan/07-agents.md, The two drivers; HE-141, R3.2).
//!
//! - [`agent_tools`]: skills and MCP servers for agents (R7.2).
//! - [`claude`]: Claude Code's launch, its stream-json lines and their translation into thread events, all pure.
//! - [`rules`]: the approval rules' Claude half (the defaults, the hooks a run is launched with).
//! - [`prompts`]: what a run is told (`Prompts.ts`): the facts the prompt builders read, gathered from the board.
//! - [`json`]: JSON as the TypeScript handles it (numbers as JavaScript writes them, Effect's optional keys).
//! - [`tokens`]: runs' tokens counted from their output (`Tokens`), and the side calls' (`SideCalls`) (R3.6).
//! - [`titles`]: task titles (`Titles`), stack titles (`titles::stack`), the model behind both (`TitleModel`) (R3.6).
//! - [`usage_window`]: restarting configs' 5-hour windows (`UsageWindow`, `WindowPrompt`) (R3.6).
//! - [`config_env`]: what a one-off `claude` gets of its config (its folder, its proxy).

pub mod agent_tools;
pub mod claude;
pub mod config_env;
pub mod context_meter;
pub mod json;
pub mod prompts;
pub mod rules;
pub mod titles;
pub mod tokens;
pub mod usage_window;

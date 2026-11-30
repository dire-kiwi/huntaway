//! Huntaway's agent drivers (apps/server/src/agents; docs/plan/07-agents.md, The two drivers; HE-141, R3.2, R6.1,
//! R6.2).
//!
//! - [`agent_tools`]: skills and MCP servers for agents (R7.2).
//! - [`claude`]: Claude Code's launch, its stream-json lines and their translation into thread events, all pure.
//! - [`codex`]: Codex's: the launch, the adapter (`huntaway-rs codex-run`, between a run's files and `codex
//!   app-server`), the lines the adapter writes and their translation, its requests, and the one-off queries.
//! - [`acp`]: ACP agents' (the Agent Client Protocol): the launch and the adapter (`huntaway-rs acp-run`), which writes
//!   Codex's lines, so the Codex translator and line handler take an ACP run.
//! - [`rules`]: the approval rules' Claude half (the defaults, the hooks a run is launched with).
//! - [`prompts`]: what a run is told (`Prompts.ts`): the facts the prompt builders read, gathered from the board.
//! - [`json`]: JSON as the TypeScript handles it (numbers as JavaScript writes them, Effect's optional keys).
//! - [`tokens`]: runs' tokens counted from their output (`Tokens`), and the side calls' (`SideCalls`) (R3.6).
//! - [`titles`]: task titles (`Titles`), stack titles (`titles::stack`), the model behind both (`TitleModel`) (R3.6).
//! - [`usage_window`]: restarting configs' 5-hour windows (`UsageWindow`, `WindowPrompt`) (R3.6).
//! - [`config_env`]: what a one-off `claude` gets of its config (its folder, its proxy).

pub mod acp;
pub mod agent_tools;
pub mod claude;
pub mod codex;
pub mod config_env;
pub mod context_meter;
pub mod json;
pub mod prompts;
pub mod rules;
pub mod titles;
pub mod tokens;
pub mod usage_window;

/// A Codex or ACP run can't be started (`LaunchRefused`): its text is the run's end's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchRefused(pub String);

impl std::fmt::Display for LaunchRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LaunchRefused {}

/// The adapters a run's agent runs under ia-shim (`huntaway-rs codex-run <dir>/codex.json`, `huntaway-rs acp-run
/// [--list-models] <spec.json>`), as `main` hands them its arguments before anything of the server: the exit code, or
/// None for another command.
pub fn run_adapter(name: &str, args: &[String]) -> Option<i32> {
    match name {
        "codex-run" => Some(codex::adapter::main(args)),
        "acp-run" => Some(acp::main(args)),
        _ => None,
    }
}

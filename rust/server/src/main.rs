//! Huntaway: a kanban board for orchestrating Claude Code and Codex agents. The server, in Rust (docs/plan/17-rust.md).

// Parts of the areas that are here already wait for those that aren't yet (docs/plan/17-rust.md).
#![allow(dead_code)]

mod agents;
mod analytics;
mod app;
mod asana;
mod assistant;
mod automations;
mod board;
mod cli;
mod contract;
mod docs;
mod error;
mod git;
mod github;
mod hosts;
mod http;
mod images;
mod learning;
mod lsp;
mod mcp;
mod merge;
mod permissions;
mod platform;
mod profiles;
mod projects;
mod prompts;
mod push;
mod reactor;
mod review;
mod rpc;
mod runs;
mod serve;
mod servers;
mod settings;
mod speech;
mod tasks;
mod terminal;
#[cfg(test)]
mod testing;
mod threads;
mod workflows;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("huntaway: {e}");
            return ExitCode::FAILURE;
        }
    };
    let code = runtime.block_on(cli::run(&args));
    // What still runs in the background isn't waited for.
    runtime.shutdown_background();
    ExitCode::from(code)
}

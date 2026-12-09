//! ACP agents (apps/server/src/agents/acp, acp-run.ts, agents/AcpQueries.ts; docs/plan/07-agents.md, ACP agents;
//! HE-141, R6.2): any agent that speaks the Agent Client Protocol, Google's Antigravity (`agy acp`) by default.
//!
//! - [`spec`]: `acp.json`, what the adapter is started with; [`launch`]: `acp_launch`, the run's launch.
//! - [`protocol`]: what the adapter reads of ACP, leniently; [`map`]: its messages as Codex-shaped output lines, pure;
//!   [`mcp`]: the MCP server and tool a call is of;
//!   [`session`]: the model, effort and mode a session is set to; [`diff`]: a file change's unified diff.
//! - [`rpc`]: the agent's process and JSON-RPC; [`setup`]: a session's start; [`run`]: the adapter (`huntaway-rs
//!   acp-run <run dir>/acp.json`); [`models`]: `acp-run --list-models`.
//! - [`queries`]: `AcpQueries`, a config's models for `configs.models`, and an Antigravity config's plan limits ([`usage`]).
//! - [`js`]: JSON as `JSON.stringify` writes it, for the adapter's lines.

pub mod diff;
pub mod js;
pub mod launch;
pub mod map;
pub mod mcp;
pub mod models;
pub mod protocol;
pub mod queries;
pub mod rpc;
pub mod run;
pub mod session;
pub mod setup;
pub mod spec;
pub mod usage;

use std::sync::Arc;

use run::{AdapterIo, CANCEL_GRACE, run_adapter};
use setup::Failure;

/// `huntaway-rs acp-run [--list-models] <spec.json>` over `io`: the exit code (0 once the run's work is done; 1 with
/// why on its stderr; 3 for `--list-models` of an agent that needs a sign-in).
pub async fn acp_run(args: &[String], io: AdapterIo) -> i32 {
    let listing = args.first().map(String::as_str) == Some("--list-models");
    let spec_path = if listing { args.get(1) } else { args.first() };
    let warn = io.warn.clone();
    let said = |reason: &str| warn(&format!("huntaway acp-run: {reason}"));
    let Some(spec_path) = spec_path.filter(|p| !p.is_empty()) else {
        said("usage: huntaway acp-run [--list-models] <spec.json>");
        return 1;
    };
    if listing {
        return match models::list_models(spec_path, io).await {
            Ok(()) => 0,
            Err(f) => {
                said(&f.reason());
                if matches!(f, Failure::SignIn(_)) {
                    3
                } else {
                    1
                }
            }
        };
    }
    match run_adapter(spec_path, io).await {
        Ok(()) => 0,
        Err(reason) => {
            said(&reason);
            1
        }
    }
}

/// Writes all of `bytes` to `fd` at once: a non-blocking pipe full for a moment is written again; a reader that's gone
/// (EPIPE) ends the writing.
fn write_all(fd: i32, bytes: &[u8]) {
    let mut at = 0;
    while at < bytes.len() {
        // SAFETY: a write of the rest of `bytes`, which outlives the call.
        let n = unsafe { libc::write(fd, bytes[at..].as_ptr().cast(), bytes.len() - at) };
        if n >= 0 {
            at += n as usize;
            continue;
        }
        let e = std::io::Error::last_os_error();
        if !matches!(
            e.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
        ) {
            return;
        }
    }
}

/// `huntaway-rs acp-run [--list-models] <spec.json>`: the exit code. Its stdout is the run's `out.jsonl`, its stderr
/// `err.log`, its stdin the prompt and then `input.jsonl`. The launcher for `mcp-stdio` is `HUNTAWAY_EXE`, else this
/// binary.
pub fn main(args: &[String]) -> i32 {
    let exe = std::env::var("HUNTAWAY_EXE")
        .ok()
        .filter(|e| !e.is_empty())
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        });
    let io = AdapterIo {
        stdin: Box::new(tokio::io::stdin()),
        write_line: Arc::new(|line: &str| write_all(1, format!("{line}\n").as_bytes())),
        warn: Arc::new(|line: &str| write_all(2, format!("{line}\n").as_bytes())),
        version: huntaway_platform::config::VERSION.into(),
        exe,
        cancel_grace: CANCEL_GRACE,
        agent_env: vec![],
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            write_all(2, format!("huntaway acp-run: {e}\n").as_bytes());
            return 1;
        }
    };
    let code = runtime.block_on(acp_run(args, io));
    // Its stdin may still be open (the board's input file): the process ends here, once the agent is closed.
    std::process::exit(code)
}

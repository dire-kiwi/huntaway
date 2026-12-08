//! Huntaway's MCP servers (apps/server/src/mcp; docs/plan/07-agents.md, Board tools; HE-141, R4.1): what agents call
//! the board with.
//!
//! - [`jsonrpc`]: the JSON-RPC the servers speak, read leniently; the answers' shapes; a call's result as the agent
//!   is given it.
//! - [`tool`]: the servers' names, who is calling ([`tool::Caller`]), how a call comes out, the argument check.
//! - [`params`]: a tool's arguments decoded as Effect decodes them, with Effect's messages (`src/fixtures/params.json`).
//! - [`servers`]: the servers and their tools; `initialize`, `ping`, `tools/list` per caller's audience.
//! - [`repo`]: `mcp_calls`. [`calls`]: the dispatcher, at most once per call id, its gates, resuming after a restart.
//! - [`hooks`]: what the dispatcher asks of the areas above it (waits, permissions, approval rules).
//! - [`transport`]: over HTTP (`/api/mcp/<run>/<server>`), in process for Claude runs (`mcp_message`), and Codex's
//!   dynamic tools.
//! - [`plugins`]: the plugins' servers, pages, calls and routes, run by the Node plugin host (R7.13).
//! - [`images`]: the images agents generate and edit with Antigravity, the projects' galleries, and the `images` server
//!   (HE-148, HE-153).
//! - [`builtin`]: every built-in server's tools, stubs until the composition root adds their areas'. [`automations`]: the automation tools
//!   (R7.3) and [`workflows`]: the workflow tools (R7.4), put in their stubs' places by the composition root.
//!   [`stdio`]: the `mcp-stdio` bridge.
//!
//! [`Mcp`] is the area as the composition root builds it.

pub mod across;
pub mod automations;
pub mod board;
pub mod builtin;
pub mod calls;
pub mod gh;
pub mod hooks;
pub mod images;
pub mod js;
pub mod jsonrpc;
pub mod params;
pub mod plugins;
pub mod repo;
pub mod servers;
pub mod stdio;
pub mod tool;
pub mod tools;
pub mod transport;
pub mod workflows;

use std::sync::Arc;

pub use huntaway_runs::Run;

use crate::calls::{Parts, ToolCalls};
use crate::servers::McpServers;
use crate::transport::control::McpControl;

/// Where a run's board servers are (agents/claude/launch.ts `mcp.url`): `<internal url>/api/mcp/<run id>/`, each
/// server's name after it, with the run's secret as the bearer token.
pub fn run_url(internal_url: &str, run: &str) -> String {
    format!("{}/api/mcp/{run}/", internal_url.trim_end_matches('/'))
}

/// The MCP area: the servers with the built-in tools, the dispatcher, and the in-process transport.
pub struct Mcp {
    pub servers: Arc<McpServers>,
    pub calls: Arc<ToolCalls>,
    pub control: McpControl,
}

impl Mcp {
    /// Over `parts` (whose `servers` it registers the built-in tools on).
    pub fn new(parts: Parts) -> Mcp {
        builtin::register(&parts.servers, parts.db.clone());
        let servers = parts.servers.clone();
        let calls = Arc::new(ToolCalls::new(parts));
        Mcp {
            control: McpControl::new(calls.clone()),
            servers,
            calls,
        }
    }

    /// The HTTP routes, the runs' secrets made from the board token `token`.
    pub fn router(&self, token: &str) -> axum::Router {
        transport::http::router(Arc::new(transport::http::Http {
            calls: self.calls.clone(),
            token: token.to_owned(),
        }))
    }

    /// Startup's part (Recovery): the calls a stopped server left executing are taken up again, and finished calls
    /// are pruned hourly.
    pub fn start(&self) {
        self.calls.resume();
        self.calls.prune_hourly();
    }
}

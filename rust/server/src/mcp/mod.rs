//! The MCP servers the board gives its agents (docs/plan/08-mcp.md).

use serde_json::{Value, json};

use crate::app::Inner;
use crate::contract::types::Task;

pub const PROTOCOL: &str = "2025-11-25";

/// A server of a plugin's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginServer {
    pub name: String,
    pub pre_approved: bool,
    pub tools: Vec<String>,
}
/// The servers there are, or those a run is given.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Served {
    pub gh: bool,
    pub desktop: bool,
    pub spaces: bool,
    pub browser: bool,
    pub settings: bool,
    pub plugins: Vec<PluginServer>,
}

pub fn served(_app: &Inner) -> Served {
    Served::default()
}
/// What the board's own server says of itself to a thread's agent.
pub fn manifest(app: &Inner, _task: &Task) -> Value {
    json!({
        "initializeResult": {"protocolVersion": PROTOCOL, "capabilities": {"tools": {}}, "serverInfo": {"name": "huntaway", "version": app.config.version}},
        "toolsListResult": {"tools": []},
    })
}
/// Lets go of the calls of a run that ended.
pub fn ended(_app: &crate::app::App, _run: &crate::runs::run::Run) {}

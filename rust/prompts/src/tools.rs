//! The board's MCP servers' tools as `tools/list` shows them: each tool's name, description and JSON Schema, and on the
//! servers other than the board's own its `readOnlyHint`, in each server's order.
//!
//! `fixtures/tools.json` is written by `scripts/fixtures.mjs` from the TypeScript server's tool definitions (`Tool.make` in
//! mcp/tools/, desktop/, spaces/, browser/, images/, listed as mcp/tool.ts `listed` and mcp/McpServers.ts `listedOn` list
//! them), so descriptions and argument schemas are the TypeScript's byte for byte, keys in the same order. Beside each
//! listing, `meta` has what the dispatcher reads of the tool (mcp/tool.ts's annotations), which `tools/list` doesn't
//! show.

use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::{Map, Value};

/// A tool as `tools/list` shows it (mcp/tool.ts `ListedTool`): serialize `listed` as it is for the answer.
#[derive(Clone, Debug, Deserialize)]
pub struct Tool {
    pub listed: Map<String, Value>,
    pub meta: ToolMeta,
}

impl Tool {
    pub fn name(&self) -> &str {
        self.listed
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    pub fn description(&self) -> Option<&str> {
        self.listed.get("description").and_then(Value::as_str)
    }

    pub fn input_schema(&self) -> &Value {
        self.listed.get("inputSchema").unwrap_or(&Value::Null)
    }
}

/// What the dispatcher knows of a tool (mcp/tool.ts's annotations).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ToolMeta {
    /// A call of it found executing after a restart may run again.
    pub rerunnable: bool,
    /// A review thread may call it.
    pub for_reviewers: bool,
    /// Offered to review threads only.
    pub reviewers_only: bool,
    /// Offered to learning threads only.
    pub learning_only: bool,
    /// A thread in plan mode may call it.
    pub for_planning: bool,
    /// The kind of approval it asks the user for before it changes anything: `project`, `delete_task`, `automation`.
    pub approval_kind: Option<String>,
    /// It only reads (`readOnlyHint`).
    pub read_only: bool,
}

/// A server's tools, in its `tools/list` order.
#[derive(Clone, Debug, Deserialize)]
pub struct ServerTools {
    pub server: String,
    pub tools: Vec<Tool>,
}

/// The servers' tools as recorded from the TypeScript server.
pub const TOOLS_JSON: &str = include_str!("fixtures/tools.json");

/// Every server's tools the board has itself: the built-in `huntaway`, `gh`, `desktop`, `spaces`, `browser`, and `images`
/// (HE-148), which is defined as a plugin's is.
pub fn servers() -> &'static [ServerTools] {
    static SERVERS: OnceLock<Vec<ServerTools>> = OnceLock::new();
    SERVERS.get_or_init(|| {
        serde_json::from_str(TOOLS_JSON).expect("src/fixtures/tools.json is the fixtures script's")
    })
}

/// A server's tools, in order.
pub fn server_tools(server: &str) -> Option<&'static [Tool]> {
    servers()
        .iter()
        .find(|s| s.server == server)
        .map(|s| s.tools.as_slice())
}

/// A server's tool by name.
pub fn tool(server: &str, name: &str) -> Option<&'static Tool> {
    server_tools(server)?.iter().find(|t| t.name() == name)
}

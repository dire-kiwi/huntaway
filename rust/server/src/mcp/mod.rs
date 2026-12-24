//! The MCP servers the board gives its agents (docs/plan/08-mcp.md): the board's own tools, `gh`, and those that drive
//! what is on this computer. What they say of their tools is in `tools.json`, which `rust/server/tools.mjs` writes.

pub mod across;
pub mod calls;
pub mod control;
pub mod http;
mod schema;
pub mod tools;

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents::access::{BOARD_SERVER, GH_SERVER};
use crate::agents::claude::launch::SETTINGS_SERVER;
use crate::app::Inner;
use crate::contract::types::{PermissionMode, Profile, Task, TaskKind, TaskType};
use crate::error::Error;
use crate::runs::dir::McpRun;
use crate::runs::run::Run;

/// The version of the protocol a client that names none is answered with, and the one Claude Code is given.
const DEFAULT_PROTOCOL: &str = "2025-06-18";
pub const PROTOCOL: &str = "2025-11-25";

const METHOD_NOT_FOUND: i64 = -32601;
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;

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

/// A tool, as its server tells of it, and who may use it when.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Tool {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input: Value,
    /// It can be run again after the board's server went away in the middle of it.
    pub rerunnable: bool,
    pub reviewers: bool,
    pub reviewers_only: bool,
    pub learning: bool,
    pub assistant: bool,
    pub planning: bool,
    pub read_only: bool,
    /// The kind of its own approval, which it waits for before it does anything.
    pub approval: Option<String>,
}
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Server {
    title: String,
    instructions: Option<String>,
    pub tools: Vec<Tool>,
}

pub static SERVERS: LazyLock<BTreeMap<String, Server>> = LazyLock::new(|| serde_json::from_str(include_str!("tools.json")).expect("tools.json reads"));

pub fn is_board_tool(tool: &str) -> bool {
    find(BOARD_SERVER, tool).is_some()
}
pub fn find(server: &str, tool: &str) -> Option<&'static Tool> {
    SERVERS.get(server)?.tools.iter().find(|t| t.name == tool)
}

/// Whose list of the board's tools it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience {
    Thread,
    Review,
    Learning,
    Assistant,
}
impl Audience {
    pub fn of(task: &Task) -> Self {
        match (task.kind, task.task_type) {
            (TaskKind::Review, _) => Self::Review,
            (_, Some(TaskType::Learning)) => Self::Learning,
            (_, Some(TaskType::Assistant | TaskType::Routine)) => Self::Assistant,
            _ => Self::Thread,
        }
    }
    /// As its run was started.
    pub fn recorded(run: &McpRun) -> Self {
        match run {
            _ if run.review => Self::Review,
            _ if run.learning => Self::Learning,
            _ if run.assistant => Self::Assistant,
            _ => Self::Thread,
        }
    }
    fn is_offered(self, tool: &Tool) -> bool {
        match self {
            Self::Review => tool.reviewers,
            _ if tool.reviewers_only => false,
            _ if tool.learning => self == Self::Learning,
            _ if tool.assistant => self == Self::Assistant,
            _ => true,
        }
    }
}

fn listed(server: &str, audience: Audience) -> Vec<Value> {
    let board = server == BOARD_SERVER;
    let one = |t: &Tool| {
        let mut tool = json!({"name": t.name, "description": t.description, "inputSchema": t.input});
        if !board {
            tool["annotations"] = json!({"readOnlyHint": t.read_only});
        }
        tool
    };
    let tools = SERVERS.get(server).map(|s| s.tools.as_slice()).unwrap_or_default();
    tools.iter().filter(|t| !board || audience.is_offered(t)).map(one).collect()
}
fn introduction(app: &Inner, server: &str, protocol: &str, account: Option<&str>) -> Value {
    let about = SERVERS.get(server);
    let mut said = about.and_then(|s| s.instructions.clone());
    if let (Some(said), Some(account)) = (&mut said, account.filter(|_| server == GH_SERVER)) {
        said.push_str(&format!(" They act as the GitHub account {account}."));
    }
    let title = about.map_or(server, |s| s.title.as_str());
    let mut result = json!({"protocolVersion": protocol, "capabilities": {"tools": {}}, "serverInfo": {"name": title, "version": app.config.version}});
    if let Some(said) = said {
        result["instructions"] = said.into();
    }
    result
}

/// The servers of the board's that are there for agents now.
pub fn served(_app: &Inner) -> Served {
    Served { gh: true, settings: true, ..Served::default() }
}
/// What the board's own server says of itself to a thread's agent.
pub fn manifest(app: &Inner, task: &Task) -> Value {
    json!({
        "initializeResult": introduction(app, BOARD_SERVER, PROTOCOL, None),
        "toolsListResult": {"tools": listed(BOARD_SERVER, Audience::of(task))},
    })
}

// JSON-RPC, as MCP speaks it.

#[derive(Debug, PartialEq)]
enum Message<'a> {
    Request { id: &'a Value, method: &'a str, params: &'a Value },
    Note { method: &'a str, params: &'a Value },
}
fn is_id(v: &Value) -> bool {
    v.is_string() || v.is_number()
}
fn message(m: &Value) -> Message<'_> {
    let method = m["method"].as_str().unwrap_or_default();
    let (id, params) = (&m["id"], &m["params"]);
    if is_id(id) { Message::Request { id, method, params } } else { Message::Note { method, params } }
}
fn result(id: &Value, result: impl Into<Value>) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result.into()})
}
fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Answers what a client asks besides calling a tool.
fn answer(app: &Inner, server: &str, audience: Audience, request: (&Value, &str, &Value), account: Option<&str>) -> Value {
    let (id, method, params) = request;
    match method {
        "initialize" => result(id, introduction(app, server, params["protocolVersion"].as_str().unwrap_or(DEFAULT_PROTOCOL), account)),
        "ping" => result(id, json!({})),
        "tools/list" => result(id, json!({"tools": listed(server, audience)})),
        "resources/list" => result(id, json!({"resources": []})),
        "prompts/list" => result(id, json!({"prompts": []})),
        _ => rpc_error(id, METHOD_NOT_FOUND, &format!("method not found: {method}")),
    }
}

pub fn text_content(text: impl Into<String>, is_error: bool) -> Value {
    let mut content = json!({"content": [{"type": "text", "text": text.into()}]});
    if is_error {
        content["isError"] = true.into();
    }
    content
}
/// The mark of a board tool's answer that is content already, not a value to be written as JSON.
const CONTENT_MARK: &str = "huntaway/content";
pub fn board_content(mut content: Value) -> Value {
    content["_meta"] = json!({CONTENT_MARK: true});
    content
}
/// How the result of a call is told to its agent.
fn call_result(done: Told<Value>, server: &str) -> Value {
    match done {
        Err(e) => text_content(format!("Error: {}", e.message), true),
        Ok(mut value) if value["content"].is_array() && (server != BOARD_SERVER || value["_meta"][CONTENT_MARK] == true) => {
            if server == BOARD_SERVER {
                value.as_object_mut().map(|v| v.remove("_meta"));
            }
            value
        }
        Ok(value) => text_content(serde_json::to_string_pretty(&value).unwrap_or_default(), false),
    }
}

// The tools' own ground.

/// Why a tool did nothing, in words for its agent. Something that wasn't found here may be on another host.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolError {
    pub message: String,
    pub not_found: bool,
}
pub type Told<T> = Result<T, ToolError>;

pub fn no(message: impl Into<String>) -> ToolError {
    ToolError { message: message.into(), not_found: false }
}
/// Said without its "not found: ".
pub fn missing(what: impl Into<String>) -> ToolError {
    ToolError { message: what.into(), not_found: true }
}
impl From<Error> for ToolError {
    fn from(e: Error) -> Self {
        match e {
            Error::NotFound { what, id } => missing(format!("{what} {id}")),
            Error::Defect(why) => {
                crate::error!("mcp", "a tool failed: {why}");
                no(format!("The board failed: {}", why.lines().next().unwrap_or_default()))
            }
            other => no(other.text()),
        }
    }
}

/// Who calls: a run of a thread here, or an agent on another host, of which only the profile's name is known.
#[derive(Clone, Debug, Default)]
pub struct Caller {
    pub call: String,
    pub server: String,
    pub own: Option<(Run, Task)>,
    pub profile_id: Option<String>,
    pub profile: String,
    pub mode: PermissionMode,
    /// How many times agents have woken one another up to this one, without the user.
    pub hops: i64,
    /// The user lets them do so without end in this project.
    pub unlimited_hops: bool,
}
impl Caller {
    pub fn run(&self) -> Option<&Run> {
        self.own.as_ref().map(|o| &o.0)
    }
    pub fn task(&self) -> Option<&Task> {
        self.own.as_ref().map(|o| &o.1)
    }
    pub fn is_own(&self, board: &Profile) -> bool {
        self.profile_id.as_ref() == Some(&board.id)
    }
    /// The run and its thread, which some tools are for.
    pub fn local(&self, tool: &str) -> Told<(&Run, &Task)> {
        self.own.as_ref().map(|o| (&o.0, &o.1)).ok_or_else(|| no(format!("{tool} only works on the host the agent runs on")))
    }
}

/// The servers whose tools a run may call.
fn is_given(run: &McpRun, server: &str) -> bool {
    match server {
        BOARD_SERVER => !run.in_process,
        "desktop" => run.desktop,
        "spaces" => run.spaces,
        "browser" => run.browser,
        SETTINGS_SERVER => run.settings,
        _ => true,
    }
}

/// Lets go of the calls of a run that ended.
pub fn ended(app: &crate::app::App, run: &Run) {
    app.mcp.waits.stop(&run.id);
}

#[cfg(test)]
mod tests;

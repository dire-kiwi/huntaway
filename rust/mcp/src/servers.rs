//! The board's MCP servers (mcp/McpServers.ts; docs/plan/07-agents.md, Board tools): which tools each has, with their
//! handlers, and the part of the protocol that calls nothing (`initialize`, `ping`, `tools/list`). Areas add their
//! tools' handlers with [`McpServers::add`] (R4.3 the board's, R5.3 gh's…); [`crate::calls::ToolCalls`] runs the calls.
//!
//! A built-in tool's definition is the one recorded from the TypeScript ([`ToolDef::built_in`]: huntaway-prompts'
//! `tools.json` for its listing and what the dispatcher reads of it, `src/fixtures/params.json` for its parameters), so
//! `tools/list` is the TypeScript's byte for byte and its arguments are checked as Effect checks them.
//!
//! Not here: the plugins' servers (`define`, HE-34), which the Rust host doesn't run (R7.13).

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use futures_util::future::BoxFuture;
use huntaway_prompts::texts::server_info;
use huntaway_prompts::tools::ToolMeta;
use serde_json::{Map, Value, json};

use crate::jsonrpc::{METHOD_NOT_FOUND, RpcId, asked_protocol, rpc_error, rpc_result};
use crate::params::{self, Node};
use crate::tool::{
    Audience, BOARD_SERVER, BUILT_IN_SERVERS, Caller, ToolArguments, ToolError, is_built_in,
};

/// What a tool is: its listing, what the dispatcher knows of it, its argument names, and its parameters' schema.
#[derive(Debug, Clone)]
pub struct ToolDef {
    /// As `tools/list` shows it: name, description, inputSchema (and `annotations` on the servers but the board's).
    pub listed: Map<String, Value>,
    pub meta: ToolMeta,
    pub args: ToolArguments,
    /// What its arguments are decoded with (None: anything that passes the argument check).
    pub params: Option<Node>,
}

impl ToolDef {
    pub fn new(listed: Value, meta: ToolMeta, params: Option<Node>) -> ToolDef {
        let listed = match listed {
            Value::Object(o) => o,
            _ => Map::new(),
        };
        let args = ToolArguments::of(listed.get("inputSchema").unwrap_or(&Value::Null));
        ToolDef {
            listed,
            meta,
            args,
            params,
        }
    }

    /// A built-in server's tool as the TypeScript defines it.
    pub fn built_in(server: &str, name: &str) -> Option<ToolDef> {
        let tool = huntaway_prompts::tools::tool(server, name)?;
        Some(ToolDef::new(
            Value::Object(tool.listed.clone()),
            tool.meta.clone(),
            params::params(server, name).cloned(),
        ))
    }

    pub fn name(&self) -> &str {
        self.listed
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
    }
}

/// What a tool does with a call: its arguments (checked) and the caller, to its result or the error the agent is told.
pub type Handler = Arc<
    dyn Fn(Map<String, Value>, Caller) -> BoxFuture<'static, Result<Value, ToolError>>
        + Send
        + Sync,
>;

/// A tool with its handler: what `ToolCalls` runs.
#[derive(Clone)]
pub struct RegisteredTool {
    pub def: Arc<ToolDef>,
    pub handler: Handler,
    /// What the arguments become before they're decoded (`boardTool`'s null arguments dropped, its `prepare`).
    pub prepare: Option<Prepare>,
}

/// A rewrite of a tool's arguments before they're decoded.
pub type Prepare = Arc<dyn Fn(Map<String, Value>) -> Map<String, Value> + Send + Sync>;

impl RegisteredTool {
    pub fn new<F, Fut>(def: ToolDef, f: F) -> RegisteredTool
    where
        F: Fn(Map<String, Value>, Caller) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<Value, ToolError>> + Send + 'static,
    {
        RegisteredTool {
            def: Arc::new(def),
            handler: Arc::new(move |args, caller| Box::pin(f(args, caller))),
            prepare: None,
        }
    }

    /// With `prepare` run on the arguments before they're decoded.
    pub fn with_prepare(
        mut self,
        prepare: impl Fn(Map<String, Value>) -> Map<String, Value> + Send + Sync + 'static,
    ) -> RegisteredTool {
        self.prepare = Some(Arc::new(prepare));
        self
    }

    pub fn name(&self) -> &str {
        self.def.name()
    }

    /// The handler, given the arguments once they decode with the tool's parameters (`toolHandler`): an argument of
    /// the wrong type is an error that says so.
    pub async fn run(&self, args: Map<String, Value>, caller: Caller) -> Result<Value, ToolError> {
        let args = match &self.prepare {
            Some(prepare) => prepare(args),
            None => args,
        };
        if let Some(node) = &self.def.params
            && let Err(why) = params::decode(node, &Value::Object(args.clone()))
        {
            return Err(ToolError::other(format!(
                "{}'s arguments don't fit its schema: {why}",
                self.name()
            )));
        }
        (self.handler)(args, caller).await
    }
}

/// Whether a run is served a server now (the desktop's: computer use is on and there is a driver).
pub type Gate = Arc<dyn Fn() -> BoxFuture<'static, bool> + Send + Sync>;

/// The board's servers and their tools.
pub struct McpServers {
    /// The version `initialize` says the server is.
    version: String,
    registry: RwLock<HashMap<String, Vec<RegisteredTool>>>,
    gates: RwLock<HashMap<String, Gate>>,
}

impl McpServers {
    pub fn new(version: impl Into<String>) -> McpServers {
        McpServers {
            version: version.into(),
            registry: RwLock::new(
                BUILT_IN_SERVERS
                    .iter()
                    .map(|s| (s.to_string(), Vec::new()))
                    .collect(),
            ),
            gates: RwLock::new(HashMap::new()),
        }
    }

    /// Whether the board serves `server`: one of its own.
    pub fn known(&self, server: &str) -> bool {
        is_built_in(server)
    }

    /// Adds tools to a server, after the ones it has (the order `tools/list` shows them in). A name already there is
    /// replaced where it is (the TypeScript moves it to the end, but registers each tool once; here an area's handlers
    /// replace the stubs `builtin` registered, which keep the TypeScript's order).
    pub fn add(&self, server: &str, tools: Vec<RegisteredTool>) {
        let mut all = self.registry.write().unwrap_or_else(|e| e.into_inner());
        let list = all.entry(server.to_owned()).or_default();
        for tool in tools {
            match list.iter_mut().find(|r| r.name() == tool.name()) {
                Some(there) => *there = tool,
                None => list.push(tool),
            }
        }
    }

    /// Whether runs get a server is asked of `gate` at each launch. A server with no gate is served once it has tools.
    pub fn serve_when(&self, server: &str, gate: Gate) {
        self.gates
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(server.to_owned(), gate);
    }

    /// Whether a run launched now gets the server: it has tools, and its gate (if any) says so.
    pub async fn serves(&self, server: &str) -> bool {
        let has = self
            .registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(server)
            .is_some_and(|t| !t.is_empty());
        if !has {
            return false;
        }
        let gate = self
            .gates
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(server)
            .cloned();
        match gate {
            Some(g) => g().await,
            None => true,
        }
    }

    /// A server's tool by name.
    pub fn find(&self, server: &str, name: &str) -> Option<RegisteredTool> {
        self.registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(server)?
            .iter()
            .find(|r| r.name() == name)
            .cloned()
    }

    /// The tools a server offers a run (`tools/list`, `offered`): on the board's own, a review thread's run the
    /// reviewers' tools, a learning thread's all but the reviewers' only, and any other run all but those and the
    /// learning threads' only. The other servers offer every run all of theirs.
    pub fn tools(&self, server: &str, audience: Audience) -> Vec<Value> {
        let all = self.registry.read().unwrap_or_else(|e| e.into_inner());
        let Some(tools) = all.get(server) else {
            return Vec::new();
        };
        tools
            .iter()
            .filter(|r| {
                let m = &r.def.meta;
                if server != BOARD_SERVER {
                    return true;
                }
                match audience {
                    Audience::Review => m.for_reviewers,
                    _ if m.reviewers_only => false,
                    Audience::Learning => true,
                    Audience::Thread => !m.learning_only,
                }
            })
            .map(|r| Value::Object(r.def.listed.clone()))
            .collect()
    }

    /// A server's answer to `initialize` for a client that asks for `protocol` (gh's naming the run's GitHub account).
    pub fn initialize_result(&self, server: &str, protocol: &str, account: Option<&str>) -> Value {
        let (name, instructions) = match server_info::server_info(server) {
            Some((name, _)) if server == "gh" => {
                (name.to_owned(), Some(server_info::gh_instructions(account)))
            }
            Some((name, text)) => (name.to_owned(), Some(text.to_owned())),
            None => (server.to_owned(), None),
        };
        let mut result = json!({
            "protocolVersion": protocol,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": name, "version": self.version },
        });
        if let Some(text) = instructions {
            result["instructions"] = Value::String(text);
        }
        result
    }

    /// The answer to a request that calls nothing: `initialize`, `ping`, `tools/list`; anything else but `tools/call`
    /// is -32601.
    pub fn answer(
        &self,
        server: &str,
        audience: Audience,
        id: &RpcId,
        method: &str,
        params: &Value,
        account: Option<&str>,
    ) -> Value {
        match method {
            "initialize" => rpc_result(
                id,
                self.initialize_result(server, &asked_protocol(params), account),
            ),
            "ping" => rpc_result(id, json!({})),
            "tools/list" => rpc_result(id, json!({ "tools": self.tools(server, audience) })),
            _ => rpc_error(id, METHOD_NOT_FOUND, &format!("method not found: {method}")),
        }
    }
}

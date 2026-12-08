//! What an ACP run is started with (apps/server/src/agents/acp/spec.ts; docs/plan/07-agents.md, ACP): `acp.json` in
//! the run's folder, which the adapter (`huntaway-rs acp-run`) reads, and which also marks the run as an ACP agent's.
//! The launch decides it ([`super::launch`]).
//!
//! The adapter speaks the Agent Client Protocol (JSON-RPC 2.0 over newline-delimited stdio) to the agent it starts
//! (Google's Antigravity, `agy acp`, by default) and is, to the rest of the board, a Codex run: it reads the run's
//! stream-json input as `codex-run` does and writes Codex-shaped lines (the mapping is [`super::map`]'s).

use indexmap::IndexMap;
use serde::Serialize;
use serde_json::Value;

/// A `{name, value}` pair (an http server's header, a stdio server's environment variable).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NameValue {
    pub name: String,
    pub value: String,
}

/// An MCP server given to the agent in `session/new`, in ACP's shape (http, or stdio without a `type`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum AcpMcpServer {
    Http {
        /// Always `http`.
        #[serde(rename = "type")]
        kind: HttpType,
        name: String,
        url: String,
        headers: Vec<NameValue>,
    },
    Stdio {
        name: String,
        command: String,
        args: Vec<String>,
        env: Vec<NameValue>,
    },
}

/// The literal `"http"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub enum HttpType {
    #[default]
    #[serde(rename = "http")]
    Http,
}

impl AcpMcpServer {
    pub fn http(name: &str, url: &str, headers: Vec<NameValue>) -> AcpMcpServer {
        AcpMcpServer::Http {
            kind: HttpType::Http,
            name: name.into(),
            url: url.into(),
            headers,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            AcpMcpServer::Http { name, .. } | AcpMcpServer::Stdio { name, .. } => name,
        }
    }

    /// As JSON, its keys in the TypeScript's order.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// The tools of one MCP server an ACP run may call without asking (HE-147).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ApprovedTools {
    /// Every tool of the server (`"all"`).
    All(AllTools),
    /// These, by name.
    Tools(Vec<String>),
}

/// The literal `"all"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum AllTools {
    #[serde(rename = "all")]
    All,
}

/// Pre-approved MCP tools for an ACP run, by server name.
pub type ApprovedMcp = IndexMap<String, ApprovedTools>;

/// Whether `server`'s `tool` is pre-approved for the run (`approved_mcp` in `acp.json`): both named exactly.
pub fn is_approved_mcp(
    approved: Option<&ApprovedMcp>,
    server: Option<&str>,
    tool: Option<&str>,
) -> bool {
    let (Some(approved), Some(server), Some(tool)) = (approved, server, tool) else {
        return false;
    };
    match approved.get(server) {
        None => false,
        Some(ApprovedTools::All(_)) => true,
        Some(ApprovedTools::Tools(tools)) => tools.iter().any(|t| t == tool),
    }
}

/// `acp.json` (its keys in this order, as the TypeScript writes them).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AcpSpec {
    /// The session's working directory (`session/new`'s `cwd`).
    pub cwd: String,
    /// The agent's program and its arguments (`agy`, `["acp"]` by default).
    pub program: String,
    pub args: Vec<String>,
    /// The ACP session to continue (the task's session id), or None for a new one.
    pub session_id: Option<String>,
    /// The model to select, or None for the agent's own.
    pub model: Option<String>,
    /// The effort to select (a `thought_level` config option), when the agent offers it.
    pub effort: Option<String>,
    /// The board's permission mode (`PermissionMode`), turned into one of the agent's session modes.
    pub mode: String,
    /// The board's instructions, put before the first prompt of a new session (ACP has no system prompt).
    pub system_prompt: String,
    /// Stdin is stream-json input (a user message, an interrupt, an answer to a request), not just the prompt.
    pub input: bool,
    /// The agent's permission requests go to the run's output, and their answers come back on its input. Only with
    /// `input`; without it the adapter declines them itself.
    pub requests_on_output: bool,
    /// The board's MCP servers and the project's: an http one is given as it is to an agent that takes http MCP
    /// servers, otherwise through `huntaway mcp-stdio`.
    pub mcp_servers: Vec<AcpMcpServer>,
    /// MCP servers and tools the run may call without asking: browser, pre-approved plugins (docs), gh (only its
    /// read-only tools for a reviewer or in plan mode), read-only desktop/spaces tools, and project-allowed MCP tools.
    /// None for a spec written before HE-147, or one that isn't a run's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approved_mcp: Option<ApprovedMcp>,
}

impl AcpSpec {
    /// As JSON, its keys in the TypeScript's order (what `RunDir` writes as `acp.json`).
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

pub use huntaway_shared::acp::{
    DEFAULT_ACP_ARGS, DEFAULT_ACP_PROGRAM, command_line, command_words, is_antigravity,
};

fn string(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned)
}

fn strings(v: Option<&Value>) -> Option<Vec<String>> {
    v?.as_array()?.iter().map(string).collect()
}

fn pairs(v: Option<&Value>) -> Option<Vec<NameValue>> {
    v?.as_array()?
        .iter()
        .map(|p| {
            Some(NameValue {
                name: string(p.get("name")?)?,
                value: string(p.get("value")?)?,
            })
        })
        .collect()
}

fn nullable(o: &serde_json::Map<String, Value>, key: &str) -> Option<Option<String>> {
    match o.get(key)? {
        Value::Null => Some(None),
        Value::String(s) => Some(Some(s.clone())),
        _ => None,
    }
}

/// An `AcpMcpServer` read back (the http member first, as the union's decoding tries it).
pub fn server_from_json(v: &Value) -> Option<AcpMcpServer> {
    let o = v.as_object()?;
    let http = || -> Option<AcpMcpServer> {
        (o.get("type")?.as_str()? == "http").then_some(())?;
        Some(AcpMcpServer::Http {
            kind: HttpType::Http,
            name: string(o.get("name")?)?,
            url: string(o.get("url")?)?,
            headers: pairs(o.get("headers"))?,
        })
    };
    http().or_else(|| {
        Some(AcpMcpServer::Stdio {
            name: string(o.get("name")?)?,
            command: string(o.get("command")?)?,
            args: strings(o.get("args"))?,
            env: pairs(o.get("env"))?,
        })
    })
}

/// `approved_mcp` read back: None for one that isn't a record of `"all"`s and lists of names.
fn approved_from_json(v: &Value) -> Option<ApprovedMcp> {
    v.as_object()?
        .iter()
        .map(|(server, tools)| {
            let tools = match tools {
                Value::String(s) if s == "all" => ApprovedTools::All(AllTools::All),
                list => ApprovedTools::Tools(strings(Some(list))?),
            };
            Some((server.clone(), tools))
        })
        .collect()
}

/// An `acp.json` read back, or None if it isn't one.
pub fn spec_from_json(v: &Value) -> Option<AcpSpec> {
    let o = v.as_object()?;
    let s = |k: &str| o.get(k).and_then(string);
    let b = |k: &str| o.get(k).and_then(Value::as_bool);
    Some(AcpSpec {
        cwd: s("cwd")?,
        program: s("program")?,
        args: strings(o.get("args"))?,
        session_id: nullable(o, "session_id")?,
        model: nullable(o, "model")?,
        effort: nullable(o, "effort")?,
        mode: s("mode")?,
        system_prompt: s("system_prompt")?,
        input: b("input")?,
        requests_on_output: b("requests_on_output")?,
        mcp_servers: o
            .get("mcp_servers")?
            .as_array()?
            .iter()
            .map(server_from_json)
            .collect::<Option<_>>()?,
        approved_mcp: match o.get("approved_mcp") {
            None => None,
            Some(v) => Some(approved_from_json(v)?),
        },
    })
}

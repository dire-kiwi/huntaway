//! What a Codex run asks the board, on its output (apps/server/src/agents/codex/requests.ts; inventory 03, 2.7): the
//! adapter writes each of the app-server's requests to `out.jsonl` as it is (an approval with the item it's about as
//! `item`), and the board answers it on the run's input (`{"type": "codex_response", "id", "result" | "error"}`), as
//! Claude's control requests are answered. Each is recorded under the call id `stdio:<run id>:codex:<id>`, at most once,
//! and taken up again after a restart. Plain functions here: what a request is ([`classify`]), and how its answer is
//! written.
//!
//! - **Approvals** (a command, a file change, more permissions, an MCP server's elicitation) are permission prompts, as
//!   Bash, ApplyPatch, Permissions, or the MCP tool.
//! - **Questions** (`item/tool/requestUserInput`) are the `request_user_input` prompt, answered with Codex's answers.
//! - **An ACP agent's other permission requests** (`acp/requestPermission`) are permission prompts of the tool its
//!   kind names ([`acp_tool`]), or of the MCP tool; the board's own server's are allowed at once.
//! - **The board's tools** are Codex dynamic tools ([`board_tools`]), each `item/tool/call` a call through `ToolCalls`.

use huntaway_shared::approval_rules::BOARD_SERVER_NAMES;
use huntaway_shared::board_tools::BOARD_TOOLS;
use serde_json::{Map, Value, json};

use super::items::{display_command, field, file_changes, str_field, tool_prefix};

/// The tool Codex's questions are asked as.
pub const CODEX_QUESTIONS: &str = "request_user_input";

/// The board's own MCP server, and its older names: Codex namespaces from older sessions name it so.
pub fn is_board_server(name: &str) -> bool {
    BOARD_SERVER_NAMES.contains(&name)
}

/// A request as the line handler read it from a Codex run's output: `{id, method, params, item?}`.
#[derive(Debug, Clone, PartialEq)]
pub struct CodexRequest {
    /// A string or a number.
    pub id: Value,
    pub method: String,
    /// Null when the line had none.
    pub params: Value,
    /// The item it's about, which the adapter attached (an approval only names its item).
    pub item: Option<Value>,
}

/// A number as JavaScript writes it (`String(n)`).
fn js_number(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    if let Some(u) = n.as_u64() {
        return u.to_string();
    }
    crate::json::js_value(n.as_f64().unwrap_or(0.0)).to_string()
}

/// The request id a Codex request is recorded under: `codex:<id>` (a string id as JSON), so its call id is
/// `stdio:<run>:codex:<id>`.
pub fn request_id(id: &Value) -> String {
    match id {
        Value::String(_) => format!("codex:{id}"),
        Value::Number(n) => format!("codex:{}", js_number(n)),
        other => format!("codex:{other}"),
    }
}

/// What the board does with a request.
#[derive(Debug, Clone, PartialEq)]
pub enum Classified {
    /// Asked as a permission prompt (or the questions' prompt) of tool `tool_name` with `input`, for item
    /// `tool_use_id`; `ask` is what answering it needs (`{id, method, permissions?}`), which its request keeps.
    Prompt {
        tool_name: String,
        input: Value,
        tool_use_id: Option<String>,
        ask: Value,
    },
    /// A call of the board's tool `tool` (a dynamic tool of its namespace) with `args`.
    Tool { tool: String, args: Value },
    /// Answered at once with `answer` (`{result}` or `{error}`).
    Answer(Map<String, Value>),
}

fn result(v: Value) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("result".into(), v);
    m
}

/// A method the board doesn't answer.
fn unsupported(method: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert(
        "error".into(),
        json!({ "code": -32601, "message": format!("Method not supported by Huntaway: {method}") }),
    );
    m
}

/// Codex's answer to a board tool's call, as the board's MCP server would have given it (`{content, isError}`).
pub fn tool_answer(result: &Value) -> Value {
    let text: Vec<&str> = field(result, "content")
        .as_array()
        .map(|c| {
            c.iter()
                .map(|c| str_field(c, "text").unwrap_or(""))
                .collect()
        })
        .unwrap_or_default();
    json!({
        "contentItems": [{ "type": "inputText", "text": text.join("\n") }],
        "success": field(result, "isError") != &Value::Bool(true),
    })
}

/// The answer for a call of a tool the board doesn't have, as the board's MCP server words it.
fn no_tool(namespace: Option<&str>, tool: &str) -> Map<String, Value> {
    let ns = namespace.map(|n| format!("{n}.")).unwrap_or_default();
    result(tool_answer(&json!({
        "content": [{ "type": "text", "text": format!("There's no tool {ns}{tool}.") }],
        "isError": true,
    })))
}

/// The adapter's namespace for an ACP agent's own tools (`mcp__acp__<kind>`).
const ACP_TOOL_PREFIX: &str = "mcp__acp__";

/// The tool an ACP tool call is asked as, from `acp/requestPermission`'s `tool`: Claude Code's name for its kind,
/// else as it is.
pub fn acp_tool(tool: &str) -> String {
    let kind = tool.strip_prefix(ACP_TOOL_PREFIX).unwrap_or(tool);
    match kind {
        "read" => "Read".into(),
        "edit" | "delete" | "move" => "Edit".into(),
        "search" => "Grep".into(),
        "fetch" => "WebFetch".into(),
        "execute" => "Bash".into(),
        "think" => "Think".into(),
        // Another kind, or a title, keeps the ACP namespace: a title isn't to pass for another server's tool.
        "" => "tool".into(),
        _ => tool.to_owned(),
    }
}

/// What request `r` (as the adapter wrote it to the run's output) is to the board.
pub fn classify(r: &CodexRequest) -> Classified {
    let p = &r.params;
    let prompt = |tool_name: &str, input: Value, permissions: Option<&Value>| {
        let mut ask = Map::new();
        ask.insert("id".into(), r.id.clone());
        ask.insert("method".into(), r.method.clone().into());
        if let Some(perm) = permissions {
            ask.insert("permissions".into(), perm.clone());
        }
        Classified::Prompt {
            tool_name: tool_name.to_owned(),
            input,
            tool_use_id: str_field(p, "itemId").map(str::to_owned),
            ask: Value::Object(ask),
        }
    };
    match r.method.as_str() {
        "item/commandExecution/requestApproval" => {
            let mut input = Map::new();
            input.insert(
                "command".into(),
                str_field(p, "command")
                    .map(display_command)
                    .unwrap_or_default()
                    .into(),
            );
            input.insert("cwd".into(), field(p, "cwd").clone());
            if let Some(reason) = str_field(p, "reason") {
                input.insert("description".into(), reason.into());
            }
            prompt("Bash", Value::Object(input), None)
        }
        "item/fileChange/requestApproval" => {
            // The changes are the item's, which the adapter sends with it.
            let mut input = Map::new();
            input.insert(
                "changes".into(),
                Value::Array(file_changes(r.item.as_ref().unwrap_or(&Value::Null))),
            );
            if let Some(reason) = str_field(p, "reason") {
                input.insert("reason".into(), reason.into());
            }
            if let Some(root) = str_field(p, "grantRoot") {
                input.insert("grant_root".into(), root.into());
            }
            prompt("ApplyPatch", Value::Object(input), None)
        }
        "item/permissions/requestApproval" => prompt(
            "Permissions",
            json!({ "permissions": field(p, "permissions"), "reason": field(p, "reason"), "cwd": field(p, "cwd") }),
            Some(field(p, "permissions")),
        ),
        "mcpServer/elicitation/request" => elicitation(p, &prompt),
        // Its questions are asked in the thread as Claude's AskUserQuestion is, and answered by question id.
        "item/tool/requestUserInput" => {
            let questions: Vec<Value> = field(p, "questions")
                .as_array()
                .map(|qs| {
                    qs.iter()
                        .map(|q| {
                            let options = field(q, "options");
                            json!({
                                "id": field(q, "id"),
                                "header": field(q, "header"),
                                "question": field(q, "question"),
                                "multiSelect": false,
                                "options": if options.is_array() { options.clone() } else { json!([]) },
                                "isOther": field(q, "isOther"),
                                "isSecret": field(q, "isSecret"),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            prompt(CODEX_QUESTIONS, json!({ "questions": questions }), None)
        }
        // HE-69: an ACP agent's tool call: what it is called with, and its title as what it's for.
        "acp/requestPermission" => {
            let tool = acp_tool(str_field(p, "tool").unwrap_or(""));
            // The board's own tools run without asking only when the agent named the board's server.
            let server = str_field(p, "server");
            let server_tool = str_field(p, "server_tool");
            let board = server.is_some_and(is_board_server)
                && server_tool.is_some_and(|t| BOARD_TOOLS.contains(&t));
            if board && field(p, "server_named") == &Value::Bool(true) {
                return Classified::Answer(result(json!({ "decision": "accept" })));
            }
            let title = str_field(p, "title");
            let given = field(p, "input");
            let mut input = match given {
                Value::Object(o) => o.clone(),
                Value::Null => Map::new(),
                other => {
                    let mut m = Map::new();
                    m.insert("input".into(), other.clone());
                    m
                }
            };
            if tool == "Bash" && !input.get("command").is_some_and(Value::is_string) {
                input.insert("command".into(), title.unwrap_or("").into());
            }
            if let Some(t) = title.filter(|t| !t.is_empty())
                && !input.contains_key("description")
            {
                input.insert("description".into(), t.into());
            }
            prompt(&tool, Value::Object(input), None)
        }
        "item/tool/call" => {
            let tool = str_field(p, "tool").unwrap_or("");
            let namespace = str_field(p, "namespace");
            match namespace {
                Some(ns) if is_board_server(ns) => Classified::Tool {
                    tool: tool.to_owned(),
                    args: field(p, "arguments").clone(),
                },
                _ => Classified::Answer(no_tool(namespace, tool)),
            }
        }
        other => Classified::Answer(unsupported(other)),
    }
}

/// An MCP server's elicitation. Only forms that need nothing filled in can be accepted. The board's own server needs
/// no approval but for a `wait` that Codex's reviewer didn't take (`review_waits`), asked about as the command it runs.
fn elicitation(
    p: &Value,
    prompt: &impl Fn(&str, Value, Option<&Value>) -> Classified,
) -> Classified {
    let fields = field(field(p, "requestedSchema"), "properties")
        .as_object()
        .map_or(0, Map::len);
    let server = str_field(p, "serverName").unwrap_or("mcp");
    let message = str_field(p, "message").unwrap_or("");
    // "Allow the x MCP server to run tool "y"?" asks about a tool call.
    let mut tool = "elicitation".to_owned();
    if let Some(at) = message.find("tool \"") {
        let rest = &message[at + 6..];
        if let Some(q) = rest.find('"') {
            tool = rest[..q].to_owned();
        }
    }
    let params = field(field(p, "_meta"), "tool_params");
    let cmd = str_field(params, "command")
        .map(|c| crate::json::js_trim(c).to_owned())
        .unwrap_or_default();
    if field(p, "mode") == &Value::String("url".into()) || fields > 0 {
        return Classified::Answer(result(json!({ "action": "decline" })));
    }
    if is_board_server(server) && tool == "wait" && (!cmd.is_empty() || !params.is_object()) {
        if !cmd.is_empty() {
            let reason = str_field(params, "reason")
                .map(|r| format!(": {r}"))
                .unwrap_or_default();
            return prompt(
                "Bash",
                json!({ "command": cmd, "description": format!("Run while waiting{reason}") }),
                None,
            );
        }
        return prompt(
            &format!("{}__wait", tool_prefix(server)),
            json!({ "message": message }),
            None,
        );
    }
    if is_board_server(server) {
        return Classified::Answer(result(json!({ "action": "accept", "content": {} })));
    }
    // With what it's called with, when Codex says (for the user, and the action log).
    let input = if params.is_object() {
        json!({ "message": message, "arguments": params })
    } else {
        json!({ "message": message })
    };
    prompt(&format!("{}__{tool}", tool_prefix(server)), input, None)
}

/// Codex's answer to request `ask` (`{id, method, permissions?}`), from the board's permission decision: `allow`, with
/// the input it allowed (a question's answers).
pub fn prompt_answer(ask: &Value, allow: bool, updated_input: Option<&Value>) -> Value {
    match str_field(ask, "method").unwrap_or("") {
        "item/permissions/requestApproval" => {
            let perm = match ask.get("permissions") {
                Some(p) if allow => p.clone(),
                _ => json!({}),
            };
            json!({ "permissions": perm, "scope": "turn" })
        }
        "mcpServer/elicitation/request" => json!({
            "action": if allow { "accept" } else { "decline" },
            "content": if allow { json!({}) } else { Value::Null },
        }),
        "item/tool/requestUserInput" => {
            let answers = if allow {
                updated_input
                    .map(|u| field(u, "answers").clone())
                    .unwrap_or(Value::Null)
            } else {
                json!({})
            };
            json!({ "answers": if answers.is_object() { answers } else { json!({}) } })
        }
        _ => json!({ "decision": if allow { "accept" } else { "decline" } }),
    }
}

/// The line that answers Codex's request `id` on the run's input: `answer` is `{result}` or `{error}`.
pub fn codex_response(id: &Value, answer: &Map<String, Value>) -> String {
    let mut o = Map::new();
    o.insert("type".into(), "codex_response".into());
    o.insert("id".into(), id.clone());
    for (k, v) in answer {
        o.insert(k.clone(), v.clone());
    }
    Value::Object(o).to_string()
}

/// The longest description Codex takes for a dynamic tool namespace (codex-cli 0.167 refuses `thread/start` with a
/// longer one).
pub const NAMESPACE_DESCRIPTION_MAX: usize = 1024;

/// The board's tools as one Codex dynamic tool: a namespace named for the board's MCP server, from the server's
/// handshake (`manifest`, `{initializeResult, toolsListResult}`).
pub fn board_tools(manifest: &Value) -> Value {
    let tools: Vec<Value> = field(field(manifest, "toolsListResult"), "tools")
        .as_array()
        .map(|ts| {
            ts.iter()
                .filter_map(|t| {
                    let name = str_field(t, "name")?;
                    if name == "permission_prompt" {
                        return None;
                    }
                    let schema = field(t, "inputSchema");
                    Some(json!({
                        "type": "function",
                        "name": name,
                        "description": str_field(t, "description").unwrap_or(""),
                        "inputSchema": if schema.is_null() { json!({ "type": "object" }) } else { schema.clone() },
                    }))
                })
                .collect()
        })
        .unwrap_or_default();
    let instructions = str_field(field(manifest, "initializeResult"), "instructions").unwrap_or("");
    json!({
        "type": "namespace",
        "name": BOARD_SERVER_NAMES[0],
        "description": fitted(instructions, NAMESPACE_DESCRIPTION_MAX),
        "tools": tools,
    })
}

/// `text` cut to its whole sentences that fit in `max` characters (code points): at the last full stop in them that
/// ends a sentence (one followed by a capital, not "e.g."'s); the first `max` of it if none does.
pub fn fitted(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_owned();
    }
    let head = &chars[..max + 1];
    let mut cut: Option<usize> = None;
    for i in 0..head.len() {
        if !matches!(head[i], '.' | '!' | '?') {
            continue;
        }
        // Followed by whitespace, then a capital, within the head.
        let mut j = i + 1;
        while j < head.len() && head[j].is_whitespace() {
            j += 1;
        }
        if j > i + 1 && j < head.len() && head[j].is_uppercase() && i < head.len() - 1 {
            cut = Some(i);
        }
    }
    match cut {
        Some(c) => head[..=c].iter().collect(),
        None => chars[..max].iter().collect(),
    }
}

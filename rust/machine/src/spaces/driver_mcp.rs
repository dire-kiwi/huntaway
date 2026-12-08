//! What the host's server says to a Space's Cua Driver (apps/server/src/spaces/driverMcp.ts, HE-37), plainly: spacesd
//! serves the driver as an MCP server on `POST /mcp` (streamable HTTP, `authorization: Bearer <spacesd's token>`),
//! answering as JSON (or, as the transport allows, an event stream). And what the `spaces` server makes of the driver's
//! tools for an agent: its list is some 200 KB of schemas, so `space_list_tools` gives one line a tool and a tool's
//! schema when asked for it. No I/O here.

use huntaway_git::paths::truncate;
use huntaway_mcp::js;
use huntaway_protocol::json_text;
use serde_json::{Value, json};

/// The path of spacesd's MCP endpoint.
pub const MCP_PATH: &str = "/mcp";

/// Tools spacesd lists beside the driver's that are about Cua's own Spaces (making, sharing, running commands on its
/// host), not the desktop: the `spaces` server has its own for this host's Spaces, so these aren't offered.
pub const HIDDEN_TOOLS: [&str; 10] = [
    "create_space",
    "fork_space",
    "list_spaces",
    "delete_space",
    "stop_space",
    "start_space",
    "space_bash",
    "share_tcp_port",
    "list_tcp_shares",
    "stop_tcp_share",
];

pub fn hidden(tool: &str) -> bool {
    HIDDEN_TOOLS.contains(&tool)
}

/// The MCP version the server asks for.
pub const MCP_PROTOCOL: &str = "2025-06-18";

/// `initialize`'s parameters.
pub fn initialize() -> Value {
    json!({"protocolVersion": MCP_PROTOCOL, "capabilities": {}, "clientInfo": {"name": "huntaway", "version": "1"}})
}

/// A JSON-RPC notification's body.
pub fn notification(method: &str) -> String {
    js::stringify(&json!({"jsonrpc": "2.0", "method": method}))
}

/// A JSON-RPC request's body.
pub fn request_body(id: i64, method: &str, params: &Value) -> String {
    js::stringify(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
}

/// The driver's answer to a request: its result, or why there is none.
#[derive(Debug, Clone, PartialEq)]
pub enum DriverAnswer {
    Result(Value),
    Error(String),
}

fn answer_of(message: &Value, id: i64) -> Option<DriverAnswer> {
    let m = message.as_object()?;
    if m.get("id").and_then(Value::as_f64) != Some(id as f64) {
        return None;
    }
    if let Some(Value::Object(error)) = m.get("error") {
        let said = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("error");
        return Some(DriverAnswer::Error(format!("Cua Driver: {said}")));
    }
    Some(match m.get("result") {
        Some(r) => DriverAnswer::Result(r.clone()),
        None => DriverAnswer::Error("Cua Driver answered without a result".into()),
    })
}

/// spacesd's answer to request `id`, as JSON or as an event stream whose `data:` lines are messages.
pub fn parse_answer(content_type: &str, body: &str, id: i64) -> DriverAnswer {
    let messages: Vec<Value> = if content_type.contains("text/event-stream") {
        let normal = body.replace("\r\n", "\n");
        normal
            .split("\n\n")
            .filter_map(|event| {
                let data: Vec<&str> = event
                    .split('\n')
                    .filter_map(|l| l.strip_prefix("data:"))
                    .map(str::trim_start)
                    .collect();
                let data = data.join("\n");
                if data.is_empty() {
                    None
                } else {
                    json_text::from_str(&data).ok()
                }
            })
            .collect()
    } else {
        json_text::from_str(body).ok().into_iter().collect()
    };
    for message in messages.iter().flat_map(|m| match m {
        Value::Array(a) => a.iter().collect::<Vec<_>>(),
        other => vec![other],
    }) {
        if let Some(a) = answer_of(message, id) {
            return a;
        }
    }
    DriverAnswer::Error("Cua Driver's answer didn't parse".into())
}

/// A tool as the driver lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct DriverTool {
    pub name: String,
    pub description: Option<String>,
    pub input_schema: Option<Value>,
    pub read_only_hint: Option<bool>,
}

fn decode_tool(v: &Value) -> Option<DriverTool> {
    let o = v.as_object()?;
    let name = o.get("name")?.as_str()?.to_owned();
    let description = match o.get("description") {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return None,
    };
    let read_only_hint = match o.get("annotations") {
        None => None,
        Some(Value::Object(a)) => match a.get("readOnlyHint") {
            None => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(_) => return None,
        },
        Some(_) => return None,
    };
    Some(DriverTool {
        name,
        description,
        input_schema: o.get("inputSchema").cloned(),
        read_only_hint,
    })
}

/// The tools of a `tools/list` result that the `spaces` server offers ([`HIDDEN_TOOLS`] left out).
pub fn driver_tools(result: &Value) -> Vec<DriverTool> {
    let Some(tools) = result
        .as_object()
        .and_then(|o| o.get("tools"))
        .and_then(Value::as_array)
    else {
        return vec![];
    };
    tools
        .iter()
        .filter_map(decode_tool)
        .filter(|t| !hidden(&t.name))
        .collect()
}

/// Whether a tool only looks: what it says of itself (anything that doesn't say so is an action).
pub fn read_only(tool: &DriverTool) -> bool {
    tool.read_only_hint == Some(true)
}

/// A tool's argument names, required ones first.
fn args_of(tool: &DriverTool) -> Vec<String> {
    let s = tool.input_schema.as_ref().and_then(Value::as_object);
    let props: Vec<String> = s
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
        .map(|p| js::keys(p).into_iter().cloned().collect())
        .unwrap_or_default();
    let required: Vec<String> = s
        .and_then(|s| s.get("required"))
        .and_then(Value::as_array)
        .map(|r| {
            r.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let mut rest: Vec<String> = props
        .iter()
        .filter(|p| !required.contains(p) && *p != "session")
        .cloned()
        .collect();
    huntaway_mcp::tool::js_sort(&mut rest);
    required
        .into_iter()
        .filter(|r| props.contains(r))
        .chain(rest)
        .collect()
}

/// The first sentence (or line) of a description.
fn first_sentence(d: &str) -> String {
    let line = d.split('\n').next().unwrap_or("");
    // `split(/(?<=\.)\s/)[0]`: up to the first white space after a full stop.
    let mut end = line.len();
    let mut prev_dot = false;
    for (i, c) in line.char_indices() {
        if prev_dot && c.is_whitespace() {
            end = i;
            break;
        }
        prev_dot = c == '.';
    }
    truncate(&line[..end], 160)
}

/// One line a tool: its name, whether it only looks, its arguments (required first), what it does.
pub fn tools_summary(tools: &[DriverTool]) -> String {
    tools
        .iter()
        .map(|t| {
            format!(
                "- {}{}({}): {}",
                t.name,
                if read_only(t) { " (read-only)" } else { "" },
                args_of(t).join(", "),
                first_sentence(t.description.as_deref().unwrap_or(""))
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// One tool in full: its description and its input schema as JSON.
pub fn tool_detail(tool: &DriverTool) -> String {
    let schema = tool.input_schema.clone().unwrap_or_else(|| json!({}));
    format!(
        "{}{}\n\n{}\n\nArguments (JSON Schema):\n{}",
        tool.name,
        if read_only(tool) { " (read-only)" } else { "" },
        tool.description.as_deref().unwrap_or(""),
        truncate(&js::pretty(&schema), 30_000)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_json_and_event_stream_answers() {
        assert_eq!(
            parse_answer(
                "application/json",
                r#"{"jsonrpc":"2.0","id":2,"result":{"a":1}}"#,
                2
            ),
            DriverAnswer::Result(json!({"a": 1}))
        );
        assert_eq!(
            parse_answer(
                "text/event-stream",
                "event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"error\":{\"message\":\"no\"}}\r\n\r\n",
                2
            ),
            DriverAnswer::Error("Cua Driver: no".into())
        );
        // A title the driver cut inside an emoji.
        let cut = r#"{"jsonrpc":"2.0","id":2,"result":{"a":"x\ud83d"}}"#;
        for (kind, body) in [
            ("application/json", cut.to_owned()),
            ("text/event-stream", format!("data: {cut}\n\n")),
        ] {
            assert_eq!(
                parse_answer(kind, &body, 2),
                DriverAnswer::Result(json!({"a": "x\u{fffd}"}))
            );
        }
        assert_eq!(
            parse_answer("application/json", "nope", 2),
            DriverAnswer::Error("Cua Driver's answer didn't parse".into())
        );
    }

    #[test]
    fn lists_a_tool_a_line_without_spacesds_own() {
        let tools = driver_tools(&json!({"tools": [
            {"name": "click", "description": "Click an element or a point. More.", "annotations": {"readOnlyHint": false},
             "inputSchema": {"type": "object", "properties": {"x": {}, "y": {}, "pid": {}, "session": {}}, "required": ["pid"]}},
            {"name": "get_desktop_state", "description": "A screenshot.", "annotations": {"readOnlyHint": true}},
            {"name": "create_space"}
        ]}));
        assert_eq!(tools.len(), 2);
        assert_eq!(
            tools_summary(&tools),
            "- click(pid, x, y): Click an element or a point.\n- get_desktop_state (read-only)(): A screenshot."
        );
        assert!(tool_detail(&tools[1]).starts_with(
            "get_desktop_state (read-only)\n\nA screenshot.\n\nArguments (JSON Schema):\n{}"
        ));
    }
}

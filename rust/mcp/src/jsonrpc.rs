//! The JSON-RPC the board's MCP servers speak (mcp/jsonrpc.ts; docs/plan/inventory/03-mcp.md 2.1, 2.2 and 7), shared
//! by the transports: how a message is read (leniently, as the old server read it), and the shapes of the answers.

use serde_json::{Map, Value, json};

use crate::tool::{BOARD_SERVER, ToolResult};

/// The MCP version an `initialize` without one is answered with.
pub const DEFAULT_PROTOCOL: &str = "2025-06-18";

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INTERNAL_ERROR: i64 = -32603;

/// A JSON-RPC id: a string or a number, as it came.
pub type RpcId = Value;

fn is_rpc_id(v: &Value) -> bool {
    v.is_string() || v.is_number()
}

/// What a message is: a request (it has an id), a notification (it has none), or not a message at all.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Request {
        id: RpcId,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    Invalid,
}

/// A message read leniently: what is not a string method, or not an id, is not there; anything but an object is not a
/// message.
pub fn read_message(v: &Value) -> Incoming {
    let Value::Object(o) = v else {
        return Incoming::Invalid;
    };
    let method = o
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let params = o.get("params").cloned().unwrap_or(Value::Null);
    match o.get("id") {
        Some(id) if is_rpc_id(id) => Incoming::Request {
            id: id.clone(),
            method,
            params,
        },
        _ => Incoming::Notification { method, params },
    }
}

/// A `tools/call`'s tool, its arguments (null if none) and its progress token, if it has one.
#[derive(Debug, Clone, PartialEq)]
pub struct CallParams {
    pub name: String,
    pub args: Value,
    pub progress_token: Option<RpcId>,
}

pub fn call_params(params: &Value) -> CallParams {
    let o = params.as_object();
    let get = |k: &str| o.and_then(|o| o.get(k));
    // `_meta`, when it is there, must be an object for the rest to be read (the TypeScript's schema).
    let meta = get("_meta");
    if meta.is_some_and(|m| !m.is_object()) {
        return CallParams {
            name: String::new(),
            args: Value::Null,
            progress_token: None,
        };
    }
    CallParams {
        name: get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
        args: get("arguments").cloned().unwrap_or(Value::Null),
        progress_token: meta
            .and_then(|m| m.get("progressToken"))
            .filter(|t| is_rpc_id(t))
            .cloned(),
    }
}

/// The JSON-RPC id a `notifications/cancelled` names, if it names one.
pub fn cancelled_id(params: &Value) -> Option<RpcId> {
    params
        .as_object()?
        .get("requestId")
        .filter(|id| is_rpc_id(id))
        .cloned()
}

/// The `protocolVersion` an `initialize` asks for.
pub fn asked_protocol(params: &Value) -> String {
    params
        .as_object()
        .and_then(|o| o.get("protocolVersion"))
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_PROTOCOL)
        .to_owned()
}

pub fn rpc_result(id: &RpcId, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub fn rpc_error(id: &RpcId, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// A `tools/call` result that is an error the board gives itself (the call was lost to a restart, say): its text as it
/// is.
pub fn tool_error(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

/// The mark of a board tool's result that is MCP content already (`BoardContent`, HE-78).
pub const CONTENT_MARK: &str = "huntaway/content";

/// A result that is MCP content: `{content: [...], isError?: boolean}` (with nothing else of a type that breaks it).
fn is_content(v: &Map<String, Value>) -> bool {
    v.get("content").is_some_and(Value::is_array) && v.get("isError").is_none_or(Value::is_boolean)
}

/// A board tool's result that is content already, marked as such.
fn is_board_content(v: &Map<String, Value>) -> bool {
    is_content(v)
        && v.get("_meta")
            .and_then(Value::as_object)
            .and_then(|m| m.get(CONTENT_MARK))
            == Some(&Value::Bool(true))
}

/// `content` as a board tool's result (`boardContent`).
pub fn board_content(content: Vec<Value>, is_error: bool) -> Value {
    let mut o = Map::new();
    o.insert("content".into(), Value::Array(content));
    if is_error {
        o.insert("isError".into(), Value::Bool(true));
    }
    o.insert("_meta".into(), json!({ CONTENT_MARK: true }));
    Value::Object(o)
}

/// A `tools/call`'s result (`callResult`): what the tool gave, as pretty JSON text, or its error. The board's other
/// servers' tools (gh's) give their content as it is, as do the board's own that mark it so.
pub fn call_result(result: &ToolResult, server: &str) -> Value {
    match result {
        ToolResult::Err { message, .. } => tool_error(&format!("Error: {message}")),
        ToolResult::Ok(Value::Object(o)) if server != BOARD_SERVER && is_content(o) => {
            Value::Object(o.clone())
        }
        ToolResult::Ok(Value::Object(o)) if is_board_content(o) => {
            let mut out = Map::new();
            out.insert("content".into(), o["content"].clone());
            if o.get("isError") == Some(&Value::Bool(true)) {
                out.insert("isError".into(), Value::Bool(true));
            }
            Value::Object(out)
        }
        ToolResult::Ok(value) => {
            json!({ "content": [{ "type": "text", "text": crate::js::pretty(value) }] })
        }
    }
}

/// What a board call that came on a run's output is recorded with (`SavedControlCall`, `mcp_calls.args`): the request
/// and the JSON-RPC id its answer goes back with, the tool's arguments, and `codex` for a Codex run's.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedControlCall {
    pub request_id: String,
    pub rpc_id: RpcId,
    pub arguments: Option<Value>,
    pub codex: Option<Value>,
}

impl SavedControlCall {
    /// As `mcp_calls.args` keeps it: `{request_id, rpc_id, arguments, codex?}`.
    pub fn to_value(&self) -> Value {
        let mut o = Map::new();
        o.insert("request_id".into(), self.request_id.clone().into());
        o.insert("rpc_id".into(), self.rpc_id.clone());
        if let Some(a) = &self.arguments {
            o.insert("arguments".into(), a.clone());
        }
        if let Some(c) = &self.codex {
            o.insert("codex".into(), c.clone());
        }
        Value::Object(o)
    }

    /// Read from `mcp_calls.args`; None if it isn't one.
    pub fn parse(text: &str) -> Option<SavedControlCall> {
        let v: Value = huntaway_protocol::json_text::from_str(text).ok()?;
        let o = v.as_object()?;
        let rpc_id = o.get("rpc_id")?;
        let finite = rpc_id.as_f64().is_some_and(f64::is_finite);
        if !(rpc_id.is_string() || finite) {
            return None;
        }
        Some(SavedControlCall {
            request_id: o.get("request_id")?.as_str()?.to_owned(),
            rpc_id: rpc_id.clone(),
            arguments: o.get("arguments").cloned(),
            codex: o.get("codex").cloned(),
        })
    }
}

/// A Claude `control_response` line answering control request `request_id` with an in-process server's message.
pub fn mcp_response_line(request_id: &str, response: Value) -> String {
    crate::js::stringify(&json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": request_id, "response": { "mcp_response": response } },
    }))
}

/// A Claude `control_response` line refusing control request `request_id`.
pub fn control_error_line(request_id: &str, error: &str) -> String {
    crate::js::stringify(&json!({
        "type": "control_response",
        "response": { "subtype": "error", "request_id": request_id, "error": error },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_read_leniently() {
        assert_eq!(
            read_message(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
            Incoming::Request {
                id: json!(1),
                method: "ping".into(),
                params: Value::Null
            }
        );
        assert_eq!(
            read_message(&json!({"method": "notifications/initialized"})),
            Incoming::Notification {
                method: "notifications/initialized".into(),
                params: Value::Null
            }
        );
        // An id that isn't one makes a notification; a method that isn't a string is none.
        assert_eq!(
            read_message(&json!({"id": null, "method": 5})),
            Incoming::Notification {
                method: "".into(),
                params: Value::Null
            }
        );
        assert_eq!(read_message(&json!([1])), Incoming::Invalid);
        assert_eq!(read_message(&json!("x")), Incoming::Invalid);
    }

    #[test]
    fn a_calls_parts() {
        let p = call_params(
            &json!({"name": "wait", "arguments": {"a": 1}, "_meta": {"progressToken": 3}}),
        );
        assert_eq!(
            (p.name.as_str(), p.args, p.progress_token),
            ("wait", json!({"a": 1}), Some(json!(3)))
        );
        let none = call_params(&json!({"name": 5, "_meta": {"progressToken": [1]}}));
        assert_eq!(
            (none.name.as_str(), none.args, none.progress_token),
            ("", Value::Null, None)
        );
        assert_eq!(cancelled_id(&json!({"requestId": "a"})), Some(json!("a")));
        assert_eq!(cancelled_id(&json!({"requestId": null})), None);
        assert_eq!(asked_protocol(&json!({})), DEFAULT_PROTOCOL);
        assert_eq!(
            asked_protocol(&json!({"protocolVersion": "2025-11-25"})),
            "2025-11-25"
        );
    }

    #[test]
    fn results_as_the_agent_is_given_them() {
        let ok = call_result(&ToolResult::Ok(json!({"key": "k"})), BOARD_SERVER);
        assert_eq!(
            ok,
            json!({"content": [{"type": "text", "text": "{\n  \"key\": \"k\"\n}"}]})
        );
        let err = call_result(&ToolResult::err("nope"), BOARD_SERVER);
        assert_eq!(
            err,
            json!({"content": [{"type": "text", "text": "Error: nope"}], "isError": true})
        );
        // gh's content as it is; the board's own only when marked.
        let content = json!({"content": [{"type": "text", "text": "out"}], "isError": true});
        assert_eq!(call_result(&ToolResult::Ok(content.clone()), "gh"), content);
        assert_eq!(
            call_result(&ToolResult::Ok(content.clone()), BOARD_SERVER)["content"][0]["type"],
            "text"
        );
        let marked = board_content(vec![json!({"type": "image", "data": "x"})], false);
        assert_eq!(
            call_result(&ToolResult::Ok(marked), BOARD_SERVER),
            json!({"content": [{"type": "image", "data": "x"}]})
        );
    }

    #[test]
    fn control_lines() {
        assert_eq!(
            mcp_response_line("r1", rpc_result(&json!(4), json!({}))),
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"r1","response":{"mcp_response":{"jsonrpc":"2.0","id":4,"result":{}}}}}"#
        );
        let saved = SavedControlCall {
            request_id: "c1".into(),
            rpc_id: json!(4),
            arguments: Some(json!({"text": "hi"})),
            codex: None,
        };
        assert_eq!(
            saved.to_value().to_string(),
            r#"{"request_id":"c1","rpc_id":4,"arguments":{"text":"hi"}}"#
        );
        assert_eq!(
            SavedControlCall::parse(&saved.to_value().to_string()),
            Some(saved)
        );
        assert_eq!(SavedControlCall::parse(r#"{"request_id":"c1"}"#), None);
    }
}

//! The lines of a Codex run's `out.jsonl` that the server reads (apps/server/src/agents/codex/lines.ts; inventory 01,
//! section 5, _Codex_): what the adapter (`huntaway-rs codex-run`, or an ACP agent's `acp-run`) writes there. The
//! app-server's notifications it keeps, passed through as they are; the app-server's requests, with the item they are
//! about attached; `serverRequest/resolved` for a request the app-server stopped waiting for; its own `huntaway/model`
//! and `huntaway/boardTools`; and the Claude-shaped echo of a message the model has taken in. A notification's
//! `params` stay a `Value`: the translator reads them leniently, field by field. [`decode_line`] never panics: a line
//! that is not JSON, not one of these, or one of these with a field of the wrong type is a [`LineProblem`], which the
//! caller logs and skips.

use serde_json::Value;

use super::items::{BOARD_TOOLS_METHOD, MODEL_METHOD};
use super::requests::CodexRequest;

/// The app-server's notifications the adapter keeps (its `KEEP`): the others are noise or too bulky.
pub const KEPT_METHODS: [&str; 16] = [
    "thread/started",
    "thread/status/changed",
    "thread/closed",
    "turn/started",
    "turn/completed",
    "turn/plan/updated",
    "item/started",
    "item/completed",
    "item/agentMessage/delta",
    "thread/compacted",
    "thread/tokenUsage/updated",
    "account/rateLimits/updated",
    "error",
    "warning",
    "model/rerouted",
    "mcpServer/startupStatus/updated",
];

/// A line the server reads.
#[derive(Debug, Clone, PartialEq)]
pub enum CodexLine {
    /// A notification the adapter passed through: its method (one of [`KEPT_METHODS`]) and params (null for none).
    Notification {
        method: String,
        params: Value,
        emitted_at_ms: Option<f64>,
    },
    Request(CodexRequest),
    /// The app-server no longer wants request `request_id` answered.
    Resolved {
        request_id: Option<Value>,
    },
    /// The adapter's: the model a thread runs on, for the board's token counts.
    Model {
        thread_id: Option<String>,
        model: String,
    },
    /// The adapter's: whether a new thread took the board's tools as dynamic tools.
    BoardTools {
        dynamic: Option<bool>,
    },
    /// The adapter's echo of a message the model has taken in.
    Echo {
        uuid: Option<String>,
    },
}

/// Why a line is skipped.
#[derive(Debug, Clone, PartialEq)]
pub enum LineProblem {
    /// Not a JSON object.
    NotJson,
    /// A line the server has no use for.
    Ignored { method: String },
    /// A method (or type) the server does not know.
    Unknown { method: String },
    /// One of the lines above with a field the server reads of the wrong type.
    Malformed { method: String, issue: String },
}

fn malformed(method: &str, issue: &str) -> LineProblem {
    LineProblem::Malformed {
        method: method.to_owned(),
        issue: issue.to_owned(),
    }
}

/// An optional key that is null or of the kind `ok` takes; Err for another.
fn opt<'a, T>(
    v: &'a Value,
    key: &str,
    ok: impl Fn(&'a Value) -> Option<T>,
) -> Result<Option<T>, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(x) => ok(x)
            .map(Some)
            .ok_or_else(|| format!("{key} is of the wrong type")),
    }
}

/// A JSON-RPC id: a number or a string.
fn rpc_id(v: &Value) -> Option<Value> {
    (v.is_number() || v.is_string()).then(|| v.clone())
}

/// A value decoded into a line, or the problem with it.
pub fn decode_value(value: &Value) -> Result<CodexLine, LineProblem> {
    let Some(o) = value.as_object() else {
        return Err(LineProblem::NotJson);
    };
    let Some(method) = o.get("method").and_then(Value::as_str) else {
        // The echo; or a response to one of the adapter's own requests, which it never writes here.
        if o.get("type").and_then(Value::as_str) == Some("user")
            && o.get("isReplay") == Some(&Value::Bool(true))
        {
            return match opt(value, "uuid", |u| u.as_str().map(str::to_owned)) {
                Ok(uuid) => Ok(CodexLine::Echo { uuid }),
                Err(e) => Err(malformed("user", &e)),
            };
        }
        return match o.get("type").and_then(Value::as_str) {
            Some(t) => Err(LineProblem::Unknown { method: t.into() }),
            None => Err(LineProblem::Ignored { method: "".into() }),
        };
    };
    if o.contains_key("id") {
        let Some(id) = rpc_id(&o["id"]) else {
            return Err(malformed(method, "id is of the wrong type"));
        };
        return Ok(CodexLine::Request(CodexRequest {
            id,
            method: method.to_owned(),
            params: o.get("params").cloned().unwrap_or(Value::Null),
            item: o.get("item").cloned(),
        }));
    }
    let params = o.get("params");
    let params_object = || params.filter(|p| p.is_object()).ok_or("params is missing");
    if method == "serverRequest/resolved" {
        let p = params_object().map_err(|e| malformed(method, e))?;
        let request_id = opt(p, "requestId", rpc_id).map_err(|e| malformed(method, &e))?;
        return Ok(CodexLine::Resolved { request_id });
    }
    if method == MODEL_METHOD {
        let p = params_object().map_err(|e| malformed(method, e))?;
        let thread_id = opt(p, "threadId", |t| t.as_str().map(str::to_owned))
            .map_err(|e| malformed(method, &e))?;
        let Some(model) = p.get("model").and_then(Value::as_str) else {
            return Err(malformed(method, "model is missing"));
        };
        return Ok(CodexLine::Model {
            thread_id,
            model: model.to_owned(),
        });
    }
    if method == BOARD_TOOLS_METHOD {
        let p = params_object().map_err(|e| malformed(method, e))?;
        let dynamic = opt(p, "dynamic", Value::as_bool).map_err(|e| malformed(method, &e))?;
        return Ok(CodexLine::BoardTools { dynamic });
    }
    if !KEPT_METHODS.contains(&method) {
        return Err(LineProblem::Unknown {
            method: method.into(),
        });
    }
    let emitted_at_ms =
        opt(value, "emittedAtMs", Value::as_f64).map_err(|e| malformed(method, &e))?;
    Ok(CodexLine::Notification {
        method: method.to_owned(),
        params: params.cloned().unwrap_or(Value::Null),
        emitted_at_ms,
    })
}

/// One line of `out.jsonl` (without its newline), decoded; a problem for one to log and skip.
pub fn decode_line(line: &str) -> Result<CodexLine, LineProblem> {
    // The read, the clone of its params and the drop of what's left on a stack grown for a deep line.
    huntaway_store::json_text::from_str_then(line, |v| decode_value(&v))
        .unwrap_or(Err(LineProblem::NotJson))
}

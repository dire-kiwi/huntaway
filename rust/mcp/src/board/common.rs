//! What the board's tools share (mcp/tools/common.ts): the arguments as the handlers read them, the services' errors
//! as the agent is told them, and the hops between agents.

use huntaway_board::Fail;
use huntaway_protocol::errors::RpcError;
use serde_json::{Map, Value};

use crate::tool::{Caller, ToolError};

/// The arguments with those given as null dropped (`boardTool` without `keepNulls`): the old tools read null as "not
/// given".
pub fn drop_nulls(args: Map<String, Value>) -> Map<String, Value> {
    args.into_iter().filter(|(_, v)| !v.is_null()).collect()
}

/// A string argument as given (none if absent or not a string).
pub fn str_arg<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

/// A string argument, or None when it's left out or blank (`given`, the old `str_arg`).
pub fn given(args: &Map<String, Value>, key: &str) -> Option<String> {
    str_arg(args, key)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub fn bool_arg(args: &Map<String, Value>, key: &str) -> Option<bool> {
    args.get(key).and_then(Value::as_bool)
}

/// A list of strings argument.
pub fn strings_arg(args: &Map<String, Value>, key: &str) -> Option<Vec<String>> {
    args.get(key).and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect()
    })
}

/// A board service's error as the agent is told it (`toolErrorOf`): not found (so linked hosts may be asked), or the
/// reason a change was refused. A defect is the board failing.
pub fn told(e: Fail) -> ToolError {
    match e {
        Fail::Defect(d) => ToolError::defect(format!("Error: {d}")),
        Fail::Error(e) => rpc_told(e),
    }
}

/// An `RpcError` as the agent is told it.
pub fn rpc_told(e: RpcError) -> ToolError {
    match e {
        RpcError::NotFound { what, id } => ToolError::not_found(format!("{what} {id}")),
        RpcError::Invalid { reason, .. } => ToolError::other(reason),
        RpcError::Conflict { detail, .. } => ToolError::other(detail),
        RpcError::Unavailable { what, reason } => ToolError::other(format!("{what}: {reason}")),
        RpcError::External { service, reason } => ToolError::other(format!("{service}: {reason}")),
        other => ToolError::defect(format!("Error: {}", other.tag())),
    }
}

/// A database error as the board failing.
pub fn store_told(e: impl std::fmt::Display) -> ToolError {
    ToolError::defect(format!("Error: database: {e}"))
}

/// The most hops a message one agent sends another may be (docs/plan/07-agents.md, Hops between agents).
pub const MAX_HOPS: i64 = 3;

/// The hops of what the caller wakes another task's agent with: one more than its turn's.
pub fn next_hops(caller: &Caller) -> i64 {
    caller.hops + 1
}

/// Why the board wouldn't wake another agent for the caller: it would be past `MAX_HOPS`.
pub fn too_many_hops(what: &str) -> String {
    format!(
        "{what}: agents have been waking one another without the user (by messages or tasks they start) {MAX_HOPS} times in a row, \
as many as the board lets go. Stop messaging other tasks' agents and report to the user instead: say what you'd have sent and to whom, \
with request_user_input if you need their answer."
    )
}

/// `JSON.stringify` of a string (`toJson`).
pub fn quoted(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// The caller's agent, as the actor of what it changes.
pub fn agent(caller: &Caller) -> huntaway_platform::changes::Actor {
    huntaway_platform::changes::Actor::Agent {
        task_id: caller.task.as_ref().map(|t| t.id.clone()),
    }
}

/// JavaScript's `toLowerCase`-free ASCII comparison (`asciiLower(a) === asciiLower(b)`).
pub fn same_text(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn errors_as_the_agent_is_told_them() {
        assert_eq!(
            told(Fail::Error(RpcError::not_found("task", "X-1"))),
            ToolError::not_found("task X-1")
        );
        assert_eq!(
            told(Fail::Error(RpcError::invalid("title", "no"))),
            ToolError::other("no")
        );
        let nulls = drop_nulls(json!({"a": null, "b": 1}).as_object().unwrap().clone());
        assert_eq!(Value::Object(nulls), json!({"b": 1}));
    }
}

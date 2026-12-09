//! A subagent call's state as its task_* lines and its result say it (apps/server/src/agents/claude/subagents.ts).
//!
//! The state is a JSON object, not the protocol's struct: it goes out as it is in an `item.updated`'s patch, where the
//! order of its keys is the order the TypeScript's object spreads gave them (a key that is there keeps its place, a new
//! one goes last, one taken out closes up).

use serde_json::{Map, Value};

use super::lines::TaskLine;
use crate::json::{flat, js_trim_start, js_value, str_field, uint};

/// A subagent's state, as its call's `subagent` (`SubagentState`, keys in the order they were set).
pub type Subagent = Map<String, Value>;

/// How Claude says a subagent ended, as a SubagentStatus; None if what it says isn't an end.
pub fn subagent_end(status: Option<&str>) -> Option<&'static str> {
    match status? {
        "completed" | "success" => Some("completed"),
        "failed" | "error" => Some("failed"),
        "killed" | "stopped" | "cancelled" | "interrupted" => Some("stopped"),
        _ => None,
    }
}

fn set(s: &mut Subagent, key: &str, value: Value) {
    s.insert(key.into(), value);
}

/// Its `status`.
pub fn status(s: &Subagent) -> Option<&str> {
    s.get("status").and_then(Value::as_str)
}

/// Ended with `status` at `at`, or at its first end if it ran again since.
fn ended(s: &Subagent, status: &str, at: &str) -> Subagent {
    let mut next = s.clone();
    set(&mut next, "status", Value::String(status.into()));
    let when = next
        .get("ended_at")
        .cloned()
        .filter(|v| !v.is_null())
        .unwrap_or_else(|| Value::String(at.into()));
    set(&mut next, "ended_at", when);
    next
}

/// A field of a task line as `str` reads it: a string that isn't empty.
fn line_str(v: &Option<Option<String>>) -> Option<&str> {
    flat(v).map(String::as_str).filter(|s| !s.is_empty())
}

/// A subagent call's subagent, as a task_started (of a `local_agent`) says it has started. `model`: what its input
/// asked for.
pub fn subagent_started(s: Option<&Subagent>, line: &TaskLine, model: Option<&str>) -> Subagent {
    let mut next = s.cloned().unwrap_or_default();
    set(&mut next, "status", Value::String("running".into()));
    if flat(&line.is_backgrounded) == Some(&true) {
        set(&mut next, "background", Value::Bool(true));
    }
    if let Some(t) = line_str(&line.subagent_type) {
        set(&mut next, "agent_type", Value::String(t.into()));
    }
    if let Some(m) = line_str(&line.model).or(model) {
        set(&mut next, "model", Value::String(m.into()));
    }
    next
}

/// Continued (with SendMessage) after it ended: running again, with no end or report yet.
pub fn subagent_resumed(s: &Subagent) -> Subagent {
    let mut next = s.clone();
    next.shift_remove("summary");
    next.shift_remove("ended_at");
    set(&mut next, "status", Value::String("running".into()));
    next
}

/// A subagent after a task_progress, task_updated or task_notification about it, read `at`.
pub fn subagent_task(s: &Subagent, line: &TaskLine, at: &str) -> Subagent {
    let running = status(s) == Some("running");
    let usage = flat(&line.usage);
    let tool_uses = uint(
        usage
            .and_then(|u| flat(&u.tool_uses))
            .map(|n| js_value(*n))
            .as_ref(),
    );
    match line.subtype.as_str() {
        "task_progress" => {
            let mut next = s.clone();
            if let Some(a) = line_str(&line.description) {
                set(&mut next, "activity", Value::String(a.into()));
            }
            if let Some(n) = tool_uses {
                set(&mut next, "tool_uses", js_value(n));
            }
            next
        }
        "task_updated" => {
            let patch = flat(&line.patch)
                .and_then(|p| flat(&p.status))
                .map(String::as_str);
            if patch == Some("running") {
                return subagent_resumed(s);
            }
            match subagent_end(patch) {
                Some(end) if running => ended(s, end, at),
                _ => s.clone(),
            }
        }
        "task_notification" => {
            let end = subagent_end(flat(&line.status).map(String::as_str));
            let mut next = match end {
                Some(end) if running => ended(s, end, at),
                _ => s.clone(),
            };
            if let Some(n) = tool_uses {
                set(&mut next, "tool_uses", js_value(n));
            }
            // A foreground subagent's report is its call's result.
            if s.get("background") == Some(&Value::Bool(true))
                && let Some(summary) = line_str(&line.summary)
            {
                set(&mut next, "summary", Value::String(summary.into()));
            }
            next
        }
        _ => s.clone(),
    }
}

/// What the old `slim` kept of an Agent call's `tool_use_result` (one with an `agentId`); none for any other.
pub fn agent_result_meta(tool_use_result: Option<&Value>) -> Map<String, Value> {
    match tool_use_result {
        Some(Value::Object(o)) if o.contains_key("agentId") => o.clone(),
        _ => Map::new(),
    }
}

/// A subagent call's subagent, as its result says (`meta`: what `agent_result_meta` keeps of it); None for a call whose
/// subagent never started.
pub fn subagent_result(
    s: Option<&Subagent>,
    is_error: bool,
    interrupted: bool,
    meta: &Map<String, Value>,
    text: &str,
    at: &str,
) -> Option<Subagent> {
    if s.is_none() && is_error {
        return None;
    }
    let meta_value = Value::Object(meta.clone());
    let mut next = s.cloned().unwrap_or_else(|| {
        let mut m = Map::new();
        set(&mut m, "status", Value::String("running".into()));
        m
    });
    if let Some(m) = str_field(&meta_value, "resolvedModel") {
        set(&mut next, "model", Value::String(m.into()));
    }
    if let Some(t) = str_field(&meta_value, "agentType") {
        set(&mut next, "agent_type", Value::String(t.into()));
    }
    if let Some(n) = uint(meta.get("totalToolUseCount")) {
        set(&mut next, "tool_uses", js_value(n));
    }
    // A background subagent's call returns as soon as it has started it.
    if meta.get("isAsync") == Some(&Value::Bool(true))
        || meta.get("status").and_then(Value::as_str) == Some("async_launched")
        || js_trim_start(text).starts_with("Async agent launched")
    {
        set(&mut next, "background", Value::Bool(true));
        return Some(next);
    }
    if status(&next) != Some("running") {
        return Some(next);
    }
    let end = if is_error {
        if interrupted { "stopped" } else { "failed" }
    } else {
        subagent_end(meta.get("status").and_then(Value::as_str)).unwrap_or("completed")
    };
    Some(ended(&next, end, at))
}

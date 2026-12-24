//! A subagent's state, as its call's item has it, and how what Claude Code says of its task changes it.

use serde_json::{Value, json};

use super::tools::{give, str_of, uint};

fn end_of(status: &Value) -> Option<&'static str> {
    Some(match status.as_str()? {
        "completed" | "success" => "completed",
        "failed" | "error" => "failed",
        "killed" | "stopped" | "cancelled" | "interrupted" => "stopped",
        _ => return None,
    })
}
pub fn is_running(s: &Value) -> bool {
    s["status"] == "running"
}
fn ended(mut s: Value, status: &str, at: &str) -> Value {
    s["status"] = json!(status);
    if s["ended_at"].is_null() {
        s["ended_at"] = json!(at);
    }
    s
}

pub fn started(s: Option<&Value>, line: &Value, model: Option<&str>) -> Value {
    let mut out = s.cloned().unwrap_or_else(|| json!({}));
    out["status"] = json!("running");
    give(&mut out, "background", (line["is_backgrounded"] == true).then_some(true));
    give(&mut out, "agent_type", str_of(line, "subagent_type"));
    give(&mut out, "model", str_of(line, "model").or(model));
    out
}

pub fn resumed(s: &Value) -> Value {
    let mut out = s.clone();
    if let Some(fields) = out.as_object_mut() {
        fields.remove("summary");
        fields.remove("ended_at");
    }
    out["status"] = json!("running");
    out
}

/// What a line about its task makes of it.
pub fn told(s: &Value, line: &Value, at: &str) -> Value {
    let running = is_running(s);
    let tool_uses = uint(&line["usage"]["tool_uses"]);
    let mut out = s.clone();
    match line["subtype"].as_str().unwrap_or_default() {
        "task_progress" => {
            give(&mut out, "activity", str_of(line, "description"));
            give(&mut out, "tool_uses", tool_uses);
        }
        "task_updated" => {
            let status = &line["patch"]["status"];
            if status == "running" {
                return resumed(s);
            }
            if let Some(end) = end_of(status).filter(|_| running) {
                out = ended(out, end, at);
            }
        }
        "task_notification" => {
            if let Some(end) = end_of(&line["status"]).filter(|_| running) {
                out = ended(out, end, at);
            }
            give(&mut out, "tool_uses", tool_uses);
            give(&mut out, "summary", str_of(line, "summary").filter(|_| s["background"] == true));
        }
        _ => {}
    }
    out
}

/// What its call's result makes of it; `about` is what Claude Code says of the result beside its text.
pub fn result(s: Option<&Value>, is_error: bool, interrupted: bool, about: &Value, text: &str, at: &str) -> Option<Value> {
    if s.is_none() && is_error {
        return None;
    }
    let mut next = s.cloned().unwrap_or_else(|| json!({"status": "running"}));
    give(&mut next, "model", str_of(about, "resolvedModel"));
    give(&mut next, "agent_type", str_of(about, "agentType"));
    give(&mut next, "tool_uses", uint(&about["totalToolUseCount"]));
    if about["isAsync"] == true || about["status"] == "async_launched" || text.trim_start().starts_with("Async agent launched") {
        next["background"] = json!(true);
        return Some(next);
    }
    if !is_running(&next) {
        return Some(next);
    }
    let how = match (is_error, interrupted) {
        (true, true) => "stopped",
        (true, false) => "failed",
        _ => end_of(&about["status"]).unwrap_or("completed"),
    };
    Some(ended(next, how, at))
}

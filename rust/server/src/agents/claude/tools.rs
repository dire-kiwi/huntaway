//! A tool call as the board shows it, from the tool's name and what it was given, and what came of it as text.

use serde_json::{Map, Value, json};

use crate::threads::store::Meta;

const APP_SERVER: &str = "app";
/// The longest part of a tool's result that is kept.
pub const RESULT_MAX: usize = 30_000;

/// A field's text, unless it is empty.
pub fn str_of<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value[name].as_str().filter(|s| !s.is_empty())
}
pub fn string(value: &Value, name: &str) -> Option<String> {
    str_of(value, name).map(str::to_owned)
}
/// A whole number of nothing or more.
pub fn uint(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_f64().filter(|n| *n >= 0.0 && n.fract() == 0.0).map(|n| n as u64))
}
pub fn json_text(value: &Value) -> String {
    value.to_string()
}
/// Sets a field when there is something to set it to.
pub fn give(out: &mut Value, key: &str, value: Option<impl Into<Value>>) {
    if let Some(value) = value {
        out[key] = value.into();
    }
}
fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

pub fn kind_of(name: &str) -> &'static str {
    match name {
        "Bash" | "BashOutput" => "shell",
        "Read" | "NotebookRead" => "read",
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "ApplyPatch" => "edit",
        "Glob" | "Grep" => "search",
        "WebFetch" | "WebSearch" => "web",
        "Task" | "Agent" => "subagent",
        "TodoWrite" => "todo",
        _ => "other",
    }
}

fn patch_changes(changes: &Value) -> Vec<Value> {
    let one = |c: &Value| {
        let mut out = json!({"path": str_of(c, "path")?, "op": match c["kind"].as_str() { Some("add") => "add", Some("delete") => "delete", _ => "update" }});
        give(&mut out, "diff", str_of(c, "diff"));
        give(&mut out, "move_to", str_of(c, "move_path"));
        Some(out)
    };
    items(changes).iter().filter_map(one).collect()
}

fn todos(list: &Value) -> Vec<Value> {
    let one = |x: &Value| {
        let text = match &x["content"] {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => json_text(other),
        };
        let status = x["status"].as_str().filter(|s| matches!(*s, "in_progress" | "completed")).unwrap_or("pending");
        json!({"text": text, "status": status})
    };
    items(list).iter().map(one).collect()
}

/// The fields of a tool call that its name and input say.
pub fn fields(name: &str, input: &Value) -> Value {
    let input = if input.is_null() { json!({}) } else { input.clone() };
    let (mut tool, mut kind, mut server) = (name, kind_of(name), None);
    if let Some(rest) = name.strip_prefix("mcp__") {
        let (of, own) = rest.split_once("__").unwrap_or((rest, ""));
        tool = own;
        kind = if of == APP_SERVER { "app" } else { "mcp" };
        server = Some(of).filter(|s| !s.is_empty() && *s != APP_SERVER);
    }
    let mut out = json!({"name": tool, "kind": kind});
    give(&mut out, "server", server);
    match kind {
        "shell" => give(&mut out, "command", input["command"].as_str()),
        "read" => give(&mut out, "path", str_of(&input, "file_path")),
        "search" => {
            give(&mut out, "query", str_of(&input, "pattern"));
            give(&mut out, "path", str_of(&input, "path"));
        }
        "web" => {
            give(&mut out, "url", str_of(&input, "url"));
            give(&mut out, "query", str_of(&input, "query"));
        }
        "subagent" => give(&mut out, "title", str_of(&input, "description")),
        "edit" if name == "ApplyPatch" => out["changes"] = patch_changes(&input["changes"]).into(),
        "edit" => {
            let path = str_of(&input, "file_path").or_else(|| str_of(&input, "notebook_path"));
            give(&mut out, "changes", path.map(|p| json!([{"path": p, "op": "update"}])));
        }
        "todo" => out["todos"] = todos(&input["todos"]).into(),
        _ => {}
    }
    out["input"] = input;
    out
}

/// What a tool call is about, in a few words.
pub fn title(fields: &Value) -> String {
    let paths = items(&fields["changes"]).iter().filter_map(|c| c["path"].as_str()).collect::<Vec<_>>().join(", ");
    let own = str_of(fields, "command").or_else(|| str_of(fields, "path")).or(Some(paths.as_str()).filter(|p| !p.is_empty()));
    own.or_else(|| fields["name"].as_str()).unwrap_or_default().to_owned()
}

pub fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let kept = &text[..(0..=max).rev().find(|at| text.is_char_boundary(*at)).unwrap_or_default()];
    format!("{kept}\n… [truncated {} bytes]", text.len() - kept.len())
}

pub fn result_text(content: &Value) -> String {
    let part = |p: &Value| match p["type"].as_str() {
        _ if p["text"].as_str().is_some_and(|t| t.len() > RESULT_MAX) => p["text"].as_str().map(|t| truncate(t, RESULT_MAX)),
        Some("text") => Some(p["text"].as_str().unwrap_or_default().to_owned()),
        Some("image") => Some("[image]".into()),
        Some("tool_reference") => p["tool_name"].as_str().map(str::to_owned),
        _ => None,
    };
    match content {
        Value::String(s) => truncate(s, RESULT_MAX),
        Value::Array(parts) => parts.iter().filter_map(part).collect::<Vec<_>>().join("\n"),
        Value::Null => String::new(),
        other => json_text(other),
    }
}
pub fn is_truncated(text: &str) -> bool {
    text.len() > RESULT_MAX && text.contains("\n… [truncated ")
}

/// One question of those an agent asks at once.
pub fn question(q: &Value, id: &str, allow_other: bool) -> Value {
    let option = |o: &Value| {
        let mut out = json!({"label": o.as_str().or_else(|| o["label"].as_str())?});
        give(&mut out, "description", str_of(o, "description"));
        Some(out)
    };
    let options: Vec<Value> = items(&q["options"]).iter().filter_map(option).collect();
    let flag = |names: [&str; 2]| names.iter().any(|n| q[*n] == true);
    let mut out = json!({"id": id, "question": q["question"].as_str().unwrap_or_default()});
    give(&mut out, "header", str_of(q, "header"));
    give(&mut out, "options", (!options.is_empty()).then_some(options));
    give(&mut out, "multi_select", flag(["multi_select", "multiSelect"]).then_some(true));
    give(&mut out, "allow_other", (allow_other || flag(["allow_other", "isOther"])).then_some(true));
    give(&mut out, "secret", flag(["isSecret", "secret"]).then_some(true));
    out
}

/// How a turn ended.
#[derive(Clone, Debug, Default)]
pub struct TurnResult<'a> {
    pub ok: bool,
    pub interrupted: bool,
    pub text: Option<String>,
    pub fallback_error: &'a str,
    pub duration_ms: Option<u64>,
    pub compact: bool,
    pub metadata: Map<String, Value>,
}
pub fn turn_result(id: &str, at: &str, r: TurnResult<'_>) -> (Value, Meta) {
    let mut item = json!({"id": id, "type": "turn_result", "ok": r.ok, "created_at": at, "metadata": r.metadata});
    give(&mut item, "interrupted", r.interrupted.then_some(true));
    if !r.ok && (r.text.is_some() || !r.interrupted) {
        item["error"] = json!(r.text.as_deref().unwrap_or(r.fallback_error));
    }
    give(&mut item, "duration_ms", r.duration_ms);
    (item, Meta { result_text: r.text, compact: r.compact, ..Meta::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_says_what_it_does() {
        assert_eq!(fields("Bash", &json!({"command": "ls"})), json!({"name": "Bash", "kind": "shell", "command": "ls", "input": {"command": "ls"}}));
        let edit = fields("Edit", &json!({"file_path": "a.ts"}));
        assert_eq!((edit["changes"].clone(), title(&edit)), (json!([{"path": "a.ts", "op": "update"}]), "a.ts".into()));
        let mcp = fields("mcp__gh__pr_view", &Value::Null);
        assert_eq!(mcp, json!({"name": "pr_view", "kind": "mcp", "server": "gh", "input": {}}));
        assert_eq!(fields("mcp__app__x", &json!({}))["kind"], "app");
        let todo = fields("TodoWrite", &json!({"todos": [{"content": "A", "status": "completed"}, {"content": null, "status": "?"}]}));
        assert_eq!(todo["todos"], json!([{"text": "A", "status": "completed"}, {"text": "", "status": "pending"}]));
    }

    #[test]
    fn a_long_result_is_cut_between_characters() {
        let text = truncate(&"é".repeat(RESULT_MAX), 101);
        assert_eq!(text, format!("{}\n… [truncated {} bytes]", "é".repeat(50), RESULT_MAX * 2 - 100));
        assert_eq!(result_text(&json!([{"type": "text", "text": "a"}, {"type": "image"}, {"type": "x"}])), "a\n[image]");
        assert!(is_truncated(&result_text(&json!("x".repeat(RESULT_MAX + 1)))));
    }
}

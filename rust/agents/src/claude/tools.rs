//! What tools are, for the translator and for the board's permission prompts (apps/server/src/agents/claude/tools.ts):
//! a tool's kind by its name, a tool call's fields, a result's text (cut short as the old `slim` cut it), and an
//! AskUserQuestion's questions.

use huntaway_protocol::contracts::{
    FileChange, FileChangeOp, Question, QuestionOption, Todo, TodoStatus, ToolKind,
};
use huntaway_protocol::thread::utf16_len;
use serde_json::{Map, Value};

use crate::json::{field, json_text, str_field};

/// The MCP server whose tools are the app's own (`app` calls, not `mcp` ones).
const APP_SERVER: &str = "app";

/// A tool result's text longer than this (in UTF-8 bytes) is cut short, with a `\n… [truncated <n> bytes]` marker.
pub const RESULT_MAX_BYTES: usize = 30_000;

/// What a tool does, by its name.
pub fn kind_of(name: &str) -> ToolKind {
    match name {
        "Bash" | "BashOutput" => ToolKind::Shell,
        "Read" | "NotebookRead" => ToolKind::Read,
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "ApplyPatch" => ToolKind::Edit,
        "Glob" | "Grep" => ToolKind::Search,
        "WebFetch" | "WebSearch" => ToolKind::Web,
        "Task" | "Agent" => ToolKind::Subagent,
        "TodoWrite" => ToolKind::Todo,
        _ => ToolKind::Other,
    }
}

/// A tool call's fields that come from its name and input.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolFields {
    pub name: String,
    pub kind: ToolKind,
    pub input: Value,
    pub server: Option<String>,
    pub command: Option<String>,
    pub path: Option<String>,
    pub query: Option<String>,
    pub url: Option<String>,
    pub title: Option<String>,
    pub changes: Option<Vec<FileChange>>,
    pub todos: Option<Vec<Todo>>,
}

fn todo_status(status: Option<&Value>) -> TodoStatus {
    match status.and_then(Value::as_str) {
        Some("in_progress") => TodoStatus::InProgress,
        Some("completed") => TodoStatus::Completed,
        _ => TodoStatus::Pending,
    }
}

/// ApplyPatch's changes (Codex's file changes, stored as ApplyPatch), as edits.
fn patch_changes(changes: Option<&Value>) -> Vec<FileChange> {
    let Some(Value::Array(list)) = changes else {
        return vec![];
    };
    list.iter()
        .filter_map(|c| {
            let path = str_field(c, "path")?;
            let op = match field(c, "kind").and_then(Value::as_str) {
                Some("add") => FileChangeOp::Add,
                Some("delete") => FileChangeOp::Delete,
                _ => FileChangeOp::Update,
            };
            Some(FileChange {
                path: path.into(),
                op,
                diff: str_field(c, "diff").map(str::to_owned),
                move_to: str_field(c, "move_path").map(str::to_owned),
            })
        })
        .collect()
}

fn todos(list: Option<&Value>) -> Vec<Todo> {
    let Some(Value::Array(list)) = list else {
        return vec![];
    };
    list.iter()
        .map(|x| {
            let text = match field(x, "content") {
                Some(Value::String(s)) => s.clone(),
                None | Some(Value::Null) => String::new(),
                Some(other) => json_text(other),
            };
            Todo {
                text,
                status: todo_status(field(x, "status")),
            }
        })
        .collect()
}

/// A tool call's fields for a tool_use (`name`, `input`; none or null is `{}`).
pub fn tool_fields(name: &str, raw_input: Option<&Value>) -> ToolFields {
    let input = match raw_input {
        None | Some(Value::Null) => Value::Object(Map::new()),
        Some(v) => v.clone(),
    };
    let mut tool = name.to_owned();
    let mut kind = kind_of(name);
    let mut server = None;
    if let Some(rest) = name.strip_prefix("mcp__") {
        let (s, t) = match rest.find("__") {
            Some(at) => (&rest[..at], &rest[at + 2..]),
            None => (rest, ""),
        };
        server = (!s.is_empty()).then(|| s.to_owned());
        tool = t.to_owned();
        kind = ToolKind::Mcp;
        if server.as_deref() == Some(APP_SERVER) {
            kind = ToolKind::App;
            server = None;
        }
    }
    let s = |k: &str| str_field(&input, k).map(str::to_owned);
    let command = match field(&input, "command") {
        Some(Value::String(c)) => Some(c.clone()),
        _ => None,
    };
    let mut f = ToolFields {
        name: tool,
        kind,
        input: input.clone(),
        server,
        command: None,
        path: None,
        query: None,
        url: None,
        title: None,
        changes: None,
        todos: None,
    };
    match kind {
        ToolKind::Shell => f.command = command,
        ToolKind::Read => f.path = s("file_path"),
        ToolKind::Search => {
            f.query = s("pattern");
            f.path = s("path");
        }
        ToolKind::Web => {
            f.url = s("url");
            f.query = s("query");
        }
        ToolKind::Subagent => f.title = s("description"),
        _ => {}
    }
    if kind == ToolKind::Edit && name == "ApplyPatch" {
        f.changes = Some(patch_changes(field(&input, "changes")));
    } else if kind == ToolKind::Edit {
        if let Some(path) = s("file_path").or_else(|| s("notebook_path")) {
            f.changes = Some(vec![FileChange {
                path,
                op: FileChangeOp::Update,
                diff: None,
                move_to: None,
            }]);
        }
    } else if kind == ToolKind::Todo {
        f.todos = Some(todos(field(&input, "todos")));
    }
    f
}

/// A permission's title: what it's about, in a few words.
pub fn tool_title(f: &ToolFields) -> String {
    if let Some(c) = f.command.as_deref().filter(|c| !c.is_empty()) {
        return c.into();
    }
    if let Some(p) = f.path.as_deref().filter(|p| !p.is_empty()) {
        return p.into();
    }
    if let Some(changes) = f.changes.as_ref().filter(|c| !c.is_empty()) {
        return changes
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>()
            .join(", ");
    }
    f.name.clone()
}

/// `text` cut to at most `max` UTF-8 bytes (at a character's start) and marked so, if it is longer.
pub fn truncate(text: &str, max: usize) -> String {
    let bytes = text.as_bytes();
    if bytes.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n… [truncated {} bytes]",
        &text[..end],
        bytes.len() - end
    )
}

/// A tool result's content as text: text parts joined by newlines, each cut short as the old `slim` did; images are
/// `[image]`.
pub fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => truncate(s, RESULT_MAX_BYTES),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| {
                let o = part.as_object()?;
                let text = o.get("text");
                if let Some(Value::String(t)) = text
                    && t.len() > RESULT_MAX_BYTES
                {
                    return Some(truncate(t, RESULT_MAX_BYTES));
                }
                match o.get("type").and_then(Value::as_str) {
                    Some("text") => Some(text.and_then(Value::as_str).unwrap_or("").to_owned()),
                    Some("image") => Some("[image]".into()),
                    Some("tool_reference") => o
                        .get("tool_name")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    _ => None,
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        None | Some(Value::Null) => String::new(),
        Some(other) => json_text(other),
    }
}

/// Whether a result's text was cut short (`result_text`'s marker on a text that long).
pub fn is_truncated(text: &str) -> bool {
    utf16_len(text) > RESULT_MAX_BYTES && text.contains("\n… [truncated ")
}

/// A protocol question from an AskUserQuestion question (or Codex's request_user_input one), with its id;
/// `allow_other`: it always takes an answer of one's own.
pub fn question(q: &Value, id: &str, allow_other: bool) -> Question {
    let text = field(q, "question").and_then(Value::as_str).unwrap_or("");
    let options: Vec<QuestionOption> = match field(q, "options") {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|o| {
                let label = match o {
                    Value::String(s) => s.clone(),
                    _ => field(o, "label")?.as_str()?.to_owned(),
                };
                Some(QuestionOption {
                    label,
                    description: str_field(o, "description").map(str::to_owned),
                })
            })
            .collect(),
        _ => vec![],
    };
    let flag = |names: &[&str]| {
        q.is_object()
            && names
                .iter()
                .any(|n| field(q, n) == Some(&Value::Bool(true)))
    };
    Question {
        id: id.into(),
        question: text.into(),
        header: str_field(q, "header").map(str::to_owned),
        options: (!options.is_empty()).then_some(options),
        multi_select: flag(&["multi_select", "multiSelect"]).then_some(true),
        allow_other: (allow_other || flag(&["allow_other", "isOther"])).then_some(true),
        secret: flag(&["isSecret", "secret"]).then_some(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_result_cut_short_at_a_character() {
        let long = format!("{}é", "x".repeat(RESULT_MAX_BYTES - 1));
        let cut = truncate(&long, RESULT_MAX_BYTES);
        assert_eq!(
            cut,
            format!(
                "{}\n… [truncated 2 bytes]",
                "x".repeat(RESULT_MAX_BYTES - 1)
            )
        );
        assert!(is_truncated(&truncate(
            &"y".repeat(RESULT_MAX_BYTES + 1),
            RESULT_MAX_BYTES
        )));
        assert_eq!(
            result_text(Some(
                &json!([{"type": "image"}, {"type": "text", "text": "a"}, 3])
            )),
            "[image]\na"
        );
        assert_eq!(result_text(Some(&json!({"a": 1}))), r#"{"a":1}"#);
    }

    #[test]
    fn mcp_tools_and_the_apps() {
        let f = tool_fields("mcp__gh__pr_merge", None);
        assert_eq!(
            (f.kind, f.name.as_str(), f.server.as_deref()),
            (ToolKind::Mcp, "pr_merge", Some("gh"))
        );
        let f = tool_fields("mcp__app__x", Some(&json!(null)));
        assert_eq!((f.kind, f.server), (ToolKind::App, None));
        assert_eq!(f.input, json!({}));
        assert_eq!(
            tool_title(&tool_fields("Write", Some(&json!({"file_path": "/f"})))),
            "/f"
        );
    }
}

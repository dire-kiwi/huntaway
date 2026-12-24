//! What a tool call says of itself in a thread: its label, its summary and an icon's name. Ported from `toolMeta` in
//! apps/web/src/components/task/thread/tools.tsx.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Glyph {
    Terminal,
    File,
    Pencil,
    Search,
    Globe,
    Agent,
    Todos,
    Board,
    Docs,
    Image,
    Desktop,
    Wrench,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolMeta {
    pub glyph: Glyph,
    pub label: String,
    pub summary: String,
}

fn field(input: &Value, key: &str) -> String {
    match input.get(key) {
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => String::new(),
        Some(other) => other.to_string(),
    }
}

fn list<'a>(input: &'a Value, key: &str) -> &'a [Value] {
    input.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// `name` as [`super::thread::tool_name`] gives it. Paths under `cwd` are told from there.
pub fn tool_meta(name: &str, input: &Value, cwd: Option<&str>) -> ToolMeta {
    let made = |glyph, label: &str, summary: String| ToolMeta { glyph, label: label.into(), summary };
    let rel = |path: String| match cwd.and_then(|c| path.strip_prefix(c)).and_then(|p| p.strip_prefix('/')) {
        Some(inside) => inside.to_owned(),
        None => path,
    };
    let f = |key| field(input, key);
    match name {
        "Bash" => return made(Glyph::Terminal, "Ran", f("command")),
        "Read" => return made(Glyph::File, "Read", rel(f("file_path"))),
        "Edit" | "MultiEdit" => return made(Glyph::Pencil, "Edited", rel(f("file_path"))),
        "Write" => return made(Glyph::Pencil, "Wrote", rel(f("file_path"))),
        "NotebookEdit" => return made(Glyph::Pencil, "Edited", rel(f("notebook_path"))),
        "ApplyPatch" => {
            let changes = list(input, "changes");
            let all = |kind| !changes.is_empty() && changes.iter().all(|c| field(c, "kind") == kind);
            let label = if all("add") {
                "Wrote"
            } else if all("delete") {
                "Deleted"
            } else {
                "Edited"
            };
            return made(Glyph::Pencil, label, changes.iter().map(|c| rel(field(c, "path"))).collect::<Vec<_>>().join(", "));
        }
        "Grep" => {
            let path = rel(f("path"));
            return made(Glyph::Search, "Searched", if path.is_empty() { f("pattern") } else { format!("{}  in {path}", f("pattern")) });
        }
        "Glob" => return made(Glyph::Search, "Listed", f("pattern")),
        "WebFetch" => return made(Glyph::Globe, "Fetched", f("url")),
        "WebSearch" => return made(Glyph::Globe, "Searched web", f("query")),
        "Task" | "Agent" => return made(Glyph::Agent, "Subagent", f("description")),
        "TodoWrite" => return made(Glyph::Todos, "Updated todos", format!("{} items", list(input, "todos").len())),
        _ => {}
    }
    let named = |tool: &str, keys: [&'static str; 2]| match keys.into_iter().map(f).find(|v| !v.is_empty()) {
        Some(what) => format!("{tool}  “{what}”"),
        None => tool.to_owned(),
    };
    let Some(rest) = name.strip_prefix("mcp__") else { return made(Glyph::Wrench, name, String::new()) };
    match rest.split_once("__") {
        Some(("huntaway" | "issue_agent", tool)) => made(Glyph::Board, "Board", named(tool, ["title", "question"])),
        Some(("docs", tool)) => made(Glyph::Docs, "Docs", named(tool, ["title", "slug"])),
        Some(("images", "generate_image")) => made(Glyph::Image, "Generated an image", f("title")),
        Some(("images", "edit_image")) => made(Glyph::Image, "Edited an image", f("title")),
        Some(("desktop", tool)) => made(Glyph::Desktop, "Desktop", tool.to_owned()),
        _ => made(Glyph::Wrench, &rest.replace("__", " · "), String::new()),
    }
}

/// What a call was given, for who opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Code(String),
    /// Each file's name with the lines of its change.
    Diff(Vec<(String, Vec<String>)>),
}

pub fn tool_input(name: &str, input: &Value) -> Option<Input> {
    let lines = |sign: &str, text: &str| text.split('\n').map(|l| format!("{sign} {l}")).collect::<Vec<_>>();
    let edit = |e: &Value| [lines("-", &field(e, "old_string")), lines("+", &field(e, "new_string"))].concat();
    let path = field(input, "file_path");
    Some(match name {
        "Bash" => Input::Code(field(input, "command")),
        "Edit" => Input::Diff(vec![(path, edit(input))]),
        "MultiEdit" => Input::Diff(vec![(path, list(input, "edits").iter().flat_map(edit).collect())]),
        "Write" => Input::Code(field(input, "content")),
        "ApplyPatch" => {
            let change = |c: &Value| (field(c, "path"), field(c, "diff").trim_end_matches('\n').split('\n').map(str::to_owned).collect());
            Input::Diff(list(input, "changes").iter().map(change).collect())
        }
        _ if input.as_object().is_none_or(serde_json::Map::is_empty) => return None,
        _ => Input::Code(serde_json::to_string_pretty(input).unwrap_or_default()),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn says_what_a_tool_did_to_what() {
        let of = |name: &str, input: Value| {
            let m = tool_meta(name, &input, Some("/w/tree"));
            format!("{} | {}", m.label, m.summary)
        };
        assert_eq!(of("Bash", json!({ "command": "ls -la" })), "Ran | ls -la");
        assert_eq!(of("Read", json!({ "file_path": "/w/tree/src/a.rs" })), "Read | src/a.rs");
        assert_eq!(of("Edit", json!({ "file_path": "/w/treetop/a.rs" })), "Edited | /w/treetop/a.rs");
        assert_eq!(of("Grep", json!({ "pattern": "fn main", "path": "/w/tree/src" })), "Searched | fn main  in src");
        assert_eq!(of("ApplyPatch", json!({ "changes": [{ "path": "/w/tree/a", "kind": "add" }, { "path": "b", "kind": "add" }] })), "Wrote | a, b");
        assert_eq!(of("TodoWrite", json!({ "todos": [1, 2] })), "Updated todos | 2 items");
        assert_eq!(of("mcp__huntaway__create_task", json!({ "title": "New" })), "Board | create_task  “New”");
        assert_eq!(of("mcp__docs__list_documents", Value::Null), "Docs | list_documents");
        assert_eq!(of("mcp__linear__get_issue", json!({ "id": 3 })), "linear · get_issue | ");
        assert_eq!(of("ExitPlanMode", json!({})), "ExitPlanMode | ");
    }

    #[test]
    fn opens_to_code_or_a_diff() {
        assert_eq!(tool_input("Bash", &json!({ "command": "ls" })), Some(Input::Code("ls".into())));
        let edit = json!({ "file_path": "a", "old_string": "x\ny", "new_string": "z" });
        assert_eq!(tool_input("Edit", &edit), Some(Input::Diff(vec![("a".into(), vec!["- x".into(), "- y".into(), "+ z".into()])])));
        assert_eq!(tool_input("Other", &json!({})), None);
        assert_eq!(tool_input("Other", &json!({ "a": 1 })), Some(Input::Code("{\n  \"a\": 1\n}".into())));
    }
}

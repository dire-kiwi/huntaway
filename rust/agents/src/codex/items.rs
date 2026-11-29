//! What a Codex item shows as (apps/server/src/agents/codex/items.ts): the tool call it is, with the board's names
//! (Bash, ApplyPatch, `mcp__<server>__<tool>`, WebSearch and WebFetch, Read), and what a finished one returned. Plain
//! functions over the app-server's items as they come (`Value`), shared by the translator and the requests.

use serde_json::{Map, Value, json};

pub use crate::claude::access::tool_prefix;

/// The adapter's own notification (not Codex's) of whether a new thread took the board's tools as dynamic tools: it
/// says `{"dynamic": false}` when Codex wouldn't, and the thread has the board's MCP server instead.
pub const BOARD_TOOLS_METHOD: &str = "huntaway/boardTools";
/// The adapter's own notification of the model a thread runs on (`{threadId, model}`), for the board's token counts.
pub const MODEL_METHOD: &str = "huntaway/model";

static NULL: Value = Value::Null;

/// A string field of an unknown value (`strField`): None unless it is a string (an empty one too).
pub fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.as_object()?.get(key)?.as_str()
}

/// A field of an unknown value (`field`): null where it is missing, or `v` isn't an object.
pub fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.as_object().and_then(|o| o.get(key)).unwrap_or(&NULL)
}

/// Whether `v` is an object with `key` (`has`).
pub fn has(v: &Value, key: &str) -> bool {
    v.as_object().is_some_and(|o| o.contains_key(key))
}

/// A number that is a whole one (`Number.isInteger`).
pub fn integer(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)),
        _ => None,
    }
}

/// A child keeps the same row across spawn, wait, follow-up and resumed runs. Its messages can arrive before the spawn
/// call returns, so its thread id names it rather than the spawn's item id.
pub fn subagent_id(thread_id: &str) -> String {
    format!("codex-agent-{thread_id}")
}

/// Whether a notification's `params` are the main thread's (`session`): one naming no thread is.
pub fn own_thread(params: &Value, session: Option<&str>) -> bool {
    match str_field(params, "threadId") {
        None => true,
        Some(id) => session == Some(id),
    }
}

/// JavaScript's `/\s/u`.
fn js_space(c: char) -> bool {
    c == '\u{FEFF}' || (c.is_whitespace() && c != '\u{85}')
}

/// `s` unquoted, if it is exactly one shell word (e.g. `'a b'"c"\'d`).
fn shell_word(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => loop {
                let n = chars.next()?;
                if n == '\'' {
                    break;
                }
                out.push(n);
            },
            '"' => loop {
                let n = chars.next()?;
                if n == '"' {
                    break;
                }
                if n == '\\' {
                    let e = chars.next()?;
                    if matches!(e, '"' | '\\' | '$' | '`') {
                        out.push(e);
                    } else if e != '\n' {
                        out.push('\\');
                        out.push(e);
                    }
                } else {
                    out.push(n);
                }
            },
            '\\' => out.push(chars.next()?),
            c if js_space(c) => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// `/usr/bin/bash -lc 'ls -la'` → `ls -la`: the command as the agent wrote it.
pub fn display_command(cmd: &str) -> String {
    for flag in [" -lc ", " -c "] {
        let Some(i) = cmd.find(flag) else { continue };
        let shell = &cmd[..i];
        let rest = &cmd[i + flag.len()..];
        if shell.ends_with("sh")
            && !shell.contains(' ')
            && let Some(script) = shell_word(crate::json::js_trim(rest))
        {
            return script;
        }
    }
    cmd.to_owned()
}

/// A file change item's changes, as ApplyPatch's input has them.
pub fn file_changes(item: &Value) -> Vec<Value> {
    let Some(changes) = field(item, "changes").as_array() else {
        return vec![];
    };
    changes
        .iter()
        .map(|c| {
            let kind = field(c, "kind");
            json!({
                "path": field(c, "path"),
                "kind": field(kind, "type"),
                "move_path": field(kind, "move_path"),
                "diff": field(c, "diff"),
            })
        })
        .collect()
}

/// The tool call an item shows as: its name and input. None for items that aren't tool calls.
pub fn tool_use(item: &Value) -> Option<(String, Value)> {
    match str_field(item, "type").unwrap_or("") {
        "commandExecution" => Some((
            "Bash".into(),
            json!({
                "command": display_command(str_field(item, "command").unwrap_or("")),
                "cwd": field(item, "cwd"),
            }),
        )),
        "fileChange" => Some((
            "ApplyPatch".into(),
            json!({ "changes": file_changes(item) }),
        )),
        "mcpToolCall" => Some((
            format!(
                "{}__{}",
                tool_prefix(str_field(item, "server").unwrap_or("")),
                str_field(item, "tool").unwrap_or("")
            ),
            field(item, "arguments").clone(),
        )),
        "dynamicToolCall" => {
            // The board's tools (requests.rs' `board_tools`) are named as its MCP server's are.
            let ns = str_field(item, "namespace");
            let tool = str_field(item, "tool").unwrap_or("tool");
            let name = match ns {
                Some(ns) if !ns.is_empty() => format!("{}__{tool}", tool_prefix(ns)),
                _ => tool.to_owned(),
            };
            Some((name, field(item, "arguments").clone()))
        }
        "webSearch" => match str_field(field(item, "action"), "url") {
            Some(url) => Some(("WebFetch".into(), json!({ "url": url }))),
            None => Some((
                "WebSearch".into(),
                json!({ "query": field(item, "query") }),
            )),
        },
        "imageView" => Some(("Read".into(), json!({ "file_path": field(item, "path") }))),
        "collabAgentToolCall" => {
            // Spawning succeeds before the child finishes. Its row is made from the child's thread, not from this
            // short-lived tool call; other collab calls aren't new agents.
            let tool = str_field(item, "tool");
            if tool == Some("spawnAgent") && str_field(item, "status") != Some("failed") {
                return None;
            }
            Some((
                tool.unwrap_or("collab").to_owned(),
                json!({ "prompt": field(item, "prompt"), "receiver_thread_ids": field(item, "receiverThreadIds") }),
            ))
        }
        _ => None,
    }
}

/// Items whose call is shown when they start; the others only once they're done.
pub fn shown_at_start(kind: &str) -> bool {
    matches!(
        kind,
        "commandExecution" | "fileChange" | "mcpToolCall" | "dynamicToolCall" | "collabAgentToolCall"
    )
}

/// What a finished tool item returned: its output, and whether it is an error.
pub fn tool_output(item: &Value) -> (String, bool) {
    let status = str_field(item, "status").unwrap_or("completed");
    match str_field(item, "type").unwrap_or("") {
        "commandExecution" => {
            let mut out = str_field(item, "aggregatedOutput").unwrap_or("").to_owned();
            let code = integer(field(item, "exitCode"));
            if status == "declined" {
                return ("The command was declined.".into(), true);
            }
            if let Some(code) = code
                && code != 0
            {
                let sep = if out.is_empty() || out.ends_with('\n') {
                    ""
                } else {
                    "\n"
                };
                out.push_str(&format!("{sep}(exit code {code})"));
            }
            (
                out,
                status == "failed" || code.is_some_and(|c| c != 0),
            )
        }
        "fileChange" => match status {
            "declined" => ("The change was declined.".into(), true),
            "failed" => ("The change couldn't be applied.".into(), true),
            _ => ("Applied.".into(), false),
        },
        "mcpToolCall" => {
            if let Some(e) = str_field(field(item, "error"), "message") {
                return (e.to_owned(), true);
            }
            let parts = field(field(item, "result"), "content")
                .as_array()
                .cloned()
                .unwrap_or_default();
            let text: Vec<String> = parts
                .iter()
                .map(|c| match str_field(c, "text") {
                    Some(t) => t.to_owned(),
                    None => format!("[{}]", str_field(c, "type").unwrap_or("content")),
                })
                .collect();
            (text.join("\n"), status == "failed")
        }
        "dynamicToolCall" => {
            let parts = field(item, "contentItems")
                .as_array()
                .cloned()
                .unwrap_or_default();
            let text: Vec<&str> = parts.iter().filter_map(|c| str_field(c, "text")).collect();
            (
                text.join("\n"),
                field(item, "success") == &Value::Bool(false) || status == "failed",
            )
        }
        "webSearch" => (
            match field(item, "results").as_array() {
                Some(r) => format!("{} results", r.len()),
                None => String::new(),
            },
            false,
        ),
        "collabAgentToolCall" => (
            json_pretty(field(item, "agentsStates")),
            status == "failed",
        ),
        _ => (String::new(), status == "failed"),
    }
}

/// JSON with two spaces' indent, as `JSON.stringify(v, null, 2)` writes it.
pub fn json_pretty(v: &Value) -> String {
    indent(v, "")
}

fn indent(v: &Value, at: &str) -> String {
    let inner = format!("{at}  ");
    match v {
        Value::Array(a) if a.is_empty() => "[]".into(),
        Value::Array(a) => {
            let parts: Vec<String> = a
                .iter()
                .map(|x| format!("{inner}{}", indent(x, &inner)))
                .collect();
            format!("[\n{}\n{at}]", parts.join(",\n"))
        }
        Value::Object(o) if o.is_empty() => "{}".into(),
        Value::Object(o) => {
            let parts: Vec<String> = js_order(o)
                .into_iter()
                .map(|(k, x)| {
                    format!(
                        "{inner}{}: {}",
                        Value::String(k.clone()),
                        indent(x, &inner)
                    )
                })
                .collect();
            format!("{{\n{}\n{at}}}", parts.join(",\n"))
        }
        other => crate::json::json_text(other),
    }
}

/// An object's entries in the order JavaScript iterates them: integer keys first, ascending, then the rest as given.
pub fn js_order(o: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let index = |k: &str| -> Option<u32> {
        if k == "0" || (!k.starts_with('0') && !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit())) {
            k.parse::<u32>().ok().filter(|n| *n < u32::MAX)
        } else {
            None
        }
    };
    let mut ints: Vec<(u32, (&String, &Value))> = o
        .iter()
        .filter_map(|(k, v)| index(k).map(|n| (n, (k, v))))
        .collect();
    ints.sort_by_key(|(n, _)| *n);
    let mut out: Vec<(&String, &Value)> = ints.into_iter().map(|(_, e)| e).collect();
    out.extend(o.iter().filter(|(k, _)| index(k).is_none()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwraps_shell_commands() {
        assert_eq!(
            display_command("/usr/bin/bash -lc 'ls -la && printf hi > hello.txt'"),
            "ls -la && printf hi > hello.txt"
        );
        assert_eq!(display_command("/bin/zsh -lc 'echo '\\''hi'\\'''"), "echo 'hi'");
        assert_eq!(display_command("bash -c \"make\""), "make");
        assert_eq!(
            display_command(r#"/usr/bin/bash -lc "printf 'hi\\n' && git commit -m \"Add it\"""#),
            r#"printf 'hi\n' && git commit -m "Add it""#
        );
        assert_eq!(display_command("git status"), "git status");
        assert_eq!(
            display_command("python -c 'print(1)'"),
            "python -c 'print(1)'"
        );
        assert_eq!(
            display_command("/usr/bin/bash -lc \"cat <<'EOF'\n#\"'!/bin/sh'\"\nEOF\""),
            "cat <<'EOF'\n#!/bin/sh\nEOF"
        );
        assert_eq!(display_command("bash -lc 'a' 'b'"), "bash -lc 'a' 'b'");
    }

    #[test]
    fn shows_items_as_tools() {
        let cmd = json!({"type": "commandExecution", "id": "e1", "command": "/usr/bin/bash -lc 'false'", "status": "completed", "exitCode": 1, "aggregatedOutput": "nope\n"});
        assert_eq!(tool_use(&cmd).map(|t| t.0).as_deref(), Some("Bash"));
        assert_eq!(tool_output(&cmd), ("nope\n(exit code 1)".into(), true));
        let mcp = json!({"type": "mcpToolCall", "server": "huntaway", "tool": "get_task", "arguments": {"task_id": "IA-1"}, "status": "completed", "result": {"content": [{"type": "text", "text": "ok"}]}});
        assert_eq!(
            tool_use(&mcp).map(|t| t.0).as_deref(),
            Some("mcp__huntaway__get_task")
        );
        assert_eq!(tool_output(&mcp), ("ok".into(), false));
        assert_eq!(tool_use(&json!({"type": "userMessage"})), None);
        assert_eq!(
            tool_use(&json!({"type": "mcpToolCall", "server": "claude.ai Drive", "tool": "find"}))
                .map(|t| t.0)
                .as_deref(),
            Some("mcp__claude_ai_Drive__find")
        );
        assert_eq!(
            tool_output(&json!({"type": "collabAgentToolCall", "status": "completed", "agentsStates": {"a": {"status": "running"}}})),
            ("{\n  \"a\": {\n    \"status\": \"running\"\n  }\n}".into(), false)
        );
    }
}

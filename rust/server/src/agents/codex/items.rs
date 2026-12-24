//! What Codex's items are as tool calls.

use serde_json::{Value, json};

use crate::agents::access::tool_prefix;

/// The adapter's own lines: whether a thread has the board's tools of Codex's own kind, and which model it runs on.
pub const BOARD_TOOLS: &str = "huntaway/boardTools";
pub const MODEL: &str = "huntaway/model";

pub fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
pub fn text_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}
pub fn subagent_id(thread: &str) -> String {
    format!("codex-agent-{thread}")
}
/// Whether a line is about the session itself, not about a subagent of it.
pub fn own_thread(params: &Value, session: Option<&str>) -> bool {
    params["threadId"].as_str().is_none_or(|id| session == Some(id))
}

/// A text that a shell would read as one word; none when it is more, or isn't closed.
fn shell_word(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => loop {
                match chars.next()? {
                    '\'' => break,
                    n => out.push(n),
                }
            },
            '"' => loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => match chars.next()? {
                        e @ ('"' | '\\' | '$' | '`') => out.push(e),
                        '\n' => {}
                        e => out.extend(['\\', e]),
                    },
                    n => out.push(n),
                }
            },
            '\\' => out.push(chars.next()?),
            c if c.is_whitespace() => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// A command without the shell that Codex runs it in.
pub fn display_command(cmd: &str) -> String {
    for flag in [" -lc ", " -c "] {
        let Some((shell, script)) = cmd.split_once(flag) else { continue };
        if shell.ends_with("sh")
            && !shell.contains(' ')
            && let Some(script) = shell_word(script.trim())
        {
            return script;
        }
    }
    cmd.to_owned()
}

pub fn file_changes(item: &Value) -> Value {
    let one = |c: &Value| json!({"path": c["path"], "kind": c["kind"]["type"], "move_path": c["kind"]["move_path"], "diff": c["diff"]});
    list(&item["changes"]).iter().map(one).collect()
}

/// The tool an item is a call of, and what it was given.
pub fn tool_use(item: &Value) -> Option<(String, Value)> {
    let of = |name: &str, input: Value| Some((name.to_owned(), input));
    match text_of(item, "type") {
        "commandExecution" => of("Bash", json!({"command": display_command(text_of(item, "command")), "cwd": item["cwd"]})),
        "fileChange" => of("ApplyPatch", json!({"changes": file_changes(item)})),
        "mcpToolCall" => of(&format!("{}__{}", tool_prefix(text_of(item, "server")), text_of(item, "tool")), item["arguments"].clone()),
        "dynamicToolCall" => {
            let tool = item["tool"].as_str().unwrap_or("tool");
            match item["namespace"].as_str().filter(|n| !n.is_empty()) {
                Some(ns) => of(&format!("{}__{tool}", tool_prefix(ns)), item["arguments"].clone()),
                None => of(tool, item["arguments"].clone()),
            }
        }
        "webSearch" => match item["action"]["url"].as_str() {
            Some(url) => of("WebFetch", json!({"url": url})),
            None => of("WebSearch", json!({"query": item["query"]})),
        },
        "imageView" => of("Read", json!({"file_path": item["path"]})),
        "collabAgentToolCall" => {
            let tool = item["tool"].as_str();
            if tool == Some("spawnAgent") && item["status"] != "failed" {
                return None;
            }
            of(tool.unwrap_or("collab"), json!({"prompt": item["prompt"], "receiver_thread_ids": item["receiverThreadIds"]}))
        }
        _ => None,
    }
}

pub fn shown_at_start(kind: &str) -> bool {
    ["commandExecution", "fileChange", "mcpToolCall", "dynamicToolCall", "collabAgentToolCall"].contains(&kind)
}

/// What came of an item as text, and whether it went wrong.
pub fn tool_output(item: &Value) -> (String, bool) {
    let status = item["status"].as_str().unwrap_or("completed");
    let failed = status == "failed";
    match text_of(item, "type") {
        "commandExecution" => {
            if status == "declined" {
                return ("The command was declined.".into(), true);
            }
            let mut out = text_of(item, "aggregatedOutput").to_owned();
            let code = item["exitCode"].as_i64().filter(|c| *c != 0);
            if let Some(code) = code {
                let gap = if out.is_empty() || out.ends_with('\n') { "" } else { "\n" };
                out += &format!("{gap}(exit code {code})");
            }
            (out, failed || code.is_some())
        }
        "fileChange" => match status {
            "declined" => ("The change was declined.".into(), true),
            "failed" => ("The change couldn't be applied.".into(), true),
            _ => ("Applied.".into(), false),
        },
        "mcpToolCall" => {
            if let Some(why) = item["error"]["message"].as_str() {
                return (why.to_owned(), true);
            }
            let part = |c: &Value| c["text"].as_str().map_or_else(|| format!("[{}]", c["type"].as_str().unwrap_or("content")), str::to_owned);
            (list(&item["result"]["content"]).iter().map(part).collect::<Vec<_>>().join("\n"), failed)
        }
        "dynamicToolCall" => {
            let parts: Vec<&str> = list(&item["contentItems"]).iter().filter_map(|c| c["text"].as_str()).collect();
            (parts.join("\n"), item["success"] == false || failed)
        }
        "webSearch" => (item["results"].as_array().map(|r| format!("{} results", r.len())).unwrap_or_default(), false),
        "collabAgentToolCall" => (serde_json::to_string_pretty(&item["agentsStates"]).unwrap_or_default(), failed),
        _ => (String::new(), failed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_shown_without_its_shell() {
        let shown = [
            (r#"/bin/zsh -lc "echo \"a\" \$HOME""#, r#"echo "a" $HOME"#),
            ("bash -lc 'git status'", "git status"),
            ("/bin/sh -c ls", "ls"),
            ("bash -lc git status", "bash -lc git status"),
            ("bash -lc 'open", "bash -lc 'open"),
            ("python -c 'print(1)'", "python -c 'print(1)'"),
            ("ls -la", "ls -la"),
        ];
        for (cmd, want) in shown {
            assert_eq!(display_command(cmd), want);
        }
    }

    #[test]
    fn items_are_tool_calls() {
        let mcp = json!({"type": "mcpToolCall", "server": "my server", "tool": "find", "arguments": {"q": 1}});
        assert_eq!(tool_use(&mcp), Some(("mcp__my_server__find".into(), json!({"q": 1}))));
        assert_eq!(tool_use(&json!({"type": "dynamicToolCall", "namespace": "", "tool": "Read"})).unwrap().0, "Read");
        assert_eq!(tool_use(&json!({"type": "webSearch", "action": {"url": "https://a.b"}})).unwrap().0, "WebFetch");
        assert_eq!(tool_use(&json!({"type": "collabAgentToolCall", "tool": "spawnAgent", "status": "completed"})), None);
        assert_eq!(tool_use(&json!({"type": "agentMessage"})), None);
    }

    #[test]
    fn what_came_of_an_item() {
        let run = |exit: i64, out: &str| tool_output(&json!({"type": "commandExecution", "exitCode": exit, "aggregatedOutput": out}));
        assert_eq!(run(0, "ok"), ("ok".into(), false));
        assert_eq!(run(2, "no"), ("no\n(exit code 2)".into(), true));
        assert_eq!(tool_output(&json!({"type": "fileChange", "status": "declined"})), ("The change was declined.".into(), true));
        let mcp = json!({"type": "mcpToolCall", "result": {"content": [{"type": "text", "text": "a"}, {"type": "image"}]}});
        assert_eq!(tool_output(&mcp), ("a\n[image]".into(), false));
        assert_eq!(tool_output(&json!({"type": "collabAgentToolCall", "agentsStates": {}})).0, "{}");
    }
}

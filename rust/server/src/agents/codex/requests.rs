//! What Codex (and an ACP agent, in Codex's words) asks the board while it works, and the answers.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::items::{display_command, file_changes, list, text_of};
use crate::agents::access::{BOARD_SERVER, BOARD_SERVERS, tool_prefix};
use crate::agents::claude::requests::CODEX_QUESTIONS;
use crate::mcp;

const NOT_FOUND: i64 = -32601;
const DESCRIPTION_MAX: usize = 1024;

pub fn is_board_server(name: &str) -> bool {
    BOARD_SERVERS.contains(&name)
}
/// The name the board knows a request by.
pub fn request_id(id: &Value) -> String {
    format!("codex:{id}")
}

/// What becomes of a request.
#[derive(Clone, Debug, PartialEq)]
pub enum Class {
    /// The user, or a rule of theirs, says whether the agent may.
    Prompt { tool: String, input: Value, tool_use_id: Option<String>, ask: Value },
    /// A call of one of the board's own tools.
    Tool { tool: String, args: Value },
    /// It is answered at once: with a `result` or an `error`.
    Answer(Value),
}

fn answer(result: Value) -> Class {
    Class::Answer(json!({"result": result}))
}

fn elicitation(p: &Value, prompt: impl Fn(&str, Value) -> Class) -> Class {
    static TOOL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"tool "([^"]*)""#).expect("a pattern"));
    let server = p["serverName"].as_str().unwrap_or("mcp");
    let message = text_of(p, "message");
    let tool = TOOL.captures(message).map_or("elicitation", |m| m.get(1).map_or("", |m| m.as_str()));
    let params = &p["_meta"]["tool_params"];
    let cmd = text_of(params, "command").trim();
    if p["mode"] == "url" || p["requestedSchema"]["properties"].as_object().is_some_and(|f| !f.is_empty()) {
        return answer(json!({"action": "decline"}));
    }
    if is_board_server(server) {
        if tool != "wait" || (cmd.is_empty() && params.is_object()) {
            return answer(json!({"action": "accept", "content": {}}));
        }
        if cmd.is_empty() {
            return prompt(&format!("{}__wait", tool_prefix(server)), json!({"message": message}));
        }
        let why = params["reason"].as_str().map(|r| format!(": {r}")).unwrap_or_default();
        return prompt("Bash", json!({"command": cmd, "description": format!("Run while waiting{why}")}));
    }
    let input = if params.is_object() { json!({"message": message, "arguments": params}) } else { json!({"message": message}) };
    prompt(&format!("{}__{tool}", tool_prefix(server)), input)
}

/// An ACP tool's kind as the tool the board knows it as.
pub fn acp_tool(tool: &str) -> String {
    let kind = tool.strip_prefix("mcp__acp__").unwrap_or(tool);
    let known = match kind {
        "" => "tool",
        "read" => "Read",
        "edit" | "delete" | "move" => "Edit",
        "search" => "Grep",
        "fetch" => "WebFetch",
        "execute" => "Bash",
        "think" => "Think",
        "invoke_subagent" => "Agent",
        "update_steps" => "TodoWrite",
        _ => tool,
    };
    known.to_owned()
}

fn acp(p: &Value, prompt: impl Fn(&str, Value) -> Class) -> Class {
    let of_board = p["server"].as_str().is_some_and(is_board_server) && p["server_tool"].as_str().is_some_and(mcp::is_board_tool);
    if of_board && p["server_named"] == true {
        return answer(json!({"decision": "accept"}));
    }
    let tool = acp_tool(text_of(p, "tool"));
    let title = p["title"].as_str();
    let mut input = match &p["input"] {
        Value::Object(given) => given.clone(),
        Value::Null => Map::new(),
        other => Map::from_iter([("input".to_owned(), other.clone())]),
    };
    if tool == "Bash" && !input.get("command").is_some_and(Value::is_string) {
        input.insert("command".into(), json!(title.unwrap_or_default()));
    }
    if let Some(title) = title.filter(|t| !t.is_empty()) {
        input.entry("description").or_insert_with(|| json!(title));
    }
    prompt(&tool, input.into())
}

fn questions(p: &Value) -> Value {
    let one = |q: &Value| {
        json!({
            "id": q["id"], "header": q["header"], "question": q["question"], "multiSelect": false, "options": list(&q["options"]),
            "isOther": q["isOther"], "isSecret": q["isSecret"],
        })
    };
    list(&p["questions"]).iter().map(one).collect()
}

/// Reads a request: its line, with the `item` the adapter adds to one about an item.
pub fn classify(line: &Value) -> Class {
    let p = &line["params"];
    let method = text_of(line, "method");
    let prompt = |tool: &str, input: Value| Class::Prompt {
        tool: tool.to_owned(),
        input,
        tool_use_id: p["itemId"].as_str().map(str::to_owned),
        ask: json!({"id": line["id"], "method": method}),
    };
    let with = |mut input: Value, more: [(&str, &str); 2]| {
        for (from, to) in more {
            if let Some(said) = p[from].as_str().filter(|_| !from.is_empty()) {
                input[to] = json!(said);
            }
        }
        input
    };
    match method {
        "item/commandExecution/requestApproval" => {
            let input = json!({"command": display_command(text_of(p, "command")), "cwd": p["cwd"]});
            prompt("Bash", with(input, [("reason", "description"), ("", "")]))
        }
        "item/fileChange/requestApproval" => {
            prompt("ApplyPatch", with(json!({"changes": file_changes(&line["item"])}), [("reason", "reason"), ("grantRoot", "grant_root")]))
        }
        "item/permissions/requestApproval" => {
            let mut asked = prompt("Permissions", json!({"permissions": p["permissions"], "reason": p["reason"], "cwd": p["cwd"]}));
            if let Class::Prompt { ask, .. } = &mut asked {
                ask["permissions"] = p["permissions"].clone();
            }
            asked
        }
        "mcpServer/elicitation/request" => elicitation(p, prompt),
        "item/tool/requestUserInput" => prompt(CODEX_QUESTIONS, json!({"questions": questions(p)})),
        "acp/requestPermission" => acp(p, prompt),
        "item/tool/call" => {
            let tool = text_of(p, "tool");
            match p["namespace"].as_str() {
                Some(ns) if is_board_server(ns) => Class::Tool { tool: tool.to_owned(), args: p["arguments"].clone() },
                ns => {
                    let of = ns.map(|n| format!("{n}.")).unwrap_or_default();
                    answer(json!({"contentItems": [{"type": "inputText", "text": format!("There's no tool {of}{tool}.")}], "success": false}))
                }
            }
        }
        _ => Class::Answer(json!({"error": {"code": NOT_FOUND, "message": format!("Method not supported by Huntaway: {method}")}})),
    }
}

/// A decision of the board's, as the request it answers takes it.
pub fn prompt_answer(ask: &Value, decision: &Value) -> Value {
    let ok = decision["behavior"] == "allow";
    match text_of(ask, "method") {
        "item/permissions/requestApproval" => {
            let given = if ok && !ask["permissions"].is_null() { ask["permissions"].clone() } else { json!({}) };
            json!({"permissions": given, "scope": "turn"})
        }
        "mcpServer/elicitation/request" => json!({"action": if ok { "accept" } else { "decline" }, "content": if ok { json!({}) } else { Value::Null }}),
        "item/tool/requestUserInput" => {
            let answers = &decision["updatedInput"]["answers"];
            json!({"answers": if ok && answers.is_object() { answers.clone() } else { json!({}) }})
        }
        _ => json!({"decision": if ok { "accept" } else { "decline" }}),
    }
}
/// The line that answers a request, with its `result` or `error`.
pub fn response(id: &Value, answer: &Value) -> String {
    let mut out = json!({"type": "codex_response", "id": id});
    for (k, v) in answer.as_object().into_iter().flatten() {
        out[k] = v.clone();
    }
    out.to_string()
}

/// The board's tools as Codex takes a thread's own.
pub fn board_tools(manifest: &Value) -> Value {
    let tool = |t: &Value| {
        let name = t["name"].as_str().filter(|n| *n != "permission_prompt")?;
        let schema = if t["inputSchema"].is_null() { json!({"type": "object"}) } else { t["inputSchema"].clone() };
        Some(json!({"type": "function", "name": name, "description": text_of(t, "description"), "inputSchema": schema}))
    };
    let tools: Vec<Value> = list(&manifest["toolsListResult"]["tools"]).iter().filter_map(tool).collect();
    let about = fitted(text_of(&manifest["initializeResult"], "instructions"), DESCRIPTION_MAX);
    json!({"type": "namespace", "name": BOARD_SERVER, "description": about, "tools": tools})
}

/// A text's start of at most `max` characters: whole sentences, when there are any.
fn fitted(text: &str, max: usize) -> &str {
    static END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.!?](\s+)\p{Lu}").expect("a pattern"));
    let at = |n: usize| text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
    if at(max) == text.len() {
        return text;
    }
    let start = &text[..at(max + 1)];
    let ends = END.captures_iter(start).filter_map(|m| m.get(1)).map(|gap| gap.start()).last();
    ends.map_or(&text[..at(max)], |end| &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(method: &str, params: &Value) -> Class {
        classify(&json!({"id": 7, "method": method, "params": params}))
    }
    fn prompted(class: Class) -> (String, Value) {
        match class {
            Class::Prompt { tool, input, .. } => (tool, input),
            other => panic!("not a prompt: {other:?}"),
        }
    }

    #[test]
    fn approvals_are_prompts() {
        let ask = asked("item/commandExecution/requestApproval", &json!({"itemId": "i1", "command": "bash -lc 'rm x'", "cwd": "/r", "reason": "why"}));
        let Class::Prompt { tool, input, tool_use_id, ask } = ask else { panic!() };
        assert_eq!((tool.as_str(), input), ("Bash", json!({"command": "rm x", "cwd": "/r", "description": "why"})));
        assert_eq!((tool_use_id.as_deref(), ask), (Some("i1"), json!({"id": 7, "method": "item/commandExecution/requestApproval"})));
        let line = json!({"id": 1, "method": "item/fileChange/requestApproval", "params": {"grantRoot": "/x"}, "item": {"changes": [{"path": "a", "kind": {"type": "add"}}]}});
        let (tool, input) = prompted(classify(&line));
        assert_eq!((tool.as_str(), &input["grant_root"], &input["changes"][0]["kind"]), ("ApplyPatch", &json!("/x"), &json!("add")));
        assert_eq!(asked("nope", &json!({})), Class::Answer(json!({"error": {"code": -32601, "message": "Method not supported by Huntaway: nope"}})));
    }

    #[test]
    fn the_boards_own_tools_are_allowed_but_for_a_command_to_wait_for() {
        let of = |server: &str, params: Value| {
            asked("mcpServer/elicitation/request", &json!({"serverName": server, "message": "Allow tool \"wait\"?", "_meta": {"tool_params": params}}))
        };
        assert_eq!(of("huntaway", json!({"reason": "x"})), answer(json!({"action": "accept", "content": {}})));
        let waits = prompted(of("huntaway", json!({"command": " make ", "reason": "the build"})));
        assert_eq!(waits, ("Bash".into(), json!({"command": "make", "description": "Run while waiting: the build"})));
        assert_eq!(prompted(of("huntaway", Value::Null)).0, "mcp__huntaway__wait");
        assert_eq!(prompted(of("other", json!({}))).0, "mcp__other__wait");
        assert_eq!(asked("mcpServer/elicitation/request", &json!({"mode": "url"})), answer(json!({"action": "decline"})));
    }

    #[test]
    fn calls_of_the_boards_tools() {
        let call = |ns: Value| asked("item/tool/call", &json!({"namespace": ns, "tool": "get_task", "arguments": {"task_id": "A-1"}}));
        assert_eq!(call(json!("huntaway")), Class::Tool { tool: "get_task".into(), args: json!({"task_id": "A-1"}) });
        let Class::Answer(no) = call(json!("x")) else { panic!() };
        assert_eq!(no["result"]["contentItems"][0]["text"], "There's no tool x.get_task.");
    }

    #[test]
    fn an_acp_agents_tools_have_the_boards_names() {
        let ask = |p: Value| asked("acp/requestPermission", &p);
        assert_eq!(
            prompted(ask(json!({"tool": "mcp__acp__execute", "title": "Run it", "input": {}}))),
            ("Bash".into(), json!({"command": "Run it", "description": "Run it"}))
        );
        let own = json!({"tool": "mcp__huntaway__get_task", "server": "huntaway", "server_tool": "get_task", "server_named": true});
        assert_eq!(ask(own.clone()), answer(json!({"decision": "accept"})));
        let mut guessed = own;
        guessed["server_named"] = json!(false);
        assert_eq!(prompted(ask(guessed)).0, "mcp__huntaway__get_task");
    }

    #[test]
    fn answers_are_in_the_requests_own_words() {
        let ask = |method: &str| json!({"id": 1, "method": method, "permissions": {"net": true}});
        let (yes, no) = (json!({"behavior": "allow", "updatedInput": {"answers": {"q": {"answers": ["a"]}}}}), json!({"behavior": "deny"}));
        assert_eq!(prompt_answer(&ask("item/permissions/requestApproval"), &yes), json!({"permissions": {"net": true}, "scope": "turn"}));
        assert_eq!(prompt_answer(&ask("item/permissions/requestApproval"), &no), json!({"permissions": {}, "scope": "turn"}));
        assert_eq!(prompt_answer(&ask("item/tool/requestUserInput"), &yes), json!({"answers": {"q": {"answers": ["a"]}}}));
        assert_eq!(prompt_answer(&ask("x"), &no), json!({"decision": "decline"}));
        assert_eq!(response(&json!("a"), &json!({"result": 1})), r#"{"type":"codex_response","id":"a","result":1}"#);
        assert_eq!((request_id(&json!(3)), request_id(&json!("x"))), ("codex:3".into(), "codex:\"x\"".into()));
    }

    #[test]
    fn a_description_is_cut_after_a_sentence() {
        assert_eq!(fitted("Short.", 20), "Short.");
        assert_eq!(fitted("One is e.g. this. Two is that. Three", 32), "One is e.g. this. Two is that.");
        assert_eq!(fitted("no sentence at all here", 5), "no se");
        assert_eq!(fitted("One. Two", 5), "One.");
    }
}

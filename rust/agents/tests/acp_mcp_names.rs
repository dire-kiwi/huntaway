//! The ACP adapter splits Antigravity 1.5.25's `mcp_<server>_<tool>` names against the servers of its `acp.json`
//! (HE-147): a stand-in agent (a shell script) asks to call two MCP tools, and the requests on the output name the
//! server, and say the agent did only for one of the run's own. And 1.5.26's `call_mcp_tool` (HE-156), with what the
//! board makes of each request: answered at once, or asked of the user.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_agents::acp::acp_run;
use huntaway_agents::acp::map::{AcpState, ask_permission, initial_state, start_turn, update};
use huntaway_agents::acp::protocol::{decode_permission, session_update};
use huntaway_agents::acp::run::AdapterIo;
use huntaway_agents::codex::requests::{Classified, CodexRequest, classify};
use serde_json::{Value, json};

const AGENT: &str = r#"#!/bin/sh
ask() {
  echo '{"jsonrpc":"2.0","id":'$1',"method":"session/request_permission","params":{"sessionId":"s","toolCall":{"toolCallId":"c'$1'","name":"'$2'","title":"Run '$2'","kind":"other","rawInput":{"q":"x"}},"options":[{"optionId":"yes","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]}}'
}
while read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) echo '{"jsonrpc":"2.0","id":'$id',"result":{"protocolVersion":1,"agentCapabilities":{"mcpCapabilities":{"http":true}}}}' ;;
    *'"method":"session/new"'*) echo '{"jsonrpc":"2.0","id":'$id',"result":{"sessionId":"s"}}' ;;
    *'"method":"session/prompt"'*) prompt=$id; ask 901 mcp_docs_admin_list_all ;;
    *'"id":901'*) ask 902 mcp_global_lookup ;;
    *'"id":902'*) echo '{"jsonrpc":"2.0","id":'$prompt',"result":{"stopReason":"end_turn"}}' ;;
    *'"id":'*) echo '{"jsonrpc":"2.0","id":'$id',"result":{}}' ;;
  esac
done
"#;

#[tokio::test]
async fn the_adapter_names_the_server_of_a_call_from_its_runs_servers() {
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("agy");
    huntaway_platform::proc::write_executable(&agent, AGENT).unwrap();
    let http = |name: &str| json!({"type": "http", "name": name, "url": "http://x", "headers": []});
    let spec = json!({
        "cwd": dir.path(), "program": agent, "args": [], "session_id": null, "model": null, "effort": null,
        "mode": "default", "system_prompt": "", "input": true, "requests_on_output": true,
        "mcp_servers": [http("docs"), http("docs-admin")],
        "approved_mcp": {},
    });
    let file = dir.path().join("acp.json");
    std::fs::write(&file, spec.to_string()).unwrap();
    let (mut tx, rx) = tokio::io::duplex(1 << 16);
    let (lines, mut out) = tokio::sync::mpsc::unbounded_channel::<String>();
    let said = Arc::new(Mutex::new(String::new()));
    let warned = said.clone();
    let io = AdapterIo {
        stdin: Box::new(rx),
        write_line: Arc::new(move |l: &str| {
            let _ = lines.send(l.to_owned());
        }),
        warn: Arc::new(move |l: &str| warned.lock().unwrap().push_str(l)),
        version: "0.0.0-test".into(),
        exe: None,
        cancel_grace: Duration::from_secs(10),
        agent_env: vec![],
    };
    use tokio::io::AsyncWriteExt;
    let user =
        json!({"type": "user", "uuid": "u1", "message": {"role": "user", "content": "Look"}});
    tx.write_all(format!("{user}\n").as_bytes()).await.unwrap();
    let mut input = Some(tx);
    let args = [file.display().to_string()];
    let run = tokio::spawn(async move { acp_run(&args, io).await });
    let mut asked = vec![];
    while let Some(line) = out.recv().await {
        let v: Value = serde_json::from_str(&line).unwrap();
        if v["method"] == "acp/requestPermission" {
            let p = &v["params"];
            asked.push(json!([
                p["tool"],
                p["server"],
                p["server_tool"],
                p["server_named"]
            ]));
            let answer =
                json!({"type": "codex_response", "id": v["id"], "result": {"decision": "accept"}});
            let w = input.as_mut().unwrap();
            w.write_all(format!("{answer}\n").as_bytes()).await.unwrap();
        } else if v["method"] == "turn/completed" {
            input = None;
        }
    }
    assert_eq!(run.await.unwrap(), 0, "{}", said.lock().unwrap());
    assert_eq!(
        asked,
        [
            json!(["mcp__docs-admin__list_all", "docs-admin", "list_all", true]),
            json!(["mcp__global__lookup", "global", "lookup", false]),
        ]
    );
}

/// An MCP call as `agy acp` 1.5.26 sends it.
fn mcp_tool_call(id: &str, server: &str, tool: &str, arguments: Value) -> Value {
    json!({
        "toolCallId": id, "name": "call_mcp_tool", "kind": "execute", "title": format!("MCP Tool {tool}"),
        "rawInput": {"Arguments": arguments, "ServerName": server, "ToolName": tool},
    })
}

fn with(mut call: Value, fields: Value) -> Value {
    let fields = fields.as_object().unwrap().clone();
    call.as_object_mut().unwrap().extend(fields);
    call
}

/// map.test.ts: "Antigravity 1.5.26's call_mcp_tool is the call of the server's tool it names, not a command (HE-156)".
#[test]
fn call_mcp_tool_is_the_call_of_the_servers_tool_it_names_not_a_command() {
    let mut state = initial_state("s", "sess-1", vec!["huntaway".into(), "gh".into()]);
    start_turn(&mut state);
    let acp = |state: &mut AcpState, kind: &str, call: &Value, fields: Value| {
        let u = with(with(call.clone(), json!({"sessionUpdate": kind})), fields);
        update(state, &session_update(&u).unwrap())
    };
    // The request a call makes, and what the board makes of it.
    let ask = |state: &mut AcpState, id: i64, call: &Value| {
        let options = json!([{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]);
        let req = decode_permission(&json!({"toolCall": call, "options": options})).unwrap();
        let (lines, _) = ask_permission(state, json!(id), &req);
        let q = lines.last().unwrap();
        let p = &q["params"];
        let verdict = match classify(&CodexRequest {
            id: q["id"].clone(),
            method: q["method"].as_str().unwrap().into(),
            params: p.clone(),
            item: q.get("item").cloned(),
        }) {
            Classified::Answer(_) => "Answer",
            Classified::Prompt { .. } => "Prompt",
            Classified::Tool { .. } => "Tool",
        };
        let (method, named) = (&q["method"], &p["server_named"]);
        json!([
            method,
            p["server"],
            p["server_tool"],
            named,
            p["input"],
            verdict
        ])
    };
    let mcp = "acp/requestPermission";
    let args = json!({"task_id": "TES-1", "title": "Renamed"});
    let rename = mcp_tool_call("u1", "huntaway", "update_task", args.clone());
    acp(
        &mut state,
        "tool_call",
        &rename,
        json!({"status": "in_progress"}),
    );
    assert_eq!(
        ask(
            &mut state,
            1,
            &with(rename.clone(), json!({"status": "pending"}))
        ),
        json!([mcp, "huntaway", "update_task", true, args, "Answer"])
    );
    let done = json!({"status": "completed", "rawOutput": "renamed"});
    let lines = acp(&mut state, "tool_call_update", &rename, done);
    let item = &lines.last().unwrap()["params"]["item"];
    assert_eq!(
        json!([
            item["type"],
            item["server"],
            item["tool"],
            item["arguments"],
            item["status"]
        ]),
        json!(["mcpToolCall", "huntaway", "update_task", args, "completed"])
    );
    assert_eq!(
        ask(
            &mut state,
            2,
            &mcp_tool_call("g1", "gh", "pr_merge", json!({"pr": "42"}))
        ),
        json!([mcp, "gh", "pr_merge", true, {"pr": "42"}, "Prompt"])
    );
    // A server that isn't one of the session's (a user's global one), and arguments that aren't an object, are asked
    // about.
    assert_eq!(
        ask(
            &mut state,
            3,
            &mcp_tool_call("o1", "global", "lookup", json!("x"))
        ),
        json!([mcp, "global", "lookup", false, {"input": "x"}, "Prompt"])
    );
    // One that doesn't say its tool yet isn't shown until it does; asked about before that, it's nobody's.
    let bare = |id: &str| json!({"toolCallId": id, "name": "call_mcp_tool", "kind": "execute", "title": "MCP Tool"});
    let pending = json!({"status": "pending"});
    assert!(acp(&mut state, "tool_call", &bare("l1"), pending).is_empty());
    let said = mcp_tool_call("l1", "huntaway", "get_task", json!({}));
    let lines = acp(
        &mut state,
        "tool_call_update",
        &said,
        json!({"status": "in_progress"}),
    );
    let item = &lines.last().unwrap()["params"]["item"];
    assert_eq!(
        json!([item["server"], item["tool"]]),
        json!(["huntaway", "get_task"])
    );
    assert_eq!(
        ask(&mut state, 4, &bare("n1")),
        json!([mcp, null, null, false, {}, "Prompt"])
    );
    // Only the call's name says so: a command's title or input doesn't.
    let command = with(
        mcp_tool_call("c1", "huntaway", "get_task", json!({})),
        json!({"name": "run_command", "title": "call_mcp_tool"}),
    );
    assert_eq!(
        ask(&mut state, 5, &command),
        json!([
            "item/commandExecution/requestApproval",
            null,
            null,
            null,
            null,
            "Prompt"
        ])
    );
    // A global server with one of the board's tools isn't the board.
    assert_eq!(
        ask(
            &mut state,
            6,
            &mcp_tool_call("x1", "Huntaway", "get_task", json!({}))
        ),
        json!([mcp, "Huntaway", "get_task", false, {}, "Prompt"])
    );
}

//! The ACP adapter splits Antigravity 1.5.25's `mcp_<server>_<tool>` names against the servers of its `acp.json`
//! (HE-147): a stand-in agent (a shell script) asks to call two MCP tools, and the requests on the output name the
//! server, and say the agent did only for one of the run's own.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_agents::acp::acp_run;
use huntaway_agents::acp::run::AdapterIo;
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

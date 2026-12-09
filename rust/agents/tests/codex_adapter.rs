//! The adapter (`huntaway-rs codex-run`, codex::adapter) against a fake `codex app-server` (apps/server/src/agents/
//! codex/adapter/adapter.test.ts's cases): the board's tools go to a new thread as dynamic tools, the app-server's
//! requests go to the run's output and their answers come back on its input, and with no input (a compaction) they're
//! declined; against packages/testing's fake-codex, a message during a turn is steered into it and one between turns
//! starts the next. The adapter runs in the test's process, with its stdin, stdout and stderr given. The fakes are
//! rust/testing's (`fake-app-server`, the old test's fake ported, and `fake-codex`) with `HUNTAWAY_FAKES=rust` or no
//! node, else the Node ones; skipped, saying so, without either (`cargo build -p huntaway-testing` builds the Rust ones).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use huntaway_agents::codex::adapter::{AdapterError, AdapterIo, run_adapter};
use huntaway_agents::codex::items::BOARD_TOOLS_METHOD;
use huntaway_agents::codex::requests::board_tools;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// The old test's fake app-server: it records what it's sent, starts a thread, and for each turn asks for approval of
/// a command (request 10) and a dynamic tool call (request 11), then a third (request 12) it stops waiting for at once,
/// and ends the turn with an agent message saying what it was answered.
const FAKE: &str = r#"
const fs = require("node:fs");
const rl = require("node:readline").createInterface({ input: process.stdin });
const log = (m) => fs.appendFileSync(process.env.FAKE_LOG, JSON.stringify(m) + "\n");
const send = (...ms) => process.stdout.write(ms.map((m) => JSON.stringify(m) + "\n").join(""));
const answers = {};
let turn = 0;
const t = { threadId: "th1" };
rl.on("line", (line) => {
  const m = JSON.parse(line);
  log(m);
  if (m.method === "initialize") return send({ id: m.id, result: {} });
  if (m.method === "thread/start" && m.params.dynamicTools && process.env.FAKE_NO_DYNAMIC_TOOLS)
    return send({ id: m.id, error: { code: -32600, message: "thread/start.dynamicTools requires experimentalApi capability" } });
  if (m.method === "thread/start") return send({ id: m.id, result: { thread: { id: "th1" }, model: "gpt-x" } });
  if (m.method === "thread/compact/start") {
    send({ id: m.id, result: {} });
    send({ id: 20, method: "item/commandExecution/requestApproval", params: { ...t, itemId: "c0", command: "ls" } });
    return;
  }
  if (m.method === "turn/start") {
    turn++;
    send({ id: m.id, result: { turn: { id: "turn" + turn } } });
    send({ method: "turn/started", params: { ...t, turn: { id: "turn" + turn } } });
    send({ method: "item/started", params: { ...t, item: { type: "commandExecution", id: "c1", command: "make" } } });
    send({ id: 10, method: "item/commandExecution/requestApproval", params: { ...t, itemId: "c1", command: "make" } });
    send({ id: 11, method: "item/tool/call", params: { ...t, callId: "d1", namespace: "huntaway", tool: "get_task", arguments: {} } });
    send({ id: 12, method: "item/tool/requestUserInput", params: { ...t, itemId: "q1", questions: [] } }, { method: "serverRequest/resolved", params: { ...t, requestId: 12 } });
    return;
  }
  if (m.method === undefined && "id" in m) {
    answers[m.id] = m.result ?? m.error;
    if (m.id === 20) {
      send({ method: "thread/compacted", params: t });
      return;
    }
    if (answers[10] && answers[11]) {
      send({ method: "serverRequest/resolved", params: { ...t, requestId: 10 } });
      send({ method: "item/completed", params: { ...t, item: { type: "agentMessage", id: "m1", text: JSON.stringify(answers) } } });
      send({ method: "turn/completed", params: { ...t, turn: { id: "turn" + turn, status: "completed" } } });
    }
  }
});
"#;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Whether the fakes are there: rust/testing's (`HUNTAWAY_FAKES=rust`, or no node; `cargo build -p huntaway-testing`),
/// else packages/testing's, which need node. Skipped, saying so, without them.
fn has_fakes() -> bool {
    let ok = if huntaway_testing::rust_fakes() {
        huntaway_testing::bin("fake-codex").is_some()
            && huntaway_testing::bin("fake-app-server").is_some()
    } else {
        Command::new("node")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !ok {
        eprintln!("skipped: no fakes (node, or cargo build -p huntaway-testing)");
    }
    ok
}

fn tools() -> Value {
    board_tools(&json!({
        "initializeResult": { "instructions": "The board." },
        "toolsListResult": { "tools": [{ "name": "get_task", "description": "A task.", "inputSchema": { "type": "object" } }] },
    }))
}

fn board_server() -> Value {
    json!({ "type": "http", "url": "http://127.0.0.1:1/mcp/run/huntaway", "headers": { "Authorization": "Bearer x" } })
}

/// A spec as `defaultSpec(base…, fields…)` makes it.
fn spec(dir: &Path, fields: Value) -> Value {
    let mut s = json!({
        "cwd": dir.display().to_string(), "thread_id": null, "model": null, "effort": null,
        "approval_policy": "untrusted", "approvals_reviewer": "user", "sandbox": "workspace-write",
        "plan": false, "compact": false, "developer_instructions": "", "input": false, "writable_roots": [],
        "filesystem": {}, "skills_dir": null, "approved_mcp_servers": [], "disabled_mcp_tools": {},
        "review_waits": false, "requests_on_output": false, "board_tools": null,
    });
    for (k, v) in fields.as_object().unwrap() {
        s[k] = v.clone();
    }
    s
}

struct Ran {
    out: Vec<Value>,
    sent: Vec<Value>,
    result: Result<(), AdapterError>,
}

/// What a line of output makes the test write on the adapter's input (Some), or end it (`end`).
type OnLine<'a> = dyn FnMut(&Value, &mut Vec<Value>, &mut bool) + Send + 'a;

/// Runs the adapter as a run does until it's done: its output, what the app-server was sent, how it ended.
async fn drive(
    fields: Value,
    program: impl FnOnce(&Path) -> String,
    stdin: String,
    mut on_line: Box<OnLine<'_>>,
) -> Ran {
    let dir = tempfile::tempdir().unwrap();
    let spec = spec(dir.path(), fields);
    let input = spec["input"] == true;
    std::fs::write(dir.path().join("codex.json"), spec.to_string()).unwrap();
    std::fs::write(
        dir.path().join("mcp.json"),
        json!({ "mcpServers": { "huntaway": board_server() } }).to_string(),
    )
    .unwrap();
    let log = dir.path().join("sent.jsonl");
    std::fs::write(&log, "").unwrap();
    let program = program(dir.path());
    let (mut writer, reader) = tokio::io::duplex(1 << 16);
    let (lines_tx, mut lines) = mpsc::unbounded_channel::<String>();
    let io = AdapterIo {
        stdin: Box::new(BufReader::new(reader)),
        write_line: Arc::new(move |l: &str| {
            let _ = lines_tx.send(l.to_owned());
        }),
        warn: Arc::new(|l: &str| eprintln!("{l}")),
        program,
        home: "/home/nobody".into(),
        version: "0.0.0".into(),
        inherit_stderr: true,
    };
    writer.write_all(stdin.as_bytes()).await.unwrap();
    let mut writer = input.then_some(writer);
    let path = dir.path().join("codex.json").display().to_string();
    let adapter = tokio::spawn(async move { run_adapter(&path, io).await });
    let mut out = vec![];
    while let Some(line) = lines.recv().await {
        let v: Value = serde_json::from_str(&line).unwrap();
        let mut writes = vec![];
        let mut end = false;
        on_line(&v, &mut writes, &mut end);
        out.push(v);
        if let Some(w) = writer.as_mut() {
            for l in writes {
                w.write_all(format!("{l}\n").as_bytes()).await.unwrap();
            }
        }
        if end {
            writer = None;
        }
    }
    let result = adapter.await.unwrap();
    let sent = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|m| m.get("start").is_none())
        .collect();
    Ran { out, sent, result }
}

fn prompt(content: &str) -> String {
    format!(
        "{}\n",
        json!({ "type": "user", "uuid": "u1", "message": { "role": "user", "content": content } })
    )
}

fn is_request(v: &Value) -> bool {
    v.get("id").is_some() && v.get("method").is_some()
}

fn by_method<'a>(list: &'a [Value], method: Option<&str>) -> Vec<&'a Value> {
    list.iter()
        .filter(|v| v.get("method").and_then(Value::as_str) == method)
        .collect()
}

fn reply_of(out: &[Value]) -> Value {
    out.iter()
        .rev()
        .find(|v| v["method"] == "item/completed" && v["params"]["item"]["type"] == "agentMessage")
        .map(|v| v["params"]["item"]["text"].clone())
        .unwrap_or(Value::Null)
}

/// `program` with `var` (its log) set to the run folder's `sent.jsonl`, by a wrapper script in the folder.
fn with_log(program: String, var: &'static str) -> impl FnOnce(&Path) -> String {
    move |dir: &Path| {
        let wrapper = dir.join("app-server.sh");
        let log = dir.join("sent.jsonl");
        huntaway_platform::proc::write_executable(
            &wrapper,
            format!(
                "#!/bin/sh\n{var}='{}' exec '{program}' \"$@\"\n",
                log.display()
            ),
        )
        .unwrap();
        wrapper.display().to_string()
    }
}

/// The old test's fake, answering each request on the output with `answer` (with input) until the turn's end;
/// `no_dynamic_tools`: a Codex that won't take them.
async fn old_fake(fields: Value, answer: fn(&Value) -> Value, no_dynamic_tools: bool) -> Ran {
    let input = fields["input"] == true;
    let make = move |dir: &Path| {
        // rust/testing's port of it, else the old test's own for node.
        let program = match huntaway_testing::rust_fakes() {
            true => format!(
                "'{}'",
                huntaway_testing::bin("fake-app-server").unwrap().display()
            ),
            false => {
                let f = dir.join("fake-codex.cjs");
                std::fs::write(&f, FAKE).unwrap();
                format!("node '{}'", f.display())
            }
        };
        let wrapper = dir.join("app-server.sh");
        huntaway_platform::proc::write_executable(
            &wrapper,
            format!(
                "#!/bin/sh\nFAKE_LOG='{}' {} exec {program} \"$@\"\n",
                dir.join("sent.jsonl").display(),
                if no_dynamic_tools {
                    "FAKE_NO_DYNAMIC_TOOLS=1"
                } else {
                    ""
                },
            ),
        )
        .unwrap();
        wrapper.display().to_string()
    };
    drive(
        fields,
        make,
        if input { prompt("Go") } else { "Go".into() },
        Box::new(move |v, writes, end| {
            if !input {
                return;
            }
            if is_request(v) {
                let mut a = json!({ "type": "codex_response", "id": v["id"] });
                for (k, x) in answer(v).as_object().unwrap() {
                    a[k] = x.clone();
                }
                writes.push(a);
            }
            if v["method"] == "turn/completed" {
                *end = true;
            }
        }),
    )
    .await
}

fn accept(_: &Value) -> Value {
    json!({ "result": { "decision": "accept" } })
}

#[tokio::test]
async fn requests_go_to_the_output_and_their_answers_come_back_on_the_input() {
    if !has_fakes() {
        return;
    }
    let ran = old_fake(
        json!({ "input": true, "requests_on_output": true, "board_tools": tools() }),
        |req| {
            if req["method"] == "item/tool/call" {
                json!({ "result": { "contentItems": [{ "type": "inputText", "text": "task" }], "success": true } })
            } else {
                json!({ "result": { "decision": "accept" } })
            }
        },
        false,
    )
    .await;
    assert_eq!(ran.result, Ok(()));
    // The board's tools, on the new thread, and not its MCP server.
    let start = by_method(&ran.sent, Some("thread/start"))[0];
    assert_eq!(start["params"]["dynamicTools"], json!([tools()]));
    assert!(
        start["params"]["config"]["mcp_servers"]
            .get("huntaway")
            .is_none()
    );
    assert!(by_method(&ran.out, Some(BOARD_TOOLS_METHOD)).is_empty());
    // Each request on the output, an approval with the item it's about.
    let requests: Vec<&Value> = ran.out.iter().filter(|v| is_request(v)).collect();
    assert_eq!(
        requests.iter().map(|r| r["id"].clone()).collect::<Vec<_>>(),
        [json!(10), json!(11), json!(12)]
    );
    assert_eq!(
        requests[0]["item"],
        json!({ "type": "commandExecution", "id": "c1", "command": "make" })
    );
    // Their answers, passed on.
    let answers: Vec<Value> = by_method(&ran.sent, None)
        .into_iter()
        .filter(|m| [10, 11, 12].contains(&m["id"].as_i64().unwrap_or(0)))
        .map(|a| json!([a["id"], a["result"]]))
        .collect();
    assert_eq!(
        answers,
        [
            json!([10, { "decision": "accept" }]),
            json!([11, { "contentItems": [{ "type": "inputText", "text": "task" }], "success": true }]),
        ]
    );
    // What the app-server stopped waiting for is told only of one the board hadn't answered.
    assert_eq!(
        by_method(&ran.out, Some("serverRequest/resolved"))
            .iter()
            .map(|v| v["params"]["requestId"].clone())
            .collect::<Vec<_>>(),
        [json!(12)]
    );
    assert!(!by_method(&ran.out, Some("turn/completed")).is_empty());
    // The thread it started, and the model it runs on, for the board.
    assert_eq!(
        ran.out[0],
        json!({ "method": "thread/started", "params": { "thread": { "id": "th1" } } })
    );
    assert_eq!(
        by_method(&ran.out, Some("huntaway/model")),
        [&json!({ "method": "huntaway/model", "params": { "threadId": "th1", "model": "gpt-x" } })]
    );
}

#[tokio::test]
async fn a_resumed_thread_gets_no_dynamic_tools() {
    if !has_fakes() {
        return;
    }
    let ran = old_fake(
        json!({ "input": true, "requests_on_output": true, "board_tools": null }),
        accept,
        false,
    )
    .await;
    let start = by_method(&ran.sent, Some("thread/start"))[0];
    assert!(start["params"].get("dynamicTools").is_none());
    // The board's MCP server instead.
    assert!(
        start["params"]["config"]["mcp_servers"]
            .get("huntaway")
            .is_some()
    );
}

#[tokio::test]
async fn a_codex_that_wont_take_dynamic_tools_gets_the_boards_mcp_server_and_says_so() {
    if !has_fakes() {
        return;
    }
    let ran = old_fake(
        json!({ "input": true, "requests_on_output": true, "board_tools": tools() }),
        accept,
        true,
    )
    .await;
    let starts = by_method(&ran.sent, Some("thread/start"));
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0]["params"]["dynamicTools"], json!([tools()]));
    assert!(
        starts[0]["params"]["config"]["mcp_servers"]
            .get("huntaway")
            .is_none()
    );
    // Started again without them, with the board's server.
    assert!(starts[1]["params"].get("dynamicTools").is_none());
    assert_eq!(
        starts[1]["params"]["config"]["mcp_servers"]["huntaway"]["url"],
        board_server()["url"]
    );
    // It says so: a warning, and the notification the server records it from.
    let warning = by_method(&ran.out, Some("warning"))[0]["params"]["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        warning.contains("doesn't take the board's tools as dynamic tools")
            && warning.contains("on the board's MCP server instead"),
        "{warning}"
    );
    assert_eq!(
        by_method(&ran.out, Some(BOARD_TOOLS_METHOD))[0]["params"],
        json!({ "dynamic": false })
    );
    assert!(!by_method(&ran.out, Some("turn/completed")).is_empty());
}

#[tokio::test]
async fn with_no_input_requests_are_declined() {
    if !has_fakes() {
        return;
    }
    let ran = old_fake(
        json!({ "input": false, "compact": true, "requests_on_output": false }),
        accept,
        false,
    )
    .await;
    assert_eq!(ran.result, Ok(()));
    let answer = by_method(&ran.sent, None)
        .into_iter()
        .find(|m| m["id"] == 20)
        .unwrap();
    assert_eq!(answer["result"], json!({ "decision": "decline" }));
    assert_eq!(ran.out.iter().filter(|v| is_request(v)).count(), 0);
}

fn fake_codex() -> String {
    match huntaway_testing::rust_fakes() {
        true => huntaway_testing::bin("fake-codex").unwrap(),
        false => root().join("packages/testing/bin/fake-codex"),
    }
    .display()
    .to_string()
}

async fn with_fake_codex(prompt_text: &str, on_line: Box<OnLine<'_>>) -> Ran {
    drive(
        json!({ "input": true, "requests_on_output": true, "board_tools": tools() }),
        with_log(fake_codex(), "FAKE_CODEX_LOG"),
        prompt(prompt_text),
        on_line,
    )
    .await
}

#[tokio::test]
async fn a_message_during_a_turn_is_steered_into_it_and_echoed_once_the_model_has_moved_on() {
    if !has_fakes() {
        return;
    }
    let mut steered = false;
    let ran = with_fake_codex(
        "fake-ask-permission\nfake-board-call get_task {\"task_id\":\"T-1\"}",
        Box::new(move |v, writes, end| {
            let method = v["method"].as_str().unwrap_or("");
            if method == "item/commandExecution/requestApproval" {
                if !steered {
                    writes.push(json!({ "type": "user", "uuid": "s1", "message": { "role": "user", "content": [{ "type": "text", "text": "And this" }] } }));
                }
                steered = true;
                writes.push(json!({ "type": "codex_response", "id": v["id"], "result": { "decision": "accept" } }));
            } else if method == "item/tool/call" {
                writes.push(json!({ "type": "codex_response", "id": v["id"], "result": { "contentItems": [{ "type": "inputText", "text": "task" }], "success": true } }));
            } else if method == "turn/completed" {
                *end = true;
            }
        }),
    )
    .await;
    assert_eq!(ran.result, Ok(()));
    let steer = by_method(&ran.sent, Some("turn/steer"))[0];
    assert_eq!(steer["params"]["clientUserMessageId"], "s1");
    assert_eq!(steer["params"]["expectedTurnId"], "turn-1");
    // Echoed as the model moves on: just before the board call's item starts.
    let echo = ran
        .out
        .iter()
        .position(|v| v["type"] == "user" && v["isReplay"] == true && v["uuid"] == "s1")
        .unwrap();
    let call = ran
        .out
        .iter()
        .position(|v| {
            v["method"] == "item/started" && v["params"]["item"]["type"] == "dynamicToolCall"
        })
        .unwrap();
    assert!(call > 0 && echo == call - 1, "echo {echo}, call {call}");
    assert_eq!(
        ran.out[echo]["message"],
        json!({ "role": "user", "content": "And this" })
    );
    assert_eq!(
        reply_of(&ran.out),
        "Done.\nsteered: And this\npermission Bash: accept\nboard get_task: task"
    );
    // One turn: the steered message joined it.
    assert_eq!(by_method(&ran.sent, Some("turn/start")).len(), 1);
}

#[tokio::test]
async fn a_message_between_turns_starts_the_next_one_and_an_interrupt_ends_the_turn_going() {
    if !has_fakes() {
        return;
    }
    let mut completed = 0;
    let ran = with_fake_codex(
        "Hello",
        Box::new(move |v, writes, end| {
            if v["method"] == "turn/started" && v["params"]["turn"]["id"] == "turn-2" {
                writes.push(json!({ "type": "control_request", "request_id": "stop-1", "request": { "subtype": "interrupt" } }));
            }
            if v["method"] != "turn/completed" {
                return;
            }
            completed += 1;
            if completed == 1 {
                writes.push(json!({ "type": "user", "uuid": "u2", "message": { "role": "user", "content": "fake-until-interrupted" } }));
            } else {
                *end = true;
            }
        }),
    )
    .await;
    assert_eq!(ran.result, Ok(()));
    let starts = by_method(&ran.sent, Some("turn/start"));
    assert_eq!(
        starts
            .iter()
            .map(|m| m["params"]["input"][0]["text"].clone())
            .collect::<Vec<_>>(),
        [json!("Hello"), json!("fake-until-interrupted")]
    );
    assert_eq!(
        by_method(&ran.sent, Some("turn/interrupt"))[0]["params"],
        json!({ "threadId": starts[0]["params"]["threadId"], "turnId": "turn-2" })
    );
    assert_eq!(
        by_method(&ran.out, Some("turn/completed"))
            .iter()
            .map(|v| v["params"]["turn"]["status"].clone())
            .collect::<Vec<_>>(),
        [json!("completed"), json!("interrupted")]
    );
    // The second message is echoed as it starts its turn.
    assert!(
        ran.out
            .iter()
            .any(|v| v["type"] == "user" && v["isReplay"] == true && v["uuid"] == "u2")
    );
}

#[tokio::test]
async fn a_spec_it_cant_read_is_why_it_stops() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("codex.json"), "{}").unwrap();
    let io = AdapterIo {
        stdin: Box::new(BufReader::new(tokio::io::empty())),
        write_line: Arc::new(|_: &str| {}),
        warn: Arc::new(|_: &str| {}),
        program: "codex".into(),
        home: "/".into(),
        version: "0".into(),
        inherit_stderr: false,
    };
    let path = dir.path().join("codex.json").display().to_string();
    assert_eq!(
        run_adapter(&path, io).await,
        Err(AdapterError("codex.json isn't a run's spec".into()))
    );
}

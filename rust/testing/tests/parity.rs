//! The Rust fakes against packages/testing's Node ones: the same conversation with each, and the same lines out and in
//! their logs, but for the random ids (12 hex digits after `-` or `_`). Where there's no Node, each fake is still run
//! through the conversation and its lines checked for the shape the adapters rely on.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// What to send, then the line to wait for before the next step.
struct Step {
    send: Vec<Value>,
    until: Box<dyn Fn(&Value) -> bool>,
}

fn step(send: Vec<Value>, until: impl Fn(&Value) -> bool + 'static) -> Step {
    Step {
        send,
        until: Box::new(until),
    }
}

struct Script {
    env: Vec<(&'static str, &'static str)>,
    steps: Vec<Step>,
    /// The lines a line of output is answered with.
    answer: fn(&Value) -> Vec<Value>,
}

struct Ran {
    out: Vec<String>,
    log: Vec<String>,
    code: Option<i32>,
}

fn normalize(text: &str, dir: &Path) -> String {
    let ids = Regex::new(r"([-_])[0-9a-f]{12}\b").unwrap();
    let pid = Regex::new(r#"\{"child":\d+\}"#).unwrap();
    let text = text.replace(&dir.display().to_string(), "<dir>");
    pid.replace_all(&ids.replace_all(&text, "${1}<hex>"), "{\"child\":<pid>}")
        .into_owned()
}

fn run(program: &Path, log_var: &str, script: &Script) -> Ran {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut child = Command::new(program)
        .arg("app-server")
        .current_dir(dir.path())
        .envs(script.env.iter().copied())
        .env(log_var, &log)
        .env("CODEX_HOME", dir.path())
        .env_remove("BROWSER")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let (tx, rx) = mpsc::channel::<String>();
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut out = vec![];
    let write = |v: &Value, stdin: &mut std::process::ChildStdin| {
        let _ = writeln!(stdin, "{v}");
        let _ = stdin.flush();
    };
    for s in &script.steps {
        for v in &s.send {
            write(v, &mut stdin);
        }
        loop {
            let line = rx
                .recv_timeout(Duration::from_secs(30))
                .unwrap_or_else(|_| panic!("{}: no line after {out:#?}", program.display()));
            let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
            out.push(line);
            for a in (script.answer)(&v) {
                write(&a, &mut stdin);
            }
            if (s.until)(&v) {
                break;
            }
        }
    }
    drop(stdin);
    out.extend(rx.iter());
    let code = child.wait().unwrap().code();
    let log = std::fs::read_to_string(&log).unwrap_or_default();
    Ran {
        out: out.iter().map(|l| normalize(l, dir.path())).collect(),
        log: log.lines().map(|l| normalize(l, dir.path())).collect(),
        code,
    }
}

fn node() -> bool {
    std::env::var("HUNTAWAY_FAKES").as_deref() != Ok("rust") && huntaway_testing::has_node()
}

/// Runs the script with the Rust fake, and with the Node one where there's Node: the same lines.
fn compare(name: &str, script: &Script) -> Ran {
    let rust = run(
        Path::new(match name {
            "fake-codex" => env!("CARGO_BIN_EXE_fake-codex"),
            _ => env!("CARGO_BIN_EXE_fake-acp"),
        }),
        if name == "fake-codex" {
            "FAKE_CODEX_LOG"
        } else {
            "FAKE_ACP_LOG"
        },
        script,
    );
    if node() {
        let ts = run(
            &root().join("packages/testing/bin").join(name),
            if name == "fake-codex" {
                "FAKE_CODEX_LOG"
            } else {
                "FAKE_ACP_LOG"
            },
            script,
        );
        assert_eq!(rust.out, ts.out, "{name}'s output");
        assert_eq!(rust.log, ts.log, "{name}'s log");
        assert_eq!(rust.code, ts.code, "{name}'s exit");
    } else {
        eprintln!("no node: {name} not compared with the Node one");
    }
    rust
}

fn method(v: &Value) -> &str {
    v["method"].as_str().unwrap_or("")
}

fn turn_completed(v: &Value) -> bool {
    method(v) == "turn/completed"
}

fn id_is(n: i64) -> impl Fn(&Value) -> bool {
    move |v| v["id"] == n && v.get("method").is_none()
}

fn codex_answer(v: &Value) -> Vec<Value> {
    let id = v["id"].clone();
    match method(v) {
        "item/commandExecution/requestApproval" => {
            vec![json!({ "id": id, "result": { "decision": "accept" } })]
        }
        "item/tool/requestUserInput" => {
            vec![json!({ "id": id, "result": { "answers": { "q1": { "answers": ["A"] } } } })]
        }
        "item/tool/call" => vec![
            json!({ "id": id, "result": { "contentItems": [{ "type": "inputText", "text": "task" }], "success": true } }),
        ],
        _ => vec![],
    }
}

fn turn(id: i64, text: &str) -> Value {
    json!({ "id": id, "method": "turn/start", "params": { "threadId": "t", "input": [{ "type": "text", "text": text }] } })
}

#[test]
fn fake_codex_answers_its_queries_and_turns_as_the_node_one() {
    let ran = compare(
        "fake-codex",
        &Script {
            env: vec![("FAKE_CODEX_TEXT", "All done, ünïcode.")],
            answer: codex_answer,
            steps: vec![
                step(
                    vec![
                        json!({ "id": 1, "method": "initialize", "params": { "clientInfo": { "name": "t" } } }),
                        json!({ "method": "initialized" }),
                        json!({ "id": 2.0, "method": "thread/start", "params": { "model": "", "dynamicTools": [] } }),
                        json!({ "id": 3, "method": "model/list", "params": {} }),
                        json!({ "id": 4, "method": "skills/list", "params": {} }),
                        json!({ "id": 5, "method": "account/rateLimits/read" }),
                        json!({ "id": 6, "method": "config/read" }),
                        json!({ "id": 7, "method": "thread/resume", "params": { "threadId": "th-old", "model": "gpt-5" } }),
                        json!({ "id": 8, "method": "nope" }),
                        json!({ "id": 9, "method": "turn/steer", "params": { "expectedTurnId": "x" } }),
                        json!({ "id": 10, "method": "skills/extraRoots/set" }),
                        json!({ "id": 11, "method": "thread/revert" }),
                        "not json".into(),
                        json!({ "id": 12, "method": "thread/compact/start" }),
                    ],
                    |v| method(v) == "thread/compacted",
                ),
                step(vec![turn(13, "Hello")], turn_completed),
                step(
                    vec![turn(
                        14,
                        "fake-ask-permission\nfake-question\n  fake-board-call get_task {\"task_id\":\"T-1\"}\nfake-board-call list_tasks\nfake-board-call bad {nope",
                    )],
                    turn_completed,
                ),
                step(vec![turn(15, "fake-usage-limit")], turn_completed),
                step(vec![turn(16, "fake-until-interrupted")], |v| {
                    method(v) == "turn/started"
                }),
                step(
                    vec![
                        json!({ "id": 17, "method": "turn/steer", "params": { "expectedTurnId": "turn-5", "input": [{ "type": "text", "text": "And this" }] } }),
                    ],
                    id_is(17),
                ),
                step(
                    vec![json!({ "id": 18, "method": "turn/interrupt", "params": {} })],
                    turn_completed,
                ),
            ],
        },
    );
    assert_eq!(ran.code, Some(0));
    assert!(
        ran.out
            .iter()
            .any(|l| l.contains("\"status\":\"interrupted\"")),
        "{:#?}",
        ran.out
    );
}

/// A request it waits on, the turn interrupted: the request resolved, the turn interrupted.
#[test]
fn fake_codex_interrupted_while_it_waits_gives_up_its_request() {
    let ran = compare(
        "fake-codex",
        &Script {
            env: vec![],
            answer: |v| match method(v) {
                "item/commandExecution/requestApproval" => vec![
                    json!({ "id": 9, "method": "turn/steer", "params": { "expectedTurnId": "turn-1", "input": [{ "type": "text", "text": "Steered" }] } }),
                    json!({ "id": 10, "method": "turn/interrupt" }),
                ],
                _ => vec![],
            },
            steps: vec![
                step(
                    vec![json!({ "id": 1, "method": "thread/start", "params": {} })],
                    |v| method(v) == "thread/started",
                ),
                step(
                    vec![turn(2, "fake-ask-permission fake-question")],
                    turn_completed,
                ),
            ],
        },
    );
    assert!(
        ran.out.iter().any(|l| l.contains("serverRequest/resolved")),
        "{:#?}",
        ran.out
    );
}

#[test]
fn fake_codex_without_dynamic_tools_refuses_them_and_sleeps() {
    compare(
        "fake-codex",
        &Script {
            env: vec![
                ("FAKE_CODEX_NO_DYNAMIC_TOOLS", "1"),
                ("FAKE_CODEX_SLEEP", "0.2"),
                ("FAKE_CODEX_MODEL", "m-1"),
            ],
            answer: codex_answer,
            steps: vec![
                step(
                    vec![
                        json!({ "id": 1, "method": "thread/start", "params": { "dynamicTools": null } }),
                    ],
                    id_is(1),
                ),
                step(
                    vec![json!({ "id": 2, "method": "thread/start", "params": {} })],
                    id_is(2),
                ),
                step(vec![turn(3, "Hi")], turn_completed),
            ],
        },
    );
}

fn acp_answer(v: &Value) -> Vec<Value> {
    if method(v) != "session/request_permission" {
        return vec![];
    }
    let id = v["id"].clone();
    let interaction = v["params"]["toolCall"]["toolCallId"]
        .as_str()
        .unwrap_or("")
        .starts_with("interaction_");
    let edit = v["params"]["toolCall"]["kind"] == "edit";
    let option = if interaction {
        "b"
    } else if edit {
        "reject-once"
    } else {
        "allow-once"
    };
    vec![
        json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": { "outcome": "selected", "optionId": option } } }),
    ]
}

fn rpc(id: i64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

fn prompt(id: i64, text: &str) -> Value {
    rpc(
        id,
        "session/prompt",
        json!({ "sessionId": "s", "prompt": [{ "type": "text", "text": text }] }),
    )
}

#[test]
fn fake_acp_answers_its_sessions_and_turns_as_the_node_one() {
    let ran = compare(
        "fake-acp",
        &Script {
            env: vec![
                ("FAKE_ACP_MODELS", "fake-flash,fake-pro,gpt-4o_x"),
                ("FAKE_ACP_TEXT", "Fine."),
            ],
            answer: acp_answer,
            steps: vec![
                step(
                    vec![
                        rpc(1, "initialize", json!({ "protocolVersion": 1 })),
                        rpc(2, "session/new", json!({ "cwd": "/", "mcpServers": [] })),
                        rpc(
                            3,
                            "session/set_config_option",
                            json!({ "configId": "model", "value": "fake-pro" }),
                        ),
                        rpc(
                            4,
                            "session/set_config_option",
                            json!({ "configId": "thinking", "value": "high" }),
                        ),
                        rpc(
                            5,
                            "session/set_config_option",
                            json!({ "configId": "thinking", "value": "max" }),
                        ),
                        rpc(6, "session/set_mode", json!({ "modeId": "yolo" })),
                        rpc(7, "session/set_model", json!({ "modelId": "fake-flash" })),
                        rpc(
                            8,
                            "session/resume",
                            json!({ "sessionId": "sess-1", "mcpServers": [] }),
                        ),
                        rpc(9, "session/load", json!({ "sessionId": "sess-2" })),
                        rpc(10, "nope", json!({})),
                        json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": {} }),
                    ],
                    id_is(10),
                ),
                step(
                    vec![prompt(
                        11,
                        "fake-ask-permission fake-edit fake-question fake-plan fake-think fake-usage\nfake-board-call get_task {}",
                    )],
                    id_is(11),
                ),
                step(
                    vec![
                        prompt(12, "fake-until-interrupted"),
                        json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": "s" } }),
                    ],
                    id_is(12),
                ),
            ],
        },
    );
    assert_eq!(ran.code, Some(0));
    assert_eq!(ran.out[0], "Antigravity ACP server (fake) starting");
    assert!(ran.log.last().is_some_and(|l| l == "{\"closed\":true}"));
}

#[test]
fn fake_acp_with_its_knobs_set_as_the_node_one() {
    compare(
        "fake-acp",
        &Script {
            env: vec![
                ("FAKE_ACP_HTTP_MCP", "1"),
                ("FAKE_ACP_NO_RESUME", "1"),
                ("FAKE_ACP_NO_LOAD", "1"),
                ("FAKE_ACP_NO_MODES", "1"),
                ("FAKE_ACP_RESUME_ERROR", "1"),
                ("FAKE_ACP_SET_MODE_ERROR", "1"),
                ("FAKE_ACP_CANCEL_ERROR", "1"),
            ],
            answer: |v| {
                // A cancel while it asks: the request it no longer waits for.
                if method(v) == "session/request_permission" {
                    vec![json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": {} })]
                } else {
                    vec![]
                }
            },
            steps: vec![
                step(
                    vec![
                        rpc(1, "initialize", json!({})),
                        rpc(
                            2,
                            "session/new",
                            json!({ "mcpServers": [{ "name": "other", "command": "x" }] }),
                        ),
                        rpc(
                            3,
                            "session/resume",
                            json!({ "sessionId": "x", "mcpServers": [{ "name": "a" }] }),
                        ),
                        rpc(4, "session/load", json!({ "sessionId": "x" })),
                        rpc(5, "session/set_mode", json!({ "modeId": "yolo" })),
                    ],
                    id_is(5),
                ),
                step(
                    vec![prompt(
                        6,
                        "fake-board-call get_task {}\nfake-ask-permission",
                    )],
                    id_is(6),
                ),
            ],
        },
    );
    compare(
        "fake-acp",
        &Script {
            env: vec![("FAKE_ACP_SIGNED_OUT", "1")],
            answer: |_| vec![],
            steps: vec![step(
                vec![
                    rpc(1, "session/new", json!({})),
                    rpc(2, "session/load", json!({})),
                ],
                id_is(2),
            )],
        },
    );
}

#[test]
fn fake_acp_crashes_when_asked() {
    let ran = compare(
        "fake-acp",
        &Script {
            env: vec![],
            answer: |_| vec![],
            steps: vec![step(
                vec![rpc(1, "session/new", json!({})), prompt(2, "fake-crash")],
                |v| method(v) == "session/request_permission",
            )],
        },
    );
    assert_eq!(ran.code, Some(5));
}

/// The board's tools over a stdio MCP server: a little one in sh, which answers `tools/call` with its arguments.
#[test]
fn fake_acp_calls_the_board_over_a_stdio_mcp_server() {
    let dir = tempfile::tempdir().unwrap();
    let server = dir.path().join("mcp.sh");
    std::fs::write(
        &server,
        "#!/bin/sh\nwhile read -r line; do case \"$line\" in\n*'\"id\":1'*) echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}' ;;\n*'\"id\":2'*) echo \"{\\\"jsonrpc\\\":\\\"2.0\\\",\\\"id\\\":2,\\\"result\\\":{\\\"content\\\":[{\\\"type\\\":\\\"text\\\",\\\"text\\\":\\\"hi $MCP_WHO\\\"},{\\\"type\\\":\\\"text\\\",\\\"text\\\":\\\"two\\\"}]}}\" ;;\nesac; done\n",
    )
    .unwrap();
    let path = server.display().to_string();
    let servers = json!([
        { "name": "huntaway", "command": "sh", "args": [path], "env": [{ "name": "MCP_WHO", "value": "board" }] },
    ]);
    let missing = json!([{ "name": "huntaway", "command": "/nonexistent/mcp" }]);
    let script = Script {
        env: vec![],
        answer: |_| vec![],
        steps: vec![
            step(
                vec![rpc(1, "session/new", json!({ "mcpServers": servers }))],
                id_is(1),
            ),
            step(
                vec![prompt(2, "fake-board-call get_task {\"task_id\":\"T-1\"}")],
                id_is(2),
            ),
            step(
                vec![rpc(3, "session/new", json!({ "mcpServers": missing }))],
                id_is(3),
            ),
            step(vec![prompt(4, "fake-board-call get_task")], id_is(4)),
        ],
    };
    let ran = compare("fake-acp", &script);
    assert!(
        ran.out
            .iter()
            .any(|l| l.contains("\"text\":\"hi board\\ntwo\"")),
        "{:#?}",
        ran.out
    );
    assert!(
        ran.out
            .iter()
            .any(|l| l.contains("couldn't start the MCP server: spawn /nonexistent/mcp ENOENT")),
        "{:#?}",
        ran.out
    );
}

/// The board's tools over an http MCP server: answered as an event stream, and one that isn't there.
#[test]
fn fake_acp_calls_the_board_over_an_http_mcp_server() {
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut seen = Vec::new();
            let mut buf = [0u8; 4096];
            // The head, then the body its content-length says.
            loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                seen.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&seen).to_lowercase();
                if let Some(head) = text.find("\r\n\r\n") {
                    let length = text
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|n| n.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if seen.len() >= head + 4 + length {
                        break;
                    }
                }
            }
            let authorized = String::from_utf8_lossy(&seen)
                .to_lowercase()
                .contains("authorization: bearer abc");
            let body = format!(
                "event: message\ndata: {{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"over http {authorized}\"}}]}}}}\n\n"
            );
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                body.len()
            );
        }
    });
    let servers = json!([
        { "type": "http", "name": "huntaway", "url": format!("http://127.0.0.1:{port}/api/mcp/r/huntaway"), "headers": [{ "name": "Authorization", "value": "Bearer abc" }] },
    ]);
    let gone = json!([{ "type": "http", "name": "huntaway", "url": "http://127.0.0.1:1/api/mcp/r/huntaway", "headers": [] }]);
    let script = Script {
        env: vec![("FAKE_ACP_HTTP_MCP", "1")],
        answer: |_| vec![],
        steps: vec![
            step(
                vec![rpc(1, "session/new", json!({ "mcpServers": servers }))],
                id_is(1),
            ),
            step(vec![prompt(2, "fake-board-call get_task {}")], id_is(2)),
            step(
                vec![rpc(3, "session/new", json!({ "mcpServers": gone }))],
                id_is(3),
            ),
            step(vec![prompt(4, "fake-board-call get_task {}")], id_is(4)),
        ],
    };
    let ran = compare("fake-acp", &script);
    assert!(
        ran.out
            .iter()
            .any(|l| l.contains("\"text\":\"over http true\"")),
        "{:#?}",
        ran.out
    );
    assert!(
        ran.out
            .iter()
            .any(|l| l.contains("couldn't reach the MCP server: TypeError: fetch failed")),
        "{:#?}",
        ran.out
    );
}

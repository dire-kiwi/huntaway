//! This crate's fake-claude prints what the TypeScript one (packages/testing/bin/fake-claude.ts) does: each scenario of
//! tests/fixtures/fake-claude/scenarios.jsonl, driven as rust/runs/scripts/record-fake-claude.mjs drives the TypeScript
//! fake to record `<name>.out`, normalised the same way, is compared with what was recorded.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn fixtures() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-claude")
}

/// The ids, times and clocks that differ from run to run, replaced (record-fake-claude.mjs's `normalise`).
fn normalise(out: &str) -> String {
    let rules = [
        (
            r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
            "<uuid>",
        ),
        (r"msg_[0-9a-f]{32}", "msg_<hex>"),
        (r"toolu_[0-9a-f]{12}", "toolu_<hex>"),
        (r#""b[0-9a-f]{8}""#, r#""b<hex>""#),
        (r"ID: b[0-9a-f]{8}", "ID: b<hex>"),
        (r#""resetsAt":\d+"#, r#""resetsAt":<t>"#),
        (r"resets \d+:\d\d[ap]m", "resets <clock>"),
    ];
    let mut text = out.to_owned();
    for (pattern, with) in rules {
        text = regex::Regex::new(pattern)
            .unwrap()
            .replace_all(&text, with)
            .into_owned();
    }
    text
}

/// Runs a scenario as the recorder does: what it printed, normalised, and how it exited.
fn run(s: &Value) -> String {
    let mut command = Command::new(common::fake_claude());
    let args: Vec<&str> = s["args"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    command
        .args(&args)
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, _) in std::env::vars() {
        if k.starts_with("HUNTAWAY_FAKE_CLAUDE_") {
            command.env_remove(k);
        }
    }
    if let Some(env) = s["env"].as_object() {
        for (k, v) in env {
            command.env(k, v.as_str().unwrap());
        }
    }
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take();
    let send = |stdin: &mut Option<std::process::ChildStdin>, line: &str| {
        if let Some(pipe) = stdin.as_mut() {
            let _ = pipe.write_all(format!("{line}\n").as_bytes());
            let _ = pipe.flush();
        }
    };
    for line in s["input"].as_array().into_iter().flatten() {
        send(&mut stdin, line.as_str().unwrap());
    }
    if let Some(raw) = s["raw"].as_str() {
        let _ = stdin.as_mut().unwrap().write_all(raw.as_bytes());
        stdin = None;
    }
    let mut after: Vec<String> = s["then"]
        .as_array()
        .map(|a| a.iter().map(|l| l.as_str().unwrap().to_owned()).collect())
        .unwrap_or_default();
    after.reverse();
    let mut shells: Vec<String> = vec![];
    let mut out = String::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        out.push_str(&line);
        out.push('\n');
        let Ok(m) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let (kind, subtype) = (m["type"].as_str(), m["subtype"].as_str());
        if kind == Some("system") && subtype == Some("init") {
            for l in s["onInit"].as_array().into_iter().flatten() {
                send(&mut stdin, l.as_str().unwrap());
            }
        }
        if kind == Some("control_request") && s["answer"] == json!(true) {
            let r = &m["request"];
            let response = if r["subtype"] == "can_use_tool" {
                if s["deny"] == json!(true) {
                    json!({"behavior": "deny", "message": "no"})
                } else {
                    json!({"behavior": "allow", "updatedInput": r["input"]})
                }
            } else {
                json!({"mcp_response": {"jsonrpc": "2.0", "id": r["message"]["id"],
                                        "result": {"content": [{"type": "text", "text": "board says  ok"}]}}})
            };
            let answer = json!({"type": "control_response",
                                "response": {"subtype": "success", "request_id": m["request_id"], "response": response}});
            send(&mut stdin, &answer.to_string());
        }
        if kind == Some("system")
            && subtype == Some("task_started")
            && m["task_type"] == "local_bash"
        {
            shells.push(m["task_id"].as_str().unwrap().to_owned());
        }
        if kind != Some("result") {
            continue;
        }
        if s["stopTasks"] == json!(true) {
            for id in &shells {
                let stop = json!({"type": "control_request", "request_id": "st-1",
                                  "request": {"subtype": "stop_task", "task_id": id}});
                send(&mut stdin, &stop.to_string());
            }
            let nope = json!({"type": "control_request", "request_id": "st-2",
                              "request": {"subtype": "stop_task", "task_id": "nope"}});
            send(&mut stdin, &nope.to_string());
            stdin = None;
            continue;
        }
        match after.pop() {
            Some(next) => send(&mut stdin, &next),
            None if s["close"] != json!(false) => stdin = None,
            None => {}
        }
    }
    let status = child.wait().unwrap();
    use std::os::unix::process::ExitStatusExt;
    let code = status
        .code()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "null".into());
    let signal = match status.signal() {
        None => "null".to_owned(),
        Some(libc::SIGTERM) => "SIGTERM".into(),
        Some(libc::SIGKILL) => "SIGKILL".into(),
        Some(n) => n.to_string(),
    };
    format!("{}exit {code} {signal}\n", normalise(&out))
}

#[test]
fn prints_what_the_typescript_fake_claude_prints() {
    let scenarios = std::fs::read_to_string(fixtures().join("scenarios.jsonl")).unwrap();
    let mut differ = vec![];
    for line in scenarios.lines().filter(|l| !l.is_empty()) {
        let s: Value = serde_json::from_str(line).unwrap();
        let name = s["name"].as_str().unwrap();
        let recorded = std::fs::read_to_string(fixtures().join(format!("{name}.out"))).unwrap();
        let got = run(&s);
        if got != recorded {
            eprintln!("{name}: recorded\n{recorded}\ngot\n{got}");
            differ.push(name.to_owned());
        }
    }
    assert!(
        differ.is_empty(),
        "differ from the TypeScript fake: {differ:?}"
    );
}

//! The hooks' binaries held to what the TypeScript launcher answered for the same arguments, environment and stdin
//! (tests/parity/hook-cases.json, captured into tests/parity/hooks-golden.json by `node scripts/hooks-diff.mjs
//! --write-golden`): the exit code, stdout and stderr, byte for byte. gh-run's cases run against packages/testing's
//! fake gh, which needs Node: without it they are left out. And a hook's start: the median of 20 under 5 ms (R4.5).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn bin(hook: &str) -> PathBuf {
    match hook {
        "approval-hook" => env!("CARGO_BIN_EXE_approval-hook").into(),
        "gh-hook" => env!("CARGO_BIN_EXE_gh-hook").into(),
        _ => env!("CARGO_BIN_EXE_gh-run").into(),
    }
}

fn read(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(repo().join(path)).unwrap()).unwrap()
}

fn has_node() -> bool {
    Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// A fresh fake GitHub in `dir`: the variables that point gh-run at it.
fn fake_github(dir: &Path, state: &Value) -> Vec<(String, String)> {
    let file = dir.join("github.json");
    std::fs::write(&file, state.to_string()).unwrap();
    let gh = dir.join("gh");
    let fake = repo().join("packages/testing/bin/fake-gh");
    huntaway_platform::proc::write_executable(
        &gh,
        format!(
            "#!/bin/sh\nHUNTAWAY_FAKE_GH_STATE='{}' exec '{}' \"$@\"\n",
            file.display(),
            fake.display()
        ),
    )
    .unwrap();
    vec![
        ("HUNTAWAY_GH_BIN".into(), gh.display().to_string()),
        (
            "HUNTAWAY_GH_CONFIG_ROOT".into(),
            dir.join("gh-account").display().to_string(),
        ),
    ]
}

fn run(case: &Value, github: &Value) -> (Option<i32>, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let hook = case["hook"].as_str().unwrap();
    let mut c = Command::new(bin(hook));
    c.env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", dir.path());
    if hook == "gh-run" {
        for (k, v) in fake_github(dir.path(), github) {
            c.env(k, v);
        }
    }
    if let Some(env) = case["env"].as_object() {
        for (k, v) in env {
            c.env(k, v.as_str().unwrap());
        }
    }
    for a in case["args"].as_array().into_iter().flatten() {
        c.arg(a.as_str().unwrap());
    }
    c.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    let stdin = case["stdin"].as_str().unwrap_or("").to_owned();
    let mut pipe = child.stdin.take().unwrap();
    // A hook that refuses before it reads its stdin closes it early.
    let _ = pipe.write_all(stdin.as_bytes());
    drop(pipe);
    let out = child.wait_with_output().unwrap();
    (
        out.status.code(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

#[test]
fn every_hook_answers_as_the_typescript_launcher_did() {
    let cases = read("tests/parity/hook-cases.json");
    let golden = read("tests/parity/hooks-golden.json");
    let node = has_node();
    let mut checked = 0;
    for (case, want) in cases["cases"]
        .as_array()
        .unwrap()
        .iter()
        .zip(golden.as_array().unwrap())
    {
        let name = case["name"].as_str().unwrap();
        assert_eq!(
            want["name"].as_str(),
            Some(name),
            "the golden file is out of date"
        );
        if case["hook"] == "gh-run" && !node {
            continue;
        }
        let (status, stdout, stderr) = run(case, &cases["github"]);
        assert_eq!(
            status.map(i64::from),
            want["status"].as_i64(),
            "{name}: {stderr}"
        );
        assert_eq!(stdout, want["stdout"].as_str().unwrap(), "{name}");
        assert_eq!(stderr, want["stderr"].as_str().unwrap(), "{name}");
        checked += 1;
    }
    assert!(checked >= 26, "only {checked} cases ran");
}

#[test]
fn a_hook_starts_in_a_few_milliseconds() {
    let rules = r#"[{"tool": "mcp__google__*send*", "decision": "ask"}]"#;
    let mut took: Vec<Duration> = (0..20)
        .map(|_| {
            let start = Instant::now();
            let mut child = Command::new(bin("approval-hook"))
                .arg(rules)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let mut pipe = child.stdin.take().unwrap();
            pipe.write_all(br#"{"tool_name":"mcp__google__send_mail"}"#)
                .unwrap();
            drop(pipe);
            assert!(child.wait().unwrap().success());
            start.elapsed()
        })
        .collect();
    took.sort();
    let median = took[took.len() / 2];
    assert!(
        median < Duration::from_millis(5),
        "the median start was {median:?}"
    );
}

/// Claude Code stops a call only for a denial or exit code 2: a hook that overflows its stack lets it through.
#[test]
fn gh_hook_denies_a_command_nested_too_deep_to_read() {
    for close in ["", ")"] {
        let command = format!(
            "gh pr list\n: {}{}",
            "$(".repeat(100_000),
            close.repeat(100_000)
        );
        let call = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": command}});
        let mut child = Command::new(bin("gh-hook"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = child.stdin.take().unwrap();
        pipe.write_all(call.to_string().as_bytes()).unwrap();
        drop(pipe);
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0));
        let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(answer["hookSpecificOutput"]["permissionDecision"], "deny");
    }
}

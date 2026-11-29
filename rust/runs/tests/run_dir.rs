//! The run folder's files (inventory 01, section 3), read and written as the shim and older servers do: the cases of
//! apps/server/src/runs/RunDir.test.ts on `RunDir` and the store's `RunFolder`.

mod common;

use common::{BOOT, TestRuns, said};
use huntaway_store::datadir::run::{
    FormatSupport, Launch, Marker, McpRunSettings, OUTPUT_CHUNK, RUN_FORMAT, RunExit, RunFolder,
    RunHeader, format_support, sort_keys,
};
use serde_json::{Map, Value, json};

/// A run's folder with `files` in it.
fn folder(t: &TestRuns, id: &str, files: &[(&str, &str)]) -> RunFolder {
    let f = t.dir.folder(id);
    f.make().unwrap();
    for (name, text) in files {
        std::fs::write(f.file(name), text).unwrap();
    }
    f
}

fn header(json: &str) -> RunHeader {
    serde_json::from_str(json).unwrap()
}

/// A tool result with an image that makes its line over 1 MiB, as a Read of a big screenshot does.
fn screenshot() -> String {
    format!(
        r#"{{"type":"user","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t1","content":[{{"type":"image","source":{{"type":"base64","data":"{}"}}}}]}}]}}}}"#,
        "A".repeat(3 << 20)
    )
}

#[test]
fn writes_format_6_with_this_boot_and_follows_formats_5_and_6_only() {
    let t = TestRuns::new();
    let f = folder(&t, "r1", &[]);
    t.dir.write_header("r1").unwrap();
    assert_eq!(
        std::fs::read_to_string(f.file("run.json")).unwrap(),
        format!(r#"{{"boot":"{BOOT}","format":6,"version":"0.1.0"}}"#)
    );
    let h = f.header();
    assert_eq!(RUN_FORMAT, 6);
    assert_eq!(format_support(h.as_ref()), FormatSupport::Supported);
    assert_eq!(
        format_support(Some(&header(r#"{"format":5}"#))),
        FormatSupport::Supported
    );
    assert_eq!(
        format_support(Some(&header(r#"{"format":7}"#))),
        FormatSupport::Newer
    );
    assert_eq!(
        format_support(Some(&header(r#"{"format":4}"#))),
        FormatSupport::Older
    );
    // No run.json is format 1.
    assert_eq!(
        RunHeader::format(folder(&t, "r2", &[]).header().as_ref()),
        1
    );
    assert_eq!(RunHeader::format(Some(&header(r#"{"format":"6"}"#))), 1);
    assert!(!t.dir.rebooted("r1"));
}

// HA-341: a pid recorded before a reboot may be someone else's now; a run from before boot ids goes by its pid.
#[test]
fn tells_a_run_from_before_a_reboot() {
    let t = TestRuns::new();
    folder(
        &t,
        "r1",
        &[(
            "run.json",
            r#"{"boot":"a boot before this one","format":5}"#,
        )],
    );
    folder(&t, "r2", &[("run.json", r#"{"format":5}"#)]);
    assert!(t.dir.rebooted("r1"));
    assert!(!t.dir.rebooted("r2"));
}

#[test]
fn appends_whole_lines_to_the_input_until_it_is_closed_or_the_run_exits() {
    let t = TestRuns::new();
    // A run that takes no input (a compaction) has no input.jsonl.
    let compact = folder(&t, "r1", &[]);
    assert!(!compact.append_input("{}").unwrap());
    compact.close_input().unwrap();
    assert!(!compact.input_closed());

    let f = folder(&t, "r2", &[]);
    f.create_input().unwrap();
    assert!(f.accepts_input());
    assert!(f.append_input("{\"a\":1}\n\n").unwrap());
    assert!(f.append_input("{\"b\":2}").unwrap());
    assert_eq!(f.input(), "{\"a\":1}\n{\"b\":2}\n");
    f.close_input().unwrap();
    f.close_input().unwrap();
    assert!(f.input_closed());
    assert!(!f.append_input("{\"c\":3}").unwrap());

    let exited = folder(
        &t,
        "r3",
        &[("input.jsonl", ""), ("exit", r#"{"code":0,"signal":null}"#)],
    );
    assert!(!exited.accepts_input());
    assert!(!exited.append_input("{}").unwrap());
    assert_eq!(exited.input(), "");
}

#[test]
fn reads_whole_lines_while_the_run_goes_and_everything_once_it_has_exited() {
    let t = TestRuns::new();
    let partial: String = said("three").chars().take(20).collect();
    let out = format!("{}\n{}\r\n{partial}", said("one"), said("two"));
    let f = folder(&t, "r1", &[("out.jsonl", &out)]);
    let first = f.read_output(0, OUTPUT_CHUNK);
    assert_eq!(first.lines, [said("one"), said("two")]);
    let one = (said("one").len() + 1) as u64;
    let whole = one + (said("two").len() + 2) as u64;
    assert_eq!(first.ends, [one, whole]);
    assert_eq!(
        (first.end, &first.exit, first.drained),
        (whole, &None, false)
    );
    let none = f.read_output(whole, OUTPUT_CHUNK);
    assert_eq!(
        (none.lines.len(), none.end, none.drained),
        (0, whole, false)
    );
    // The agent was killed while writing: its last line is taken as it is.
    std::fs::write(f.file("exit"), r#"{"code":null,"signal":9}"#).unwrap();
    let last = f.read_output(whole, OUTPUT_CHUNK);
    let size = out.len() as u64;
    assert_eq!(last.lines, std::slice::from_ref(&partial));
    assert_eq!(
        (last.ends.as_slice(), last.end, last.drained),
        (&[size][..], size, true)
    );
    assert_eq!(
        last.exit,
        Some(RunExit {
            code: None,
            signal: Some(9),
            error: None
        })
    );
    // A saved offset past what the file has (it was cut short) reads as nothing new.
    let past = f.read_output(size + 10, OUTPUT_CHUNK);
    assert_eq!(
        (past.lines.len(), past.end, past.drained),
        (0, size + 10, true)
    );
    // A run with no output yet.
    let empty = folder(&t, "r2", &[]).read_output(0, OUTPUT_CHUNK);
    assert_eq!(
        (empty.lines.len(), empty.end, empty.exit, empty.drained),
        (0, 0, None, false)
    );
}

#[test]
fn reads_past_a_line_longer_than_a_chunk() {
    let t = TestRuns::new();
    let out = format!(
        "{}\n{}\n{}\n",
        said("checking the screenshot"),
        screenshot(),
        said("looks right")
    );
    let f = folder(&t, "r1", &[("out.jsonl", &out)]);
    let first = f.read_output(0, OUTPUT_CHUNK);
    assert_eq!(first.lines.len(), 1);
    let second = f.read_output(first.end, OUTPUT_CHUNK);
    assert_eq!(second.lines.len(), 2);
    assert_eq!(second.lines[0], screenshot());
    assert_eq!(second.end, out.len() as u64);
    // Small chunks double the same way.
    let small = f.read_output(0, 16);
    assert_eq!(small.lines, [said("checking the screenshot")]);
}

#[test]
fn reads_the_exit_leniently_the_pids_and_the_end_of_err_log() {
    let t = TestRuns::new();
    let tail_text = format!("{}the end", "x".repeat(5000));
    let f = folder(
        &t,
        "r1",
        &[
            (
                "exit",
                r#"{"code":1,"signal":null,"error":"failed to start x: No such file"}"#,
            ),
            ("shim.pid", "123\n"),
            ("pid", "-"),
            ("err.log", &tail_text),
        ],
    );
    assert_eq!(
        f.exit(),
        Some(RunExit {
            code: Some(1),
            signal: None,
            error: Some("failed to start x: No such file".into())
        })
    );
    assert_eq!(f.pids(), (Some(123), None));
    let tail = f.error_tail();
    assert_eq!(tail.len(), 4000);
    assert!(tail.ends_with("the end"));
    let nothing = RunExit {
        code: None,
        signal: None,
        error: None,
    };
    let odd = folder(&t, "r2", &[("exit", r#"{"code":"0","signal":1.5}"#)]);
    assert_eq!(odd.exit(), Some(nothing.clone()));
    assert_eq!(folder(&t, "r3", &[("exit", "{")]).exit(), Some(nothing));
    assert_eq!(folder(&t, "r4", &[]).exit(), None);
    assert_eq!(odd.error_tail(), "");
    odd.write_exit(&RunExit {
        code: None,
        signal: None,
        error: Some("the run's supervisor (ia-shim) disappeared".into()),
    })
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(odd.file("exit")).unwrap(),
        r#"{"code":null,"signal":null,"error":"the run's supervisor (ia-shim) disappeared"}"#
    );
}

#[test]
fn writes_a_launch_s_files_spec_json_last() {
    let t = TestRuns::new();
    let mcp = t
        .dir
        .folder("r1")
        .file("mcp.json")
        .to_string_lossy()
        .into_owned();
    let mut servers = Map::new();
    servers.insert("gh".into(), json!({"url": "http://x", "type": "http"}));
    servers.insert("docs".into(), json!({"type": "http", "url": "http://y"}));
    let run_settings = McpRunSettings {
        cwd: "/w".into(),
        in_process: true,
        ..McpRunSettings::default()
    };
    t.dir
        .prepare(
            "r1",
            &Launch {
                args: vec!["-p".into(), "--mcp-config".into(), mcp.clone()],
                cwd: "/w".into(),
                config_dir: Some("~/.claude-me".into()),
                prompt: "hello".into(),
                input: true,
                prompt_id: Some("u1".into()),
                system_prompt: Some("be good".into()),
                mcp_servers: Some(servers),
                mcp_run: Some(run_settings.clone()),
                ..Launch::default()
            },
        )
        .unwrap();
    let f = t.dir.folder("r1");
    let read = |name: &str| std::fs::read_to_string(f.file(name)).unwrap();
    assert_eq!(read("prompt"), "hello");
    assert_eq!(read("input.jsonl"), "");
    assert_eq!(f.awaited().as_deref(), Some("u1"));
    assert_eq!(read("system-prompt.md"), "be good");
    assert_eq!(
        read("mcp.json"),
        "{\n  \"mcpServers\": {\n    \"docs\": {\n      \"type\": \"http\",\n      \"url\": \"http://y\"\n    },\n    \"gh\": {\n      \"type\": \"http\",\n      \"url\": \"http://x\"\n    }\n  }\n}"
    );
    assert_eq!(f.mcp_run(), Some(run_settings));
    let spec = f.spec().unwrap();
    assert_eq!(
        (spec.args, spec.config_dir.as_deref(), spec.cwd.as_str()),
        (
            vec!["-p".to_owned(), "--mcp-config".into(), mcp],
            Some("~/.claude-me"),
            "/w"
        )
    );
    // spec.json was written last.
    let modified = |name: &str| std::fs::metadata(f.file(name)).unwrap().modified().unwrap();
    for name in [
        "run.json",
        "prompt",
        "input.jsonl",
        "awaited",
        "mcp-run.json",
        "mcp.json",
        "system-prompt.md",
    ] {
        assert!(modified(name) <= modified("spec.json"), "{name}");
    }
    assert_eq!(RunHeader::format(f.header().as_ref()), RUN_FORMAT);
    f.set_awaited(None).unwrap();
    assert_eq!(f.awaited(), None);
    f.set_marker(Marker::Reap, true).unwrap();
    assert!(f.marker(Marker::Reap));
    f.set_marker(Marker::Reap, false).unwrap();
    assert!(!f.marker(Marker::Reap));
    assert!(!f.started());
    assert_eq!(t.dir.list(), ["r1"]);
    t.dir.remove("r1").unwrap();
    assert!(!t.dir.exists("r1"));
    t.dir.remove("r1").unwrap();
    assert!(t.dir.list().is_empty());
}

// HE-69
#[test]
fn writes_an_acp_agent_s_acp_json_which_marks_the_run_as_an_acp_agent_s() {
    let t = TestRuns::new();
    let acp = json!({"cwd": "/w", "program": "agy", "args": ["acp"], "session_id": null, "model": null, "effort": null,
                     "mode": "default", "system_prompt": "be good", "input": true, "requests_on_output": true,
                     "mcp_servers": [{"type": "http", "name": "huntaway", "url": "http://x/huntaway",
                                      "headers": [{"name": "Authorization", "value": "Bearer s"}]}]});
    t.dir
        .prepare(
            "r2",
            &Launch {
                args: vec!["acp-run".into(), "acp.json".into()],
                cwd: "/w".into(),
                prompt: "{}\n".into(),
                input: true,
                acp: Some(acp.clone()),
                ..Launch::default()
            },
        )
        .unwrap();
    let f = t.dir.folder("r2");
    assert_eq!((f.is_acp(), f.is_codex()), (true, false));
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(f.file("acp.json")).unwrap()).unwrap();
    assert_eq!(written, acp);
    assert!(!folder(&t, "r4", &[]).is_acp());
}

#[test]
fn sorts_keys_at_every_depth() {
    let sorted = sort_keys(&json!({"b": 1, "a": [{"d": 1, "c": 2}]}));
    assert_eq!(sorted.to_string(), r#"{"a":[{"c":2,"d":1}],"b":1}"#);
}

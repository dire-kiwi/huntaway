//! A whole run on real processes: the workspace's ia-shim running this crate's fake-claude with stream-json input, its
//! output followed, the server "restarted" mid-run (its services dropped and made again over the same database and
//! folder, re-attaching with `Recovery`), and the exit seen once the input is closed. Nothing is handed on twice.

mod common;

use std::sync::Arc;

use common::{Lines, Options, TestRuns, ensure_shim, fake_claude};
use huntaway_runs::follower::RunFollower;
use huntaway_runs::recovery::{Adopted, Recovery};
use huntaway_runs::shim::{ProcessSpec, Shim, ShimConfig};
use huntaway_runs::{RunKind, RunPhase};
use huntaway_store::datadir::run::Launch;
use serde_json::{Value, json};

fn kind(line: &str) -> String {
    let v: Value = serde_json::from_str(line).unwrap();
    let t = v["type"].as_str().unwrap_or("").to_owned();
    match v["subtype"].as_str() {
        Some(s) => format!("{t}/{s}"),
        None => t,
    }
}

fn user(text: &str, uuid: &str) -> String {
    json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": text}]}, "uuid": uuid})
        .to_string()
}

#[tokio::test]
async fn a_fake_claude_run_is_followed_across_a_restart_to_its_exit() {
    let shim_bin = ensure_shim().expect("ia-shim builds (cargo build -p ia-shim)");
    let mut t = TestRuns::with(Options {
        shim_bin: Some(shim_bin.clone()),
        ..Options::default()
    });
    let task = t.fake_task();
    let run = t.new_run(&task, RunKind::Prompt);
    let cwd = t.tmp.path().to_string_lossy().into_owned();
    let args: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--input-format",
        "stream-json",
        "--verbose",
        "--model",
        "fake-model",
    ]
    .map(String::from)
    .to_vec();
    // The prompt as the Claude driver writes it: an `initialize`, then the first user message.
    let prompt = format!(
        "{}\n{}\n",
        json!({"type": "control_request", "request_id": "init-1", "request": {"subtype": "initialize"}}),
        user("hello", "u-1")
    );
    t.dir
        .prepare(
            &run.id,
            &Launch {
                prompt,
                input: true,
                prompt_id: Some("u-1".into()),
                args: args.clone(),
                cwd: cwd.clone(),
                ..Launch::default()
            },
        )
        .unwrap();
    let spec = ProcessSpec {
        program: fake_claude().to_string_lossy().into_owned(),
        args,
        env: vec![("HUNTAWAY_FAKE_CLAUDE_SLEEP".into(), "0".into())],
        cwd,
    };
    t.shim.spawn(&run.id, &spec).await.unwrap();
    t.repo.set_phase(&run.id, RunPhase::Running).unwrap();
    t.follower.follow(t.repo.get(&run.id).unwrap().unwrap());
    let first: Vec<String> = vec![
        t.line().await,
        t.line().await,
        t.line().await,
        t.line().await,
    ];
    assert_eq!(
        first.iter().map(|l| kind(l)).collect::<Vec<_>>(),
        [
            "control_response",
            "system/init",
            "assistant",
            "result/success"
        ]
    );
    assert!(first[3].contains("Fake reply to: hello"), "{}", first[3]);

    // The server stops: its follower goes, the agent goes on (waiting for more input, as Claude Code does).
    t.follower.stop(&run.id);
    let saved = t.repo.get(&run.id).unwrap().unwrap().out_offset;
    assert!(saved > 0);
    let folder = t.dir.folder(&run.id);
    assert_eq!(folder.exit(), None);
    // While it is down, a message reaches the agent (it was written before the stop), and it answers.
    assert!(folder.append_input(&user("second", "u-2")).unwrap());

    // The next server: everything made again over the same database and folder.
    let shim = Arc::new(Shim::new(
        t.dir.clone(),
        ShimConfig {
            shim_bin: Some(shim_bin),
            exe: None,
            home: t.tmp.path().to_path_buf(),
            agent_env: vec![],
            target_dir: None,
        },
    ));
    let (output, mut lines, _released) = Lines::new(Some(t.repo.clone()));
    let follower = Arc::new(RunFollower::new(
        t.dir.clone(),
        t.repo.clone(),
        shim.clone(),
        t.changes.clone(),
        output,
    ));
    let recovery = Recovery::new(
        t.dir.clone(),
        t.repo.clone(),
        shim,
        follower.clone(),
        t.changes.clone(),
    );
    let adopted = recovery.reattach();
    assert!(
        matches!(adopted.as_slice(), [Adopted::Resumed(r)] if r.id == run.id && r.out_offset == saved)
    );
    let mut second = vec![];
    for _ in 0..3 {
        second.push(lines.recv().await.unwrap());
    }
    assert_eq!(
        second.iter().map(|l| kind(l)).collect::<Vec<_>>(),
        ["user", "assistant", "result/success"]
    );
    assert!(second[0].contains(r#""isReplay":true"#), "{}", second[0]);
    assert!(second[2].contains("Fake reply to: second"), "{}", second[2]);
    // Its input closed, it exits; the follower has applied everything before saying so.
    folder.close_input().unwrap();
    let (exited_run, exited_task, exit, tail) = t.exited().await;
    assert_eq!((exited_run, exited_task), (run.id.clone(), task));
    assert_eq!((exit.code, exit.signal, exit.error), (Some(0), None, None));
    assert_eq!(tail, "");
    assert!(lines.try_recv().is_err(), "nothing more, nothing twice");
    assert!(t.lines_now().is_empty());
    let size = std::fs::metadata(folder.file("out.jsonl")).unwrap().len();
    assert_eq!(
        t.repo.get(&run.id).unwrap().unwrap().out_offset as u64,
        size
    );
}

//! A run folder and its `runs` row as the TypeScript server wrote them (tests/fixtures/ts-finished-run: a test server
//! with `--seed --fake-claude`, a task started, its run finished under ia-shim): the row reads, the files read and
//! write back byte for byte, and the run is followed from the start and from the TypeScript's saved offset.

mod common;

use std::path::Path;

use common::TestRuns;
use huntaway_runs::recovery::Adopted;
use huntaway_runs::{RunKind, RunPhase, StopState};
use huntaway_store::datadir::run::{FormatSupport, RunExit, RunFolder, RunHeader, format_support};
use serde_json::{Map, Value};

fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ts-finished-run")
}

/// The TypeScript's run in this test's runs folder, and its row in the database (its task made for it).
fn ts_run(t: &TestRuns) -> (String, Map<String, Value>) {
    let row: Map<String, Value> =
        serde_json::from_str(&std::fs::read_to_string(fixture().join("row.json")).unwrap())
            .unwrap();
    let id = row["id"].as_str().unwrap().to_owned();
    let folder = t.dir.folder(&id);
    folder.make().unwrap();
    for entry in std::fs::read_dir(fixture().join("run")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(
            entry.path(),
            folder.file(entry.file_name().to_str().unwrap()),
        )
        .unwrap();
    }
    t.db.tx(|tx| -> rusqlite::Result<()> {
        tx.execute(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ?1)",
            [common::AT],
        )?;
        tx.execute(
            "INSERT INTO tasks (id, profile_id, title, status, running, last_activity_at, created_at, updated_at)
             VALUES (?1, 'p', 'A finished run', 'in_review', 0, ?2, ?2, ?2)",
            [row["task_id"].as_str().unwrap(), common::AT],
        )?;
        let columns: Vec<&str> = row.keys().map(String::as_str).collect();
        let marks: Vec<String> = (1..=columns.len()).map(|i| format!("?{i}")).collect();
        let values: Vec<rusqlite::types::Value> = row
            .values()
            .map(|v| match v {
                Value::Null => rusqlite::types::Value::Null,
                Value::String(s) => rusqlite::types::Value::Text(s.clone()),
                Value::Number(n) if n.is_i64() => rusqlite::types::Value::Integer(n.as_i64().unwrap()),
                Value::Number(n) => rusqlite::types::Value::Real(n.as_f64().unwrap()),
                other => panic!("{other}"),
            })
            .collect();
        tx.execute(
            &format!("INSERT INTO runs ({}) VALUES ({})", columns.join(", "), marks.join(", ")),
            rusqlite::params_from_iter(values),
        )?;
        Ok(())
    })
    .unwrap();
    (id, row)
}

fn kind(line: &str) -> String {
    let v: Value = serde_json::from_str(line).unwrap();
    match v["subtype"].as_str() {
        Some(s) => format!("{}/{s}", v["type"].as_str().unwrap()),
        None => v["type"].as_str().unwrap().to_owned(),
    }
}

#[test]
fn the_typescript_s_row_reads_as_it_wrote_it() {
    let t = TestRuns::new();
    let (id, row) = ts_run(&t);
    let run = t.repo.get(&id).unwrap().unwrap();
    assert_eq!(
        (run.seq, run.kind, run.phase, run.stop),
        (1, RunKind::Prompt, RunPhase::Exited, StopState::None)
    );
    assert_eq!(run.out_offset, 1220);
    assert!(
        run.saw_result && run.between_turns && !run.finished && !run.board_tools && !run.code_mode
    );
    assert_eq!(run.session_id.as_deref(), row["session_id"].as_str());
    assert_eq!(run.agent_at.as_deref(), row["agent_at"].as_str());
    assert_eq!(run.config_dir.as_deref(), row["config_dir"].as_str());
    assert_eq!(
        (run.effort.as_deref(), run.cost_usd, run.session_cost),
        (Some(""), 0.0, Some(0.0))
    );
    assert_eq!(run.created_at, row["created_at"].as_str().unwrap());
    assert_eq!(run.ended_at.as_deref(), row["ended_at"].as_str());
    assert!(!run.is_live());
}

#[test]
fn the_typescript_s_files_read_and_write_back_byte_for_byte() {
    let t = TestRuns::new();
    let (id, _) = ts_run(&t);
    let ts = t.dir.folder(&id);
    let header = ts.header().unwrap();
    assert_eq!(RunHeader::format(Some(&header)), 6);
    assert_eq!(format_support(Some(&header)), FormatSupport::Supported);
    assert!(ts.started() && !ts.accepts_input() && ts.input_closed());
    assert_eq!(
        ts.exit(),
        Some(RunExit {
            code: Some(0),
            signal: None,
            error: None
        })
    );
    let (shim, agent) = ts.pids();
    assert!(shim.is_some() && agent.is_some());
    assert!(ts.awaited().is_some());
    assert!(ts.input().contains("get_context_usage"));
    assert_eq!(ts.error_tail(), "");
    let spec = ts.spec().unwrap();
    assert_eq!(spec.args[0], "-p");
    assert!(
        spec.args
            .last()
            .unwrap()
            .ends_with(&format!("{id}/mcp.json"))
    );

    // What this crate writes from what it read is what the TypeScript wrote.
    let again = RunFolder::new(t.tmp.path().join("again"));
    again.make().unwrap();
    again
        .write_header(header.boot.as_deref(), header.version.as_deref().unwrap())
        .unwrap();
    again.write_spec(&spec).unwrap();
    again.write_mcp_run(&ts.mcp_run().unwrap()).unwrap();
    let mcp: Value =
        serde_json::from_str(&std::fs::read_to_string(ts.file("mcp.json")).unwrap()).unwrap();
    again
        .write_mcp_config(mcp["mcpServers"].as_object().unwrap())
        .unwrap();
    again.set_awaited(ts.awaited().as_deref()).unwrap();
    for name in [
        "run.json",
        "spec.json",
        "mcp-run.json",
        "mcp.json",
        "awaited",
    ] {
        assert_eq!(
            std::fs::read(again.file(name)).unwrap(),
            std::fs::read(ts.file(name)).unwrap(),
            "{name}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_typescript_run_is_followed_from_the_start_and_from_the_offset_it_saved() {
    let mut t = TestRuns::new();
    let (id, _) = ts_run(&t);
    // As if the TypeScript server had stopped before applying any of it.
    t.repo.set_phase(&id, RunPhase::Running).unwrap();
    t.repo.save_offset(&id, 0, None).unwrap();
    let adopted = t.recovery.reattach();
    assert!(matches!(adopted.as_slice(), [Adopted::Resumed(r)] if r.id == id));
    let (run, _, exit, tail) = t.exited().await;
    assert_eq!(
        (run.as_str(), exit.code, exit.signal, tail.as_str()),
        (id.as_str(), Some(0), None, "")
    );
    let kinds: Vec<String> = t.lines_now().iter().map(|l| kind(l)).collect();
    assert_eq!(
        kinds,
        [
            "control_response",
            "system/init",
            "assistant",
            "result/success",
            "control_response"
        ]
    );
    assert_eq!(t.repo.get(&id).unwrap().unwrap().out_offset, 1220);

    // From where the TypeScript server had got to (all of it): nothing more, and the exit.
    let row = t.repo.get(&id).unwrap().unwrap();
    t.follower.follow(row);
    let (_, _, exit, _) = t.exited().await;
    assert_eq!(exit.code, Some(0));
    assert!(t.lines_now().is_empty());
}

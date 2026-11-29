//! An ACP config's models (AcpQueriesLive.test.ts): what `acp-run --list-models` prints read as the board's models,
//! and `AcpQueries` against a stand-in launcher (a shell script that records what it was given and prints the
//! listing): the spec in a fresh folder, the config's command line and home, the 10 minutes it keeps them, and why
//! they can't be listed.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use huntaway_agents::acp::queries::{AcpQueries, MODELS_FOR, models_from_listing, sign_in_reason};
use huntaway_protocol::contracts::AgentModel;
use huntaway_store::rows::agent_config::AgentConfigRow;
use huntaway_store::rows::json::Agent;
use serde_json::{Value, json};

fn config(command: Option<&str>) -> AgentConfigRow {
    AgentConfigRow {
        id: "g".into(),
        name: "Gemini".into(),
        config_dir: "~/.gemini-work".into(),
        created_at: "2026-11-21T00:00:00.000Z".into(),
        agent: Agent::Acp,
        show_usage: false,
        restart_window: false,
        api_url: None,
        api_key: None,
        management_key: None,
        command: command.map(str::to_owned),
    }
}

const LISTING: &str = r#"{"models":[{"id":"gemini-3-pro","name":"Gemini 3 Pro","description":"The smartest"},{"id":"gemini-3-flash","name":"Gemini 3 Flash","description":null}],"current":"gemini-3-flash","efforts":["low","high"],"default_effort":"high"}"#;

fn models() -> Vec<AgentModel> {
    serde_json::from_value(json!([
        {"id": "gemini-3-pro", "name": "Gemini 3 Pro", "description": "The smartest", "is_default": false, "efforts": ["low", "high"], "default_effort": "high"},
        {"id": "gemini-3-flash", "name": "Gemini 3 Flash", "description": null, "is_default": true, "efforts": ["low", "high"], "default_effort": "high"},
    ]))
    .unwrap()
}

/// A launcher that records its arguments, its folder, GEMINI_HOME and the spec it was given in `<dir>/seen`, then
/// prints `out` and exits `code` (after `sleep`, if any).
fn launcher(dir: &Path, out: &str, code: i32, sleep: Option<u32>) -> String {
    let d = dir.display();
    let pause = sleep.map_or(String::new(), |s| format!("sleep {s}\n"));
    let script = format!(
        "#!/bin/sh\n{{ for a in \"$@\"; do printf '%s\\n' \"[$a]\"; done; echo \"cwd=$(pwd)\"; echo \"home=$GEMINI_HOME\"; cat \"$3\"; echo; }} >> {d}/seen\n{pause}printf '%s\\n' '{out}'\necho \"stderr says why\" >&2\nexit {code}\n"
    );
    let path = dir.join("huntaway");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_string_lossy().into_owned()
}

fn queries(exe: Option<String>, tmp: &Path) -> AcpQueries {
    AcpQueries::new(
        exe,
        tmp.to_path_buf(),
        "/home/me".into(),
        vec![("HUNTAWAY_PORT".into(), None)],
    )
}

#[test]
fn reads_the_listing_as_the_configs_models_the_current_one_the_default() {
    assert_eq!(
        models_from_listing(&format!("\n{LISTING}\n")),
        Some(models())
    );
    assert_eq!(
        models_from_listing(
            r#"noise
{"models":[],"current":null,"efforts":[],"default_effort":null}"#
        ),
        Some(vec![])
    );
    assert_eq!(models_from_listing(r#"{"models":"no"}"#), None);
    assert_eq!(models_from_listing(""), None);
}

#[test]
fn says_how_to_sign_in_antigravitys_way_or_a_custom_agents() {
    assert!(sign_in_reason(None).contains("sign in by running `agy` once"));
    assert!(sign_in_reason(Some("agy acp")).contains("`agy`"));
    assert!(sign_in_reason(Some("my-agent --acp")).contains("my-agent isn't signed in"));
}

#[tokio::test]
async fn asks_the_launcher_with_a_spec_in_a_fresh_folder_and_keeps_the_models_10_minutes() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let exe = launcher(dir.path(), LISTING, 0, None);
    let q = queries(Some(exe), tmp.path());
    let cfg = config(Some("agy acp --verbose"));
    assert_eq!(q.models(&cfg).await, Ok(models()));
    // Kept: asked once.
    assert_eq!(q.models(&cfg).await, Ok(models()));
    let seen = std::fs::read_to_string(dir.path().join("seen")).unwrap();
    let seen: Vec<&str> = seen.trim().split('\n').collect();
    assert_eq!(&seen[..2], ["[acp-run]", "[--list-models]"]);
    let cwd = seen[3].strip_prefix("cwd=").unwrap();
    assert_eq!(seen[2], format!("[{cwd}/spec.json]"));
    assert!(
        cwd.starts_with(&format!("{}/huntaway-acp-", tmp.path().display())),
        "{cwd}"
    );
    assert_eq!(seen[4], "home=/home/me/.gemini-work");
    let spec: Value = serde_json::from_str(seen[5]).unwrap();
    assert_eq!(
        seen[5],
        json!({
            "cwd": cwd,
            "program": "agy",
            "args": ["acp", "--verbose"],
            "session_id": null,
            "model": null,
            "effort": null,
            "mode": "default",
            "system_prompt": "",
            "input": false,
            "requests_on_output": false,
            "mcp_servers": [],
        })
        .to_string(),
        "{spec}"
    );
    assert_eq!(seen.len(), 6, "asked once");
    assert!(!Path::new(cwd).exists(), "its folder goes");

    // Another config (or the same with another command line) is asked on its own.
    assert_eq!(q.models(&config(None)).await, Ok(models()));
    let seen = std::fs::read_to_string(dir.path().join("seen")).unwrap();
    assert_eq!(seen.trim().split('\n').count(), 12);

    // Ten minutes on, it is asked again.
    tokio::time::pause();
    tokio::time::advance(MODELS_FOR + Duration::from_secs(1)).await;
    tokio::time::resume();
    assert_eq!(q.models(&cfg).await, Ok(models()));
    let seen = std::fs::read_to_string(dir.path().join("seen")).unwrap();
    assert_eq!(seen.trim().split('\n').count(), 18);
}

#[tokio::test]
async fn a_sign_in_a_failure_a_listing_that_doesnt_read_and_no_launcher_are_unavailable() {
    let tmp = tempfile::tempdir().unwrap();
    let reason = |out: &'static str, code: i32| {
        let tmp = tmp.path().to_path_buf();
        async move {
            let dir = tempfile::tempdir().unwrap();
            let exe = launcher(dir.path(), out, code, None);
            queries(Some(exe), &tmp)
                .models(&config(None))
                .await
                .unwrap_err()
        }
    };
    assert!(
        reason("", 3)
            .await
            .contains("sign in by running `agy` once")
    );
    assert_eq!(reason("", 1).await, "stderr says why");
    assert_eq!(reason("nope", 0).await, "the agent's models didn't read");
    let none = queries(None, tmp.path())
        .models(&config(None))
        .await
        .unwrap_err();
    assert!(none.contains("launcher"), "{none}");
    // Nothing is left of the folders it asked in.
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
}

#[tokio::test(start_paused = true)]
async fn an_agent_that_doesnt_answer_in_30_seconds_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let exe = launcher(dir.path(), LISTING, 0, Some(600));
    let e = queries(Some(exe), tmp.path())
        .models(&config(None))
        .await
        .unwrap_err();
    assert_eq!(e, "timed out after 30s");
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
}

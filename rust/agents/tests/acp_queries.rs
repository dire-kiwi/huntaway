//! An ACP config's models (AcpQueriesLive.test.ts): what `acp-run --list-models` prints read as the board's models,
//! and `AcpQueries` against a stand-in launcher (a shell script that records what it was given and prints the
//! listing): the spec in a fresh folder, the config's command line and home, the 10 minutes it keeps them, and why
//! they can't be listed; and an Antigravity config's plan limits (HE-150) against a stand-in `agy`: the account it is
//! asked about, the home that goes with its copy of the sign-in, and why they can't be read.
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
    huntaway_platform::proc::write_executable(&path, script).unwrap();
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

/// What `agy usage --json` (1.5.25) printed, without its descriptions.
const USAGE: &str = r#"{"conversation_id":"","status":"SUCCESS","num_turns":0,"command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.9860857725143433,"reset_time":"2026-12-14T03:03:12Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.9443432688713074,"reset_time":"2026-12-07T08:03:12Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;

fn limits() -> Value {
    json!([
        {"id": "gemini-5h", "label": "Gemini · 5-hour", "group": "Gemini", "percent": 5.6, "resets_at": "2026-12-07T08:03:12Z"},
        {"id": "gemini-weekly", "label": "Gemini · Weekly", "group": "Gemini", "percent": 1.4, "resets_at": "2026-12-14T03:03:12Z"},
        {"id": "3p-5h", "label": "Claude and GPT · 5-hour", "group": "Claude and GPT", "percent": 0, "resets_at": null},
        {"id": "3p-weekly", "label": "Claude and GPT · Weekly", "group": "Claude and GPT", "percent": 0, "resets_at": null},
    ])
}

/// An `agy` in `dir` that records its arguments, its HOME (and who can read it) and the sign-in it finds there in
/// `<dir>/seen`: the command line that runs it.
fn agy(dir: &Path, out: &str, err: &str, code: i32) -> String {
    let d = dir.display();
    let script = format!(
        "#!/bin/sh\n{{ echo \"$*\"; echo \"$HOME\"; cat \"$HOME/.gemini/antigravity-cli/antigravity-oauth-token\" 2>/dev/null || echo none; stat -c %a \"$(pwd)\"; echo \"$AGY_CLI_DISABLE_AUTO_UPDATE\"; }} > {d}/seen\nprintf '%s\\n' '{out}'\nprintf '%s\\n' '{err}' >&2\nexit {code}\n"
    );
    huntaway_platform::proc::write_executable(&dir.join("agy"), script).unwrap();
    format!("{d}/agy acp --verbose")
}

#[tokio::test]
async fn asks_agy_usage_about_the_account_of_the_configs_folder_in_a_home_that_goes() {
    let temp = tempfile::tempdir().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let command = agy(dir, USAGE, "", 0);
    let q = AcpQueries::new(None, tmp.path().to_path_buf(), dir.to_path_buf(), vec![]);
    // The home it was asked with, and the sign-in found there.
    let ask = async |config_dir: &str| {
        let cfg = AgentConfigRow {
            config_dir: config_dir.into(),
            ..config(Some(&command))
        };
        let got = q.limits(&cfg).await.unwrap();
        let text = serde_json::to_string(&got).unwrap();
        assert_eq!(text, limits().to_string());
        let seen = std::fs::read_to_string(dir.join("seen")).unwrap();
        let seen: Vec<&str> = seen.lines().collect();
        assert_eq!(seen[0], "usage --json");
        assert_eq!(&seen[3..], ["700", "true"], "only the user's, no update");
        (seen[1].to_owned(), seen[2].to_owned())
    };
    let sign_in = |folder: &str, token: &str| {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        std::fs::write(dir.join(folder).join("antigravity-oauth-token"), token).unwrap();
    };
    sign_in("work/antigravity-acp", "work-token\n");
    let (home, token) = ask("~/work").await;
    assert_eq!(token, "work-token");
    assert!(
        home.starts_with(&format!("{}/huntaway-agy-", tmp.path().display())),
        "{home}"
    );
    assert!(!Path::new(&home).exists(), "the copy goes");
    // The CLI's own sign-in, when the folder has no ACP server's.
    sign_in("cli/antigravity-cli", "cli-token\n");
    assert_eq!(ask("~/cli/").await.1, "cli-token");
    // A folder that isn't signed in is never asked about with the user's own sign-in.
    sign_in(".gemini/antigravity-cli", "own-token\n");
    if !cfg!(target_os = "macos") {
        assert_eq!(ask("~/other").await.1, "none");
    }
    // The agent's own folder is the user's: its home isn't changed.
    let (environment, _) = ask("").await;
    assert_eq!(environment, std::env::var("HOME").unwrap_or_default());
    assert_eq!(ask("~/.gemini/").await.0, environment);
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn says_why_an_accounts_limits_cant_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    let q = AcpQueries::new(None, tmp.path().to_path_buf(), "/home/me".into(), vec![]);
    let why = async |out: &str, err: &str, code: i32| {
        let dir = tempfile::tempdir().unwrap();
        let command = agy(dir.path(), out, err, code);
        q.limits(&config(Some(&command))).await.unwrap_err()
    };
    let signed_out = why(
        "",
        "Error: Please sign in to view account usage. Launch the CLI without arguments to sign in.",
        1,
    )
    .await;
    assert!(signed_out.contains("isn't signed in"), "{signed_out}");
    let old = why("", "Error: unexpected argument \"usage\".", 2).await;
    assert!(old.contains("1.5.22"), "{old}");
    assert_eq!(why("", "Error: no network", 1).await, "Error: no network");
    assert_eq!(why("", "", 4).await, "agy usage exited with 4");
    assert_eq!(why("{}", "", 0).await, "Antigravity's limits didn't read");
    let other = q.limits(&config(Some("my-agent --acp"))).await.unwrap_err();
    assert_eq!(other, "Only Antigravity's limits can be read");
}

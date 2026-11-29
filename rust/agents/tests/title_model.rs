//! agents/TitleModel.test.ts: the live model call against a stand-in `claude` (a shell script): its arguments, input,
//! folder and environment, and how its output is read. No model is called.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use huntaway_agents::titles::model::{ClaudeTitleModel, TitleModel};
use huntaway_store::rows::agent_config::AgentConfigRow;
use huntaway_store::rows::json::Agent;

fn config(f: impl FnOnce(&mut AgentConfigRow)) -> AgentConfigRow {
    let mut c = AgentConfigRow::new("c", "c", "~/.claude-work", "2026-11-12T00:00:00.000Z");
    f(&mut c);
    c
}

/// A `claude` that records what it was given in `<dir>/seen` and prints `out`, exiting with `code`.
fn with_claude(out: &str, code: i32) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().display();
    let script = format!(
        "#!/bin/sh\n{{ for a in \"$@\"; do printf '%s\\n' \"[$a]\"; done; echo \"cwd=$(pwd)\"; echo \"dir=$CLAUDE_CONFIG_DIR\"; echo \"in=$(cat)\"; }} > {d}/seen\nprintf '%s' '{out}'\nexit {code}\n"
    );
    let bin = dir.path().join("claude");
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

fn model(bin: &Path, data: &Path) -> ClaudeTitleModel {
    ClaudeTitleModel::new(
        bin.display().to_string(),
        data.to_owned(),
        PathBuf::from("/home/someone"),
        vec![],
    )
}

#[tokio::test]
async fn asks_haiku_through_claude_p_in_the_data_folder_with_the_configs_folder_and_reads_its_result()
 {
    let dir = with_claude(
        r#"{"type":"result","is_error":false,"result":"Fix login.","modelUsage":{"claude-haiku-5-5":{"inputTokens":2,"outputTokens":7,"costUSD":0.0002}}}"#,
        0,
    );
    let data = tempfile::tempdir().unwrap();
    let cfg = config(|_| {});
    let answer = model(&dir.path().join("claude"), data.path())
        .ask(Some(&cfg), "the system prompt", "<task>\nx\n</task>")
        .await;
    assert_eq!(answer.reply, Ok("Fix login.".into()));
    assert_eq!(answer.spent.unwrap().models["claude-haiku-5-5"].output, 7.0);
    let seen = std::fs::read_to_string(dir.path().join("seen")).unwrap();
    let seen: Vec<&str> = seen.split('\n').collect();
    assert_eq!(
        seen[..12],
        [
            "[-p]",
            "[--model]",
            "[haiku]",
            "[--output-format]",
            "[json]",
            "[--tools]",
            "[]",
            "[--strict-mcp-config]",
            "[--no-session-persistence]",
            "[--disable-slash-commands]",
            "[--system-prompt]",
            "[the system prompt]",
        ]
    );
    assert!(
        seen[12].starts_with("cwd=") && seen[12].ends_with(&data.path().display().to_string()),
        "{}",
        seen[12]
    );
    assert!(
        seen[13].starts_with("dir=") && seen[13].ends_with("/.claude-work"),
        "{}",
        seen[13]
    );
    assert_eq!(seen[14], "in=<task>");
}

#[tokio::test]
async fn an_error_a_failed_exit_or_output_that_isnt_a_result_fails_the_call_keeping_what_it_used() {
    let data = tempfile::tempdir().unwrap();
    let failed = with_claude(
        r#"{"type":"result","is_error":true,"result":"Not logged in","modelUsage":{}}"#,
        0,
    );
    let answer = model(&failed.path().join("claude"), data.path())
        .ask(None, "s", "i")
        .await;
    assert_eq!(answer.reply, Err("claude failed: Not logged in".into()));
    assert!(answer.spent.is_some());

    let exited = with_claude("nope", 3);
    let answer = model(&exited.path().join("claude"), data.path())
        .ask(None, "s", "i")
        .await;
    assert_eq!(
        (answer.reply, answer.spent),
        (Err("claude exited with exit status: 3: ".into()), None)
    );

    let not_result = with_claude(r#"{"type":"assistant"}"#, 0);
    let m = model(&not_result.path().join("claude"), data.path());
    let answer = m.ask(None, "s", "i").await;
    assert_eq!(answer.reply, Err("claude's reply isn't a result".into()));
    // A Codex config's title is Codex's, which isn't here: claude is not called.
    std::fs::remove_file(not_result.path().join("seen")).unwrap();
    let codex = config(|c| c.agent = Agent::Codex);
    assert!(m.ask(Some(&codex), "s", "i").await.reply.is_err());
    assert!(!not_result.path().join("seen").exists());

    // HE-69: an ACP config's is Claude Code's, in its default folder, as with no config.
    let acp_bin = with_claude(
        r#"{"type":"result","is_error":false,"result":"From Claude."}"#,
        0,
    );
    let acp = config(|c| {
        c.agent = Agent::Acp;
        c.config_dir = "~/.gemini-work".into();
    });
    let answer = model(&acp_bin.path().join("claude"), data.path())
        .ask(Some(&acp), "s", "i")
        .await;
    assert_eq!(answer.reply, Ok("From Claude.".into()));
    assert!(
        !std::fs::read_to_string(acp_bin.path().join("seen"))
            .unwrap()
            .contains("gemini")
    );
}

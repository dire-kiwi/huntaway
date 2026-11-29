//! The Claude driver's launch written to a run folder, against what a TypeScript test server (`--seed --fake-claude`)
//! wrote for task TES-1's first run (tests/fixtures/ts-claude-launch, its checkout's path as `/checkout` and the home
//! folder's as `/home/me`): given the facts that run had (read from its own files where they are only there: the
//! board server's manifest, the prompt and its id, the system prompt, the run's MCP secret), `claude_launch` and
//! `RunDir::prepare` write `spec.json`, `mcp.json`, `mcp-run.json`, `prompt`, `system-prompt.md` and `awaited` byte for
//! byte as the TypeScript server did.

mod common;

use std::path::Path;

use common::TestRuns;
use huntaway_agents::claude::launch::{ClaudeLaunchInput, claude_launch};
use serde_json::{Value, json};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/ts-claude-launch"
);
const DATA: &str = "/tmp/ha-6920198a/8d5dc0aa61df/huntaway-test-CDyq8p";
const RUN: &str = "613b9e49-3885-4b57-91df-4a7d6575960b";

fn fixture(name: &str) -> String {
    std::fs::read_to_string(Path::new(FIXTURES).join(name)).unwrap()
}

#[test]
fn a_tasks_first_run_is_written_as_the_typescript_server_wrote_it() {
    let prompt = fixture("prompt");
    let mut lines = prompt.lines();
    let init: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    let user: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    let mcp: Value = serde_json::from_str(&fixture("mcp.json")).unwrap();
    let auth = mcp["mcpServers"]["gh"]["headers"]["Authorization"]
        .as_str()
        .unwrap();
    let run_dir = format!("{DATA}/runs/{RUN}");
    let input: ClaudeLaunchInput = serde_json::from_value(json!({
        "run": RUN, "runDir": run_dir, "kind": "prompt",
        "task": {"id": "4c5783d2-5b99-4d32-9c2a-03dd892a5f43", "kind": "task", "merging": false, "session_id": null},
        "cwd": format!("{DATA}/repo"), "program": "/checkout/packages/testing/bin/fake-claude",
        "exe": "/checkout/apps/server/bin/huntaway", "home": "/home/me",
        "configDir": "/home/me/.claude-personal", "apiEnv": [], "telemetryEnv": [],
        "tmp": format!("{DATA}/tmp/ha-f5012663/4c5783d25b99"), "resumeAt": null,
        "model": "haiku", "effort": null, "permissionMode": "default", "rules": null,
        "tools": {"skills_dir": null, "mcp_servers": {}, "allowed": [], "disallowed": []},
        "served": {"gh": true, "desktop": false, "spaces": false, "browser": true,
                   "plugins": [{"name": "docs", "preApproved": true}]},
        "githubAccount": null, "addDirs": [], "attachmentDirs": [],
        "prompt": user["message"]["content"], "promptId": user["uuid"],
        "systemPrompt": fixture("system-prompt.md"),
        "mcp": {"url": format!("http://127.0.0.1:35511/api/mcp/{RUN}/"),
                "secret": auth.strip_prefix("Bearer ").unwrap(),
                "manifest": init["request"]["sdkMcpServerManifests"]["huntaway"]},
    }))
    .unwrap();
    let spec = claude_launch(&input);
    let t = TestRuns::new();
    t.dir.prepare(RUN, &spec.launch()).unwrap();
    let folder = t.dir.folder(RUN);
    for file in [
        "spec.json",
        "mcp.json",
        "mcp-run.json",
        "prompt",
        "system-prompt.md",
        "awaited",
    ] {
        let ours = std::fs::read_to_string(folder.file(file)).unwrap();
        assert_eq!(ours, fixture(file), "{file}");
    }
    // What the shim is given besides: the program and the environment the run adds.
    let env: Vec<(&str, &str)> = spec
        .env
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(
        env,
        [
            ("MCP_TOOL_TIMEOUT", "86400000"),
            ("CLAUDE_CODE_ENABLE_TODO_TOOLS", "1"),
            ("CLAUDE_CODE_ENABLE_TASKS", "0"),
            ("TMPDIR", &*format!("{DATA}/tmp/ha-f5012663/4c5783d25b99")),
            ("HUNTAWAY_TASK_ID", "4c5783d2-5b99-4d32-9c2a-03dd892a5f43"),
            ("CLAUDE_CONFIG_DIR", "/home/me/.claude-personal"),
        ]
    );
}

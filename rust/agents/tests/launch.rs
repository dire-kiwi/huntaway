//! `claude_launch` against the TypeScript's `claudeLaunch` for the same input (tests/fixtures/launch.json: the 13 cases
//! recorded from the old server, launch.test.ts's other scenarios, and a few more): the arguments and environment in
//! order, spec.json's fields, the prompt bytes, and mcp.json's and mcp-run.json's JSON, key order included.

mod common;

use common::{fixture, same};
use huntaway_agents::claude::launch::{ClaudeLaunchInput, claude_launch, mcp_run_json};
use serde_json::Value;

#[test]
fn every_launch_is_the_typescripts() {
    let cases = fixture("launch.json");
    let cases = cases.as_array().unwrap();
    assert_eq!(cases.len(), 30);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let input: ClaudeLaunchInput = serde_json::from_value(case["input"].clone())
            .unwrap_or_else(|e| panic!("{name}: the input reads: {e}"));
        let spec = claude_launch(&input);
        let want = &case["expected"];
        same(&spec.program, &want["program"], name);
        same(&spec.args, &want["args"], &format!("{name}: args"));
        same(&spec.env, &want["env"], &format!("{name}: env"));
        same(&spec.cwd, &want["cwd"], name);
        same(&spec.config_dir, &want["configDir"], name);
        same(&spec.prompt, &want["prompt"], &format!("{name}: prompt"));
        same(&spec.input, &want["input"], name);
        same(&spec.prompt_id, &want["promptId"], name);
        same(&spec.system_prompt, &want["systemPrompt"], name);
        same(
            &spec.mcp_servers,
            &want["mcpServers"],
            &format!("{name}: mcp.json"),
        );
        let run = spec
            .mcp_run
            .as_ref()
            .map(mcp_run_json)
            .unwrap_or(Value::Null);
        same(&run, &want["mcpRun"], &format!("{name}: mcp-run.json"));
        // What the run's folder is prepared with is the spec's.
        let launch = spec.launch();
        assert_eq!(
            (launch.args, launch.cwd, launch.config_dir),
            (spec.args.clone(), spec.cwd.clone(), spec.config_dir.clone())
        );
    }
}

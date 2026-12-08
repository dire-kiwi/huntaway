//! The built-in servers, and `images` (HE-148), as the Rust host registers them: `tools/list` the TypeScript's recorded listings, byte for
//! byte, in their order, for each caller's audience; `initialize` with each server's name and instructions.

use std::path::Path;
use std::sync::Arc;

use huntaway_board::Areas;
use huntaway_mcp::builtin;
use huntaway_mcp::images::model::{ImageModel, ModelConfig};
use huntaway_mcp::images::{Images, tools};
use huntaway_mcp::servers::McpServers;
use huntaway_mcp::tool::Audience;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_prompts::texts::server_info;
use huntaway_prompts::tools::{TOOLS_JSON, servers};
use huntaway_runs::task_tmp::TaskTmp;
use huntaway_store::datadir::DataDir;
use serde_json::{Value, json};

fn registered() -> McpServers {
    let s = McpServers::new("9.9.9");
    let db = Arc::new(Db::memory(Arc::new(Events::new())));
    builtin::register(&s, db.clone());
    let none = Path::new("/nowhere");
    let areas = Areas::new(db.clone(), DataDir::at(none), none.into(), true);
    let model = ImageModel::new(
        ModelConfig {
            exe: None,
            no_agents: true,
            antigravity_bin: "/nowhere/agy".into(),
            path: String::new(),
            home: none.into(),
            tmp_dir: none.into(),
            agent_env: vec![],
        },
        db.clone(),
    );
    let tmp = TaskTmp::new(db, none, None, none);
    tools::register(&s, &Arc::new(Images::new(Arc::new(areas), model, tmp)));
    s
}

#[test]
fn tools_list_is_the_typescripts_for_every_server_and_audience() {
    let s = registered();
    let recorded: Value = serde_json::from_str(TOOLS_JSON).unwrap();
    for (i, server) in servers().iter().enumerate() {
        let all: Vec<&Value> = recorded[i]["tools"].as_array().unwrap().iter().collect();
        for audience in [Audience::Thread, Audience::Review, Audience::Learning] {
            let want: Vec<String> = all
                .iter()
                .filter(|t| {
                    let m = &t["meta"];
                    let yes = |k: &str| m[k] == json!(true);
                    server.server != "huntaway"
                        || match audience {
                            Audience::Review => yes("for_reviewers"),
                            Audience::Learning => !yes("reviewers_only"),
                            Audience::Thread => !yes("reviewers_only") && !yes("learning_only"),
                        }
                })
                .map(|t| t["listed"].to_string())
                .collect();
            let got: Vec<String> = s
                .tools(&server.server, audience)
                .iter()
                .map(huntaway_mcp::js::stringify)
                .collect();
            assert_eq!(got, want, "{} for {audience:?}", server.server);
        }
    }
    // A reviewer gets the board's reads, `wait` and `submit_review`; a learning thread its own tools too.
    let names = |a| {
        s.tools("huntaway", a)
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert!(
        names(Audience::Review).contains(&"submit_review".into())
            && !names(Audience::Review).contains(&"create_task".into())
    );
    assert!(
        names(Audience::Learning).contains(&"quiz_ask".into())
            && !names(Audience::Thread).contains(&"quiz_ask".into())
    );
    assert!(!names(Audience::Thread).contains(&"submit_review".into()));
}

#[test]
fn initialize_says_which_server_it_is() {
    let s = registered();
    for (server, name) in [
        ("huntaway", "huntaway"),
        ("gh", "huntaway-gh"),
        ("desktop", "huntaway-desktop"),
        ("spaces", "huntaway-spaces"),
        ("browser", "huntaway-browser"),
    ] {
        let r = s.initialize_result(server, "2025-06-18", None);
        assert_eq!(
            r,
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": name, "version": "9.9.9"},
                "instructions": server_info::server_info(server).unwrap().1,
            })
        );
        // Keys in the TypeScript's order.
        assert!(huntaway_mcp::js::stringify(&r).starts_with(
            r#"{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo""#
        ));
    }
    let gh = s.initialize_result("gh", "x", Some("octocat"));
    assert!(
        gh["instructions"]
            .as_str()
            .unwrap()
            .ends_with(" They act as the GitHub account octocat.")
    );
    // Methods that call nothing, and the rest.
    let answer = |m: &str| s.answer("gh", Audience::Thread, &json!(1), m, &json!({}), None);
    assert_eq!(
        answer("initialize")["result"]["protocolVersion"],
        "2025-06-18"
    );
    assert_eq!(
        answer("ping"),
        json!({"jsonrpc": "2.0", "id": 1, "result": {}})
    );
    assert_eq!(
        answer("resources/list"),
        json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32601, "message": "method not found: resources/list"}})
    );
}

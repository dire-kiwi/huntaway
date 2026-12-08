//! What the composition root gives the agents' prompts and menus: the stack threads (HE-105), so a level's run is told of
//! its stack's own thread, which is made for it; and Codex's queries, so a Codex task's `/` menu lists the skills its
//! Codex finds (apps/server/src/agents/Prompts.ts `stackLevelFor`, AgentTools.ts `taskSkills`). The runs and flow areas
//! are built as `main.rs` builds them; no agent runs, and the Codex is rust/testing's or packages/testing's fake.

use std::sync::Arc;

use huntaway_agents::prompts::RunTold;
use huntaway_platform::DataDir;
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::identity::Identity;
use huntaway_protocol::envelope::{Exit, Request};
use huntaway_server::board::Board;
use huntaway_server::rpc::{Reply, Server};
use huntaway_server::runs_area::RunsArea;
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::json::Agent;
use huntaway_store::rows::profile::{self, ProfileRow};
use serde_json::{Value, json};

const AT: &str = "2026-11-30T00:00:00.000Z";

struct Host {
    server: Arc<Server>,
    runs: Arc<RunsArea>,
    project: String,
    _dir: tempfile::TempDir,
}

/// A server with its runs and flow areas, a Codex config `cx` whose program is `codex` (none by default), and a project
/// `SH` on a plain folder.
async fn host(codex: Option<String>) -> Host {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let mut config = ServerConfig::test(&root);
    if let Some(codex) = codex {
        config.codex_bin = codex;
    }
    let data = DataDir::at(&root);
    let identity = Identity::load(&data, &config).unwrap();
    let events = Arc::new(Events::new());
    let db = Arc::new(Db::memory(events.clone()));
    db.tx(|tx| {
        profile::insert(tx, &ProfileRow::new("p-1", "p", AT))?;
        let mut codex = AgentConfigRow::new("cx", "Codex", "~/.codex-test", AT);
        codex.agent = Agent::Codex;
        agent_config::insert(tx, &codex)
    })
    .unwrap();
    let board = Board::new(db.clone(), None);
    let server = Arc::new(Server::new(config, identity, db.clone(), board, events));
    let mcp = huntaway_mcp::Mcp::new(huntaway_mcp::calls::Parts {
        db,
        dirs: Arc::new(huntaway_runs::dir::RunDir::new(&data, "test")),
        servers: Arc::new(huntaway_mcp::servers::McpServers::new("test")),
        hooks: Arc::new(huntaway_mcp::hooks::PermissionHooks {
            permissions: server.permissions.clone(),
        }),
        rules: Arc::new(huntaway_mcp::hooks::ApprovalRulesOf {
            rules: server.approval_rules.clone(),
        }),
        host_id: server.identity.host_id.clone(),
        host_name: server.identity.host_name.clone(),
    });
    let runs = Arc::new(RunsArea::new(&server, &mcp));
    server.set_runs(runs.clone());
    server.set_flow(huntaway_server::flow_area::build(&server, &runs));
    let mut h = Host {
        server,
        runs,
        project: String::new(),
        _dir: dir,
    };
    let project = h
        .call(
            "projects.create",
            json!({ "project": { "profile_id": "p-1", "name": "Shop", "key": "SH", "repo_path": repo } }),
        )
        .await;
    h.project = project["id"].as_str().unwrap().to_owned();
    h
}

impl Host {
    async fn call(&self, tag: &str, payload: Value) -> Value {
        let request: Request = serde_json::from_value(json!({
            "_tag": "Request", "id": "1", "tag": tag, "payload": payload, "headers": []
        }))
        .unwrap();
        let headers = vec![("authorization".to_owned(), "Bearer test-token".to_owned())];
        match self.server.dispatch(&request, headers).await {
            Reply::Exit(Exit::Success { value }) => value.unwrap_or(Value::Null),
            Reply::Exit(other) => panic!("{tag}: {other:?}"),
            _ => panic!("{tag} streamed"),
        }
    }

    async fn task(&self, title: &str, more: &str) -> String {
        let task = json!({ "project_id": self.project, "title": title });
        let t = self.call("tasks.create", json!({ "task": task })).await;
        let id = t["id"].as_str().unwrap().to_owned();
        if !more.is_empty() {
            self.sql(&format!("UPDATE tasks SET {more} WHERE id = '{id}'"));
        }
        id
    }

    fn sql(&self, sql: &str) {
        self.server.db.tx(|tx| tx.execute(sql, [])).unwrap();
    }

    async fn told(&self, id: &str) -> String {
        self.runs
            .prompts
            .system(id, &RunTold::default())
            .await
            .unwrap()
    }
}

fn on(below: &str, branch: &str) -> String {
    format!(
        "start_from = '{{\"type\":\"task\",\"task_id\":\"{below}\"}}', branch = '{branch}', base_branch = 'ia/below'"
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_levels_run_is_told_of_its_stacks_thread_which_is_told_of_the_stack() {
    let h = host(None).await;
    let a = h.task("Sign-in", "branch = 'ia/a'").await;
    let b = h.task("Admin portal", &on(&a, "ia/b")).await;
    let c = h.task("Word import", &on(&b, "ia/c")).await;
    let says = "of 3 of a stack (\"Sign-in\"), whose own thread, SH-4, manages the stack";
    let told = h.told(&b).await;
    assert!(told.contains(&format!("level 2 {says}")), "{told}");
    // Its level below merged, it's told it's stacked no more, and that it's in the stack all the same.
    h.sql(&format!(
        "UPDATE tasks SET status = 'done', resolution = 'done' WHERE id = '{a}'"
    ));
    let told = h.told(&b).await;
    assert!(told.contains(&format!("level 2 {says}")), "{told}");
    assert!(!told.contains("`ia/below`"), "{told}");
    // The thread its first run had made is the one the Stack card opens.
    let thread = h.call("tasks.stackThread", json!({ "id": c })).await;
    assert_eq!(thread["key"], "SH-4");
    let told = h.told(thread["id"].as_str().unwrap()).await;
    for line in [
        format!("\n1. SH-1 [merged] Sign-in (id {a})\n   branch `ia/a`"),
        format!("\n2. SH-2 [todo] Admin portal (id {b}), lands after SH-1\n   branch `ia/b`"),
        format!("\n3. SH-3 [todo] Word import (id {c}), lands after SH-2\n   branch `ia/c`"),
    ] {
        assert!(told.contains(&line), "no {line:?} in {told}");
    }
}

/// The fake Codex: rust/testing's, else packages/testing's, which needs node. None without either.
fn fake_codex() -> Option<String> {
    let bin = if huntaway_testing::rust_fakes() {
        huntaway_testing::bin("fake-codex")?
    } else {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/testing/bin/fake-codex")
            .canonicalize()
            .ok()?
    };
    Some(bin.display().to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_tasks_menu_lists_its_codexs_skills_beside_the_boards() {
    let Some(codex) = fake_codex() else {
        eprintln!("skipped: no fake Codex (cargo build -p huntaway-testing)");
        return;
    };
    // With no Codex to ask, the board's alone.
    for (codex, found) in [
        (
            Some(codex),
            json!([["fake-skill", "Fake"], ["own", "The board's."]]),
        ),
        (None, json!([["own", "The board's."]])),
    ] {
        let h = host(codex).await;
        h.server
            .agent_tools
            .add_skill(
                Some(&h.project),
                &serde_json::from_value(
                    json!({ "content": "---\nname: own\ndescription: The board's.\n---\nDo it." }),
                )
                .unwrap(),
            )
            .unwrap();
        let t = h.task("Pay", "claude_config_id = 'cx'").await;
        let menu = h.call("tasks.skills", json!({ "id": t })).await;
        assert_eq!(menu["agent"], "codex");
        let skills: Vec<Value> = menu["skills"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| json!([s["name"], s["description"]]))
            .collect();
        assert_eq!(json!(skills), found);
    }
}

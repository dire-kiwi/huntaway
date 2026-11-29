//! apps/server/src/spaces/{Spaces,SpacesTools}.test.ts: Spaces over `fake-docker` (this crate's binary, which keeps its
//! containers in a folder) and a fake spacesd on 127.0.0.1 (its health check, a viewer ticket and the driver's
//! `/mcp`), and the `spaces` server as a run calls it, through the dispatcher. Never this machine's Docker. The user's
//! answers to the tools that ask for themselves come from a scripted `McpHooks` (the prompts are `Permissions`' own,
//! tested in huntaway-runs).

mod support;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;
use huntaway_machine::spaces::sign_ins::{SignInTab, SignIns};
use huntaway_machine::spaces::teleport::crypto::{V10_PASSWORD, derive_key};
use huntaway_machine::spaces::teleport::{Keyring, Teleport};
use huntaway_machine::spaces::tools::{self, SpacesTools};
use huntaway_machine::spaces::{Spaces, SpacesParts, containers::NAME_PREFIX};
use huntaway_mcp::Run;
use huntaway_mcp::calls::{CallInput, Parts, ToolCalls};
use huntaway_mcp::hooks::{McpHooks, NoRules};
use huntaway_mcp::jsonrpc::call_result;
use huntaway_mcp::servers::McpServers;
use huntaway_mcp::tool::{Audience, Caller, ToolError};
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{NewSignIn, NewSpace, SpaceState};
use huntaway_protocol::errors::RpcError;
use huntaway_runs::dir::RunDir;
use huntaway_runs::repo::RunRepo;
use huntaway_runs::{NewRun, RunKind, RunPhase};
use serde_json::{Value, json};
use support::docker::FakeDocker;
use support::spacesd::FakeSpacesd;

const AT: &str = "2026-11-12T00:00:00.000Z";

/// No keyring: a test never asks this machine's.
struct NoKeyring;

impl Keyring for NoKeyring {
    fn lookup<'a>(&'a self, _application: &'a str) -> BoxFuture<'a, Option<String>> {
        Box::pin(async { None })
    }
}

/// The user's answers, in order, to the tools that ask (None denies; Some allows, with the input as asked when null,
/// else with this input); and what they were asked.
#[derive(Default)]
struct Asked {
    answers: Mutex<VecDeque<Option<Value>>>,
    asked: Mutex<Vec<(String, Value)>>,
}

impl McpHooks for Asked {
    fn call_made<'a>(&'a self, _caller: &'a Caller) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    fn ask_rule<'a>(
        &'a self,
        _caller: &'a Caller,
        name: &'a str,
        input: &'a Value,
        _rule: Option<&'a huntaway_shared::approval_rules::Rule>,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        Box::pin(async move {
            self.asked
                .lock()
                .unwrap()
                .push((name.to_owned(), input.clone()));
            match self.answers.lock().unwrap().pop_front() {
                Some(Some(Value::Null)) => Ok(input.clone()),
                Some(Some(edited)) => Ok(edited),
                _ => Err(ToolError::other("The user denied it.")),
            }
        })
    }

    fn cancelled<'a>(&'a self, _run: &'a Run, _call: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}

struct Board {
    tmp: tempfile::TempDir,
    db: Arc<Db>,
    dirs: Arc<RunDir>,
    runs: RunRepo,
    servers: Arc<McpServers>,
    calls: Arc<ToolCalls>,
    spaces: Arc<Spaces>,
    sign_ins: Arc<SignIns>,
    teleport: Arc<Teleport>,
    asked: Arc<Asked>,
    docker: FakeDocker,
    spacesd: FakeSpacesd,
}

#[derive(Debug)]
struct Said {
    text: String,
    error: bool,
    images: Vec<String>,
}

/// The whole board with Spaces on for its agents, over the fakes.
async fn with_spaces() -> Board {
    let tmp = tempfile::tempdir().unwrap();
    let docker = FakeDocker::new(&tmp.path().join("docker"));
    let spacesd = FakeSpacesd::start().await;
    docker.set_spacesd_port(spacesd.port);
    let events = Arc::new(Events::new());
    let db = Arc::new(Db::memory(events));
    let dirs = Arc::new(RunDir::with_boot(
        tmp.path().join("runs"),
        Some("boot".into()),
        "0.1.0",
    ));
    let servers = Arc::new(McpServers::new("0.1.0"));
    huntaway_mcp::builtin::register(&servers, db.clone());
    let spaces = Spaces::new(SpacesParts {
        db: db.clone(),
        host_id: "host-id".into(),
        base_image: huntaway_platform::config::SPACES_IMAGE.into(),
        docker_bin: docker.bin.clone(),
        home: tmp.path().join("home"),
    });
    let sign_ins = Arc::new(SignIns::new(db.clone(), spaces.clone()));
    let home = tmp.path().join("home");
    let teleport = Arc::new(
        Teleport::new(spaces.clone(), db.clone(), &home, &home.join(".config"))
            .with_keyring(Arc::new(NoKeyring)),
    );
    let asked = Arc::new(Asked::default());
    tools::register(
        &servers,
        Arc::new(SpacesTools {
            spaces: spaces.clone(),
            sign_ins: sign_ins.clone(),
            teleport: teleport.clone(),
            hooks: asked.clone(),
            host_name: "test".into(),
            board_url: Arc::new(|| "http://127.0.0.1:4321/".into()),
        }),
    );
    let calls = Arc::new(ToolCalls::new(Parts {
        db: db.clone(),
        dirs: dirs.clone(),
        servers: servers.clone(),
        hooks: asked.clone(),
        rules: Arc::new(NoRules),
        host_id: "host-id".into(),
        host_name: "test".into(),
    }));
    spaces.set_agent_tools(true).await;
    Board {
        runs: RunRepo::new(db.clone()),
        tmp,
        db,
        dirs,
        servers,
        calls,
        spaces,
        sign_ins,
        teleport,
        asked,
        docker,
        spacesd,
    }
}

impl Board {
    fn exec(&self, sql: &str, params: &[&dyn rusqlite::ToSql]) {
        self.db
            .tx(|tx| -> rusqlite::Result<()> {
                tx.execute(sql, params)?;
                Ok(())
            })
            .unwrap();
    }

    /// A running run of a new task, in profile `p`.
    fn fake_agent(&self) -> Run {
        let task = uuid::Uuid::new_v4().to_string();
        self.exec(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ?1)",
            &[&AT],
        );
        let number: i64 = self
            .db
            .read(|c| c.query_row("SELECT COUNT(*) + 1 FROM tasks", [], |r| r.get(0)))
            .unwrap();
        self.exec(
            "INSERT INTO tasks (id, profile_id, title, status, running, number, last_activity_at, created_at, updated_at)
             VALUES (?1, 'p', 'A task', 'in_progress', 1, ?2, ?3, ?3, ?3)",
            &[&task, &number, &AT],
        );
        let run = self
            .runs
            .insert(&NewRun {
                id: uuid::Uuid::new_v4().to_string(),
                task_id: task,
                kind: RunKind::Prompt,
                hops: 0,
                created_at: AT.into(),
            })
            .unwrap();
        self.runs.set_phase(&run.id, RunPhase::Running).unwrap();
        let folder = self.dirs.folder(&run.id);
        folder.make().unwrap();
        folder.create_input().unwrap();
        self.runs.get(&run.id).unwrap().unwrap()
    }

    async fn call(&self, run: &Run, tool: &str, args: Value) -> Said {
        let result = self
            .calls
            .call(CallInput {
                call_id: uuid::Uuid::new_v4().to_string(),
                run: run.id.clone(),
                server: "spaces".into(),
                tool: tool.into(),
                args,
                answer: None,
            })
            .await;
        let v = call_result(&result, "spaces");
        let content = v["content"].as_array().cloned().unwrap_or_default();
        Said {
            text: content
                .iter()
                .filter(|c| c["type"] == "text")
                .filter_map(|c| c["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            error: v["isError"] == true,
            images: content
                .iter()
                .filter(|c| c["type"] == "image")
                .filter_map(|c| c["mimeType"].as_str().map(str::to_owned))
                .collect(),
        }
    }

    /// A Claude Code config on a folder with a sign-in in it.
    fn claude_config(&self, id: &str) -> String {
        let dir = self.tmp.path().join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".credentials.json"),
            r#"{"claudeAiOauth":{"accessToken":"at","refreshToken":"rt"}}"#,
        )
        .unwrap();
        let folder = dir.display().to_string();
        self.exec(
            "INSERT INTO agent_configs (id, name, config_dir, created_at, agent) VALUES (?1, 'work', ?2, ?3, 'claude')",
            &[&id, &folder, &AT],
        );
        id.to_owned()
    }
}

/// The id of the Space an answer names, `(<id>)`.
fn id_in(text: &str) -> String {
    let start = text.find('(').expect("an id") + 1;
    let end = text[start..].find(')').expect("an id") + start;
    text[start..end].to_owned()
}

fn new_space(name: &str) -> NewSpace {
    NewSpace {
        name: name.into(),
        claude_config_id: None,
        codex_config_id: None,
        direct: None,
    }
}

// Spaces.test.ts

#[tokio::test]
async fn makes_a_space_builds_the_image_once_and_gives_it_the_configs_sign_in_without_its_refresh_token()
 {
    let b = with_spaces().await;
    let config = b.claude_config("cfg-1");
    let made = b
        .spaces
        .create(NewSpace {
            claude_config_id: Some(Some(config.clone())),
            ..new_space(" Tests ")
        })
        .await
        .unwrap();
    assert_eq!(made.state, SpaceState::Preparing);
    assert_eq!(made.name, "Tests");
    assert_eq!(
        b.spaces.settled(&made.id).await.unwrap().state,
        SpaceState::Running
    );
    let pulls: Vec<String> = b
        .docker
        .calls()
        .into_iter()
        .filter(|c| c[0] == "pull" || c[0] == "build")
        .map(|c| format!("{} {}", c[0], c.last().unwrap()))
        .collect();
    assert_eq!(
        pulls,
        ["pull ghcr.io/trycua/linux:24.04", "build -"],
        "pulls Cua's image, then builds its own"
    );
    let listed = b.spaces.status().await;
    let s = listed.spaces.iter().find(|s| s.id == made.id).unwrap();
    assert_eq!(s.state, SpaceState::Running);
    assert_eq!(s.claude_config_id.as_deref(), Some(config.as_str()));
    let files = b.docker.files(&format!("{NAME_PREFIX}{}", made.id));
    let creds = files[".claude/.credentials.json"].as_str().unwrap();
    assert!(creds.contains(r#""accessToken": "at""#));
    assert!(!creds.contains("rt"));
    assert!(files.contains_key(".claude.json"));

    // The second doesn't pull or build again.
    let two = b
        .spaces
        .create(NewSpace {
            claude_config_id: Some(Some(config)),
            ..new_space("Two")
        })
        .await
        .unwrap();
    b.spaces.settled(&two.id).await.unwrap();
    let built = b
        .docker
        .calls()
        .into_iter()
        .filter(|c| c[0] == "pull" || c[0] == "build")
        .count();
    assert_eq!(built, 2);
}

#[tokio::test]
async fn gives_a_viewer_a_relay_ticket_for_the_spaces_port_until_the_space_is_deleted() {
    let b = with_spaces().await;
    let made = b.spaces.create(new_space("View me")).await.unwrap();
    b.spaces.settled(&made.id).await.unwrap();
    let view = b.spaces.view(&made.id, true).await.unwrap();
    assert_eq!(view.fragment, "#ticket=v1.tick");
    assert_eq!(view.direct_port, None);
    let ticket = view.relay_path.split('/').nth(4).unwrap().to_owned();
    let target = b.spaces.relay_target(&ticket).unwrap();
    assert_eq!(
        (target.id.as_str(), target.port),
        (made.id.as_str(), b.spacesd.port)
    );
    assert!(b.spaces.relay_target("nope").is_none());
    b.spaces.remove(&made.id).await.unwrap();
    assert!(b.spaces.relay_target(&ticket).is_none());
    assert!(matches!(
        b.spaces.view(&made.id, true).await,
        Err(RpcError::NotFound { .. })
    ));
}

#[tokio::test]
async fn refuses_a_bad_name_or_a_config_of_the_other_agent_and_shows_why_a_space_failed() {
    let b = with_spaces().await;
    let config = b.claude_config("cfg-1");
    assert!(matches!(
        b.spaces.create(new_space(" ")).await,
        Err(RpcError::Invalid { .. })
    ));
    match b
        .spaces
        .create(NewSpace {
            codex_config_id: Some(Some(config)),
            ..new_space("x")
        })
        .await
    {
        Err(RpcError::Invalid { field, reason }) => {
            assert_eq!(field, "codex_config_id");
            assert_eq!(reason, "work is a Claude Code config");
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        b.spaces
            .create(NewSpace {
                claude_config_id: Some(Some("gone".into())),
                ..new_space("x")
            })
            .await,
        Err(RpcError::NotFound { .. })
    ));
    b.docker.set_fail("run", Some("no space left on device"));
    let made = b.spaces.create(new_space("Doomed")).await.unwrap();
    let failed = b.spaces.settled(&made.id).await.unwrap();
    b.docker.set_fail("run", None);
    assert_eq!(failed.state, SpaceState::Failed);
    assert_eq!(
        failed.detail.as_deref(),
        Some("docker run: no space left on device")
    );
    b.spaces.remove(&made.id).await.unwrap();
    assert!(
        !b.spaces
            .status()
            .await
            .spaces
            .iter()
            .any(|s| s.id == made.id)
    );
}

// SpacesTools.test.ts

#[tokio::test]
async fn lists_its_tools_and_runs_get_it_while_its_on_and_docker_answers() {
    let b = with_spaces().await;
    let listed = b.servers.tools("spaces", Audience::Thread);
    let names: Vec<&str> = listed.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, tools::SPACES_TOOLS);
    let reads = ["list_spaces", "space_list_tools", "space_view"];
    for t in &listed {
        let name = t["name"].as_str().unwrap();
        assert_eq!(
            t["annotations"]["readOnlyHint"] == true,
            reads.contains(&name),
            "{name}"
        );
    }
    let init = b.servers.initialize_result("spaces", "2025-06-18", None);
    assert_eq!(
        init["serverInfo"],
        json!({"name": "huntaway-spaces", "version": "0.1.0"})
    );
    assert!(b.servers.serves("spaces").await);
    b.docker.set_down(true);
    assert!(!b.servers.serves("spaces").await);
    b.docker.set_down(false);
    // Off, Docker isn't asked at all.
    b.spaces.set_agent_tools(false).await;
    let before = b.docker.calls().len();
    assert!(!b.servers.serves("spaces").await);
    assert_eq!(b.docker.calls().len(), before);
}

#[tokio::test]
async fn makes_a_space_runs_commands_in_it_and_drives_its_desktop_through_its_cua_driver() {
    let b = with_spaces().await;
    let agent = b.fake_agent();
    let made = b.call(&agent, "create_space", json!({"name": "Lab"})).await;
    assert!(!made.error, "{}", made.text);
    assert!(made.text.contains("Made the Space Lab"), "{}", made.text);
    let id = id_in(&made.text);
    // The same name again is the same Space.
    let again = b.call(&agent, "create_space", json!({"name": "Lab"})).await;
    assert!(again.text.contains(&format!("Using the Space Lab ({id})")));
    let all = b.call(&agent, "list_spaces", json!({})).await;
    assert!(all.text.contains(&format!("\"id\": \"{id}\"")));

    // A command, by name, as the desktop user under `timeout`.
    let ran = b
        .call(
            &agent,
            "space_bash",
            json!({"space": "lab", "command": "uname -a", "timeout": 30}),
        )
        .await;
    assert_eq!(
        (ran.error, ran.text.as_str()),
        (false, "exit code 0\n\nstdout:\nLinux space uname -a\n")
    );
    let exec = b
        .docker
        .calls()
        .into_iter()
        .find(|c| c[0] == "exec" && c.contains(&"timeout".to_owned()))
        .unwrap();
    assert_eq!(
        exec[..7],
        [
            "exec",
            "--user",
            "cua",
            &format!("{NAME_PREFIX}{id}"),
            "timeout",
            "--kill-after=5",
            "30"
        ]
    );
    let failed = b
        .call(
            &agent,
            "space_bash",
            json!({"space": id, "command": "false; exit 3"}),
        )
        .await;
    assert!(
        failed.error && failed.text.starts_with("exit code 3"),
        "{}",
        failed.text
    );

    // The driver's tools, without spacesd's own Spaces tools.
    let listed = b
        .call(&agent, "space_list_tools", json!({"space": id}))
        .await;
    assert!(
        listed
            .text
            .contains("- get_desktop_state (read-only)(): A screenshot of the whole desktop.")
    );
    assert!(
        listed
            .text
            .contains("- click(pid, x, y): Click an element or a point.")
    );
    assert!(!listed.text.contains("create_space"));
    let one = b
        .call(
            &agent,
            "space_list_tools",
            json!({"space": id, "tool": "click"}),
        )
        .await;
    assert!(one.text.contains("\"required\": ["));

    // A screenshot comes back as an image; a click is passed on with the Space's own token.
    let shot = b
        .call(
            &agent,
            "space_call_tool",
            json!({"space": id, "tool": "get_desktop_state"}),
        )
        .await;
    assert_eq!(shot.images, ["image/png"]);
    assert!(shot.text.contains("\"screen_width\":1280"), "{}", shot.text);
    let clicked = b
        .call(
            &agent,
            "space_call_tool",
            json!({"space": id, "tool": "click", "args": {"pid": 226, "x": 10, "y": 20}}),
        )
        .await;
    assert_eq!((clicked.error, clicked.text.as_str()), (false, "clicked"));
    let token = b
        .docker
        .calls()
        .into_iter()
        .find(|c| c[0] == "run")
        .unwrap()
        .into_iter()
        .find_map(|a| a.strip_prefix("CUA_ENV_TOKEN=").map(str::to_owned))
        .unwrap();
    // In one MCP session for the task, which the driver ties what it saw to.
    let calls = b.spacesd.calls();
    let session = calls[0].session.clone().expect("a session");
    let last = calls.last().unwrap();
    assert_eq!(
        (&last.tool, &last.args, &last.token, &last.session),
        (
            &"click".to_owned(),
            &json!({"pid": 226, "x": 10, "y": 20}),
            &token,
            &Some(session.clone())
        )
    );
    assert!(calls.iter().all(|c| c.session.as_ref() == Some(&session)));
    // Another task's agent has a session of its own; one spacesd forgot is opened again.
    let other = b.fake_agent();
    b.call(
        &other,
        "space_call_tool",
        json!({"space": id, "tool": "list_windows"}),
    )
    .await;
    assert_ne!(b.spacesd.calls().last().unwrap().session, Some(session));
    b.spacesd.state.lock().unwrap().mcp.sessions.clear();
    let again = b
        .call(
            &agent,
            "space_call_tool",
            json!({"space": id, "tool": "list_windows"}),
        )
        .await;
    assert!(!again.error, "{}", again.text);
    let reopened = b.spacesd.calls().last().unwrap().session.clone().unwrap();
    assert!(
        b.spacesd
            .state
            .lock()
            .unwrap()
            .mcp
            .sessions
            .contains(&reopened)
    );
    let hidden = b
        .call(
            &agent,
            "space_call_tool",
            json!({"space": id, "tool": "create_space"}),
        )
        .await;
    assert!(hidden.error);

    // The user's link to watch it.
    let view = b.call(&agent, "space_view", json!({"space": id})).await;
    assert!(
        view.text.starts_with("http://127.0.0.1:4321/api/spaces/v/")
            && view.text.contains("/viewer/#ticket="),
        "{}",
        view.text
    );

    // Stopped, it can't run commands; started again, it can.
    let stopped = b.call(&agent, "stop_space", json!({"space": id})).await;
    assert!(stopped.text.contains("is stopped"), "{}", stopped.text);
    let refused = b
        .call(
            &agent,
            "space_bash",
            json!({"space": id, "command": "true"}),
        )
        .await;
    assert!(refused.text.contains("isn't running"), "{}", refused.text);
    let started = b.call(&agent, "start_space", json!({"space": id})).await;
    assert!(
        started.text.contains("Started the Space Lab"),
        "{}",
        started.text
    );
    let none = b
        .call(
            &agent,
            "space_bash",
            json!({"space": "nope", "command": "true"}),
        )
        .await;
    assert!(none.text.contains("There's no Space nope"), "{}", none.text);
}

#[tokio::test]
async fn a_space_that_failed_before_it_had_a_container_is_made_again_and_a_shared_name_is_refused()
{
    let b = with_spaces().await;
    let agent = b.fake_agent();
    // The first Space pulls Cua's image, and the pull fails: it shows as failed, with no container.
    b.docker.set_fail(
        "pull",
        Some("Error response from daemon: net/http: TLS handshake timeout"),
    );
    let failed = b.call(&agent, "create_space", json!({"name": "Lab"})).await;
    assert!(
        failed.error
            && failed
                .text
                .contains("is failed: docker pull: Error response from daemon"),
        "{}",
        failed.text
    );
    let first = id_in(&failed.text);
    // Asked again, it's made anew rather than started.
    b.docker.set_fail("pull", None);
    let made = b.call(&agent, "create_space", json!({"name": "Lab"})).await;
    assert!(
        !made.error && made.text.starts_with("Made the Space Lab"),
        "{}",
        made.text
    );
    assert_ne!(id_in(&made.text), first);
    assert!(
        !b.call(&agent, "list_spaces", json!({}))
            .await
            .text
            .contains(&first)
    );
    // A second Lab, asked for as new: then the name is ambiguous, and reusing it is refused.
    let second = id_in(
        &b.call(
            &agent,
            "create_space",
            json!({"name": "Lab", "reuse": false}),
        )
        .await
        .text,
    );
    let runs = b.docker.calls().iter().filter(|c| c[0] == "run").count();
    let refused = b.call(&agent, "create_space", json!({"name": "Lab"})).await;
    assert!(
        refused.error
            && refused.text.contains("2 Spaces are named Lab")
            && refused.text.contains(&second),
        "{}",
        refused.text
    );
    assert_eq!(
        b.docker.calls().iter().filter(|c| c[0] == "run").count(),
        runs
    );
}

#[tokio::test]
async fn delete_space_asks_the_user_first_whatever_the_mode() {
    let b = with_spaces().await;
    let agent = b.fake_agent();
    b.exec(
        "UPDATE tasks SET permission_mode = 'bypassPermissions' WHERE id = ?1",
        &[&agent.task_id],
    );
    let id = id_in(
        &b.call(&agent, "create_space", json!({"name": "Doomed"}))
            .await
            .text,
    );
    b.asked
        .answers
        .lock()
        .unwrap()
        .extend([None, Some(Value::Null)]);
    let refused = b
        .call(&agent, "delete_space", json!({"space": "Doomed"}))
        .await;
    assert!(
        refused.error && refused.text.contains("wasn't deleted"),
        "{}",
        refused.text
    );
    assert!(b.docker.calls().iter().all(|c| c[0] != "rm"));
    let deleted = b
        .call(&agent, "delete_space", json!({"space": "Doomed"}))
        .await;
    assert!(
        deleted
            .text
            .contains(&format!("Deleted the Space Doomed ({id})"))
    );
    assert_eq!(
        b.docker.calls().into_iter().find(|c| c[0] == "rm").unwrap(),
        ["rm", "--force", "--volumes", &format!("{NAME_PREFIX}{id}")]
    );
    let asked = b.asked.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].0, "mcp__spaces__delete_space");
    assert_eq!(asked[0].1, json!({"space": id, "name": "Doomed"}));
}

#[tokio::test]
async fn reviewers_and_plan_mode_only_look_and_nothing_works_once_spaces_are_turned_off() {
    let b = with_spaces().await;
    let owner = b.fake_agent();
    let id = id_in(
        &b.call(&owner, "create_space", json!({"name": "Shared"}))
            .await
            .text,
    );
    let reviewer = b.fake_agent();
    b.exec(
        "UPDATE tasks SET kind = 'review' WHERE id = ?1",
        &[&reviewer.task_id],
    );
    let planner = b.fake_agent();
    b.exec(
        "UPDATE tasks SET permission_mode = 'plan' WHERE id = ?1",
        &[&planner.task_id],
    );
    for (agent, who) in [(&reviewer, "reviewers"), (&planner, "plan mode")] {
        assert!(!b.call(agent, "list_spaces", json!({})).await.error);
        let shot = b
            .call(
                agent,
                "space_call_tool",
                json!({"space": id, "tool": "get_desktop_state"}),
            )
            .await;
        assert_eq!(shot.images, ["image/png"], "{who}: {}", shot.text);
        for (tool, args) in [
            ("space_bash", json!({"space": id, "command": "true"})),
            (
                "space_call_tool",
                json!({"space": id, "tool": "click", "args": {"pid": 1}}),
            ),
            ("create_space", json!({"name": "Mine"})),
        ] {
            let res = b.call(agent, tool, args).await;
            assert!(res.error && res.text.contains(who), "{tool}: {}", res.text);
        }
    }
    assert!(b.spacesd.calls().iter().all(|c| c.tool != "click"));
    b.spaces.set_agent_tools(false).await;
    let off = b.call(&owner, "list_spaces", json!({})).await;
    assert!(off.error && off.text.contains("turned off"), "{}", off.text);
}

#[tokio::test]
async fn space_sign_in_asks_the_user_then_types_the_saved_sign_in_and_the_agent_never_gets_the_password()
 {
    let b = with_spaces().await;
    let agent = b.fake_agent();
    b.exec(
        "UPDATE tasks SET permission_mode = 'bypassPermissions' WHERE id = ?1",
        &[&agent.task_id],
    );
    let id = id_in(
        &b.call(&agent, "create_space", json!({"name": "Web"}))
            .await
            .text,
    );
    let url = "http://site.test:8000/login";
    let none = b
        .call(&agent, "space_sign_in", json!({"space": "Web", "url": url}))
        .await;
    assert!(
        none.error
            && none
                .text
                .contains("no sign-in saved for http://site.test:8000"),
        "{}",
        none.text
    );

    // What a form encodes and `encodeURIComponent` doesn't: `!` `'` `(` `)` `~`.
    let secret = "s3cret Pa55&!'(~)";
    let saved = b
        .sign_ins
        .create(NewSignIn {
            profile_id: "p".into(),
            url: url.into(),
            username: "ada@example.test".into(),
            password: secret.into(),
            label: Some(Some("Ada".into())),
        })
        .unwrap();
    assert_eq!(saved.origin, "http://site.test:8000");
    assert_eq!(saved.login_url, url);
    let listed = serde_json::to_string(&b.sign_ins.list(Some("p")).unwrap()).unwrap();
    assert!(!listed.contains("s3cret"));

    b.asked
        .answers
        .lock()
        .unwrap()
        .extend([None, Some(Value::Null)]);
    let refused = b
        .call(&agent, "space_sign_in", json!({"space": "Web", "url": url}))
        .await;
    assert!(
        refused.error && refused.text.contains("Not signed in"),
        "{}",
        refused.text
    );
    assert!(
        b.spacesd
            .calls()
            .iter()
            .all(|c| !c.tool.starts_with("browser_"))
    );

    let done = b
        .call(&agent, "space_sign_in", json!({"space": "Web", "url": url}))
        .await;
    assert!(!done.error, "{}", done.text);
    assert!(
        done.text
            .contains("Signed in to http://site.test:8000 as a***@example.test in Web")
    );
    // The form went by GET, so the address after had the password in it: the agent is told the page without its
    // query, and the tab is taken off that address.
    assert!(
        done.text
            .contains(r#""page_url": "http://site.test:8000/done""#)
    );
    assert!(done.text.contains(r#""password_in_address": true"#));
    assert!(!done.text.contains("pw="));
    let browser = b.spacesd.browser();
    assert_eq!(browser.url, "http://site.test:8000/done");
    assert_eq!(
        browser.typed,
        [
            ("p1:1".to_owned(), "ada@example.test".to_owned()),
            ("p1:3".to_owned(), secret.to_owned())
        ]
    );
    assert_eq!(browser.clicked, ["p1:5"]);
    let asked = b.asked.asked.lock().unwrap().clone();
    assert_eq!(asked[1].0, "mcp__spaces__space_sign_in");
    assert_eq!(
        asked[1].1,
        json!({"space": "Web", "site": "http://site.test:8000", "username": "a***@example.test", "sign_in": "Ada"})
    );
    // On the agent's own MCP session, in a fresh browser of the server's own.
    let calls = b.spacesd.calls();
    let prepare = calls.iter().find(|c| c.tool == "browser_prepare").unwrap();
    assert_eq!(prepare.args["profile"], json!({"mode": "isolated_new"}));
    let sessions: std::collections::HashSet<_> = calls
        .iter()
        .filter(|c| c.tool.starts_with("browser_"))
        .map(|c| c.session.clone())
        .collect();
    assert_eq!(sessions.len(), 1);

    // Nothing the board kept of the calls has the password.
    let kept: Vec<String> =
        b.db.read(|c| {
            let mut s = c.prepare("SELECT args || coalesce(result, '') FROM mcp_calls")?;
            s.query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap();
    for t in kept.iter().chain([&done.text]) {
        assert!(!t.contains("s3cret"), "{t}");
    }

    // The board's own sign-in opens the sign-in page that was saved, not the site's root.
    b.spacesd.state.lock().unwrap().mcp.browser.url = "about:blank".into();
    let board = b
        .sign_ins
        .sign_in(&id, "board", &saved.id, None, SignInTab::default())
        .await
        .unwrap();
    assert!(board.submitted);
    let opened: Vec<String> = b
        .spacesd
        .calls()
        .iter()
        .filter(|c| c.tool == "browser_navigate")
        .map(|c| c.args["url"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(opened[opened.len() - 2], url);
    assert_eq!(opened[opened.len() - 1], "http://site.test:8000/done");

    // A reviewer can't.
    let reviewer = b.fake_agent();
    b.exec(
        "UPDATE tasks SET kind = 'review' WHERE id = ?1",
        &[&reviewer.task_id],
    );
    let review = b
        .call(&reviewer, "space_sign_in", json!({"space": id, "url": url}))
        .await;
    assert!(
        review.error && review.text.contains("reviewers"),
        "{}",
        review.text
    );
}

// RequestSignIns.test.ts

/// A cookie value as Linux Chrome encrypts it: `v10`, its host_key's SHA-256 before the value (Cookies version 24).
fn v10(host_key: &str, value: &str) -> Vec<u8> {
    use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
    use sha2::Digest;
    let key = derive_key(V10_PASSWORD);
    let mut plain = sha2::Sha256::digest(host_key.as_bytes()).to_vec();
    plain.extend_from_slice(value.as_bytes());
    let body = cbc::Encryptor::<aes::Aes128>::new(&key.into(), &[0x20u8; 16].into())
        .encrypt_padded_vec_mut::<Pkcs7>(&plain);
    [b"v10".to_vec(), body].concat()
}

/// A Google Chrome profile (`Default`, "Me") in `home` with these cookies: host, name, value, top frame site.
fn chrome_profile(home: &std::path::Path, cookies: &[(&str, &str, &str, &str)]) {
    let root = home.join(".config/google-chrome");
    std::fs::create_dir_all(root.join("Default")).unwrap();
    std::fs::write(
        root.join("Local State"),
        r#"{"profile":{"info_cache":{"Default":{"name":"Me"}}}}"#,
    )
    .unwrap();
    let conn = rusqlite::Connection::open(root.join("Default/Cookies")).unwrap();
    conn.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
         INSERT INTO meta VALUES ('version', '24');
         CREATE TABLE cookies (host_key TEXT, top_frame_site_key TEXT NOT NULL DEFAULT '', name TEXT, value TEXT,
           encrypted_value BLOB, path TEXT, expires_utc INTEGER, is_secure INTEGER, is_httponly INTEGER, samesite INTEGER);",
    )
    .unwrap();
    for (host, name, value, top) in cookies {
        conn.execute(
            "INSERT INTO cookies VALUES (?1, ?2, ?3, '', ?4, '/', 13453171036399180, 1, 1, 1)",
            rusqlite::params![host, top, name, v10(host, value)],
        )
        .unwrap();
    }
}

fn b64(s: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(s)
}

#[tokio::test]
async fn space_request_sign_ins_asks_the_user_itself_offers_what_the_profile_holds_and_sends_only_whats_left_ticked()
 {
    let b = with_spaces().await;
    chrome_profile(
        &b.tmp.path().join("home"),
        &[
            (".github.com", "user_session", "gh-secret", ""),
            // A partitioned (CHIPS) twin, set inside another site's page: never sent as the first-party cookie.
            (
                ".github.com",
                "user_session",
                "gh-partitioned",
                "https://other.example",
            ),
            ("accounts.google.com", "SID", "g-secret", ""),
            (".other.com", "pref", "o-value", ""),
        ],
    );
    let agent = b.fake_agent();
    b.exec(
        "UPDATE tasks SET permission_mode = 'bypassPermissions' WHERE id = ?1",
        &[&agent.task_id],
    );
    assert!(
        !b.call(&agent, "create_space", json!({"name": "Signed"}))
            .await
            .error
    );
    let args =
        json!({"space": "Signed", "sites": ["github.com", "google.com", "com", "nothere.com"]});

    // Asked whatever the mode; the card offers github.com ticked and google.com unticked.
    b.asked.answers.lock().unwrap().push_back(None);
    let no = b.call(&agent, "space_request_sign_ins", args.clone()).await;
    assert!(
        no.error && no.text.contains("No sign-ins were brought"),
        "{}",
        no.text
    );
    let (name, input) = b.asked.asked.lock().unwrap()[0].clone();
    assert_eq!(name, "mcp__spaces__space_request_sign_ins");
    assert_eq!(input["sites"], json!(["github.com"]));
    let offered: Vec<(String, bool)> = input["offered"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| {
            (
                o["site"].as_str().unwrap().to_owned(),
                o["identity_provider"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        offered,
        [
            ("github.com".to_owned(), false),
            ("google.com".to_owned(), true)
        ]
    );
    assert_eq!(input["not_found"], json!(["nothere.com"]));
    assert_eq!(input["profile_label"], "Me");
    assert!(b.spacesd.teleports().is_empty());

    // Allowed with google.com ticked back and a site that wasn't offered added: the latter is dropped.
    let mut edited = input.clone();
    edited["sites"] = json!(["github.com", "google.com", "other.com"]);
    b.asked.answers.lock().unwrap().push_back(Some(edited));
    let yes = b.call(&agent, "space_request_sign_ins", args).await;
    assert!(!yes.error, "{}", yes.text);
    assert!(yes.text.contains("github.com, google.com"), "{}", yes.text);
    let teleports = b.spacesd.teleports();
    assert_eq!(teleports.len(), 1);
    let bundle = String::from_utf8_lossy(&teleports[0].bundle).into_owned();
    assert!(bundle.starts_with("manifest.json"));
    assert!(bundle.contains(&b64("gh-secret")));
    assert!(bundle.contains(&b64("g-secret")));
    assert!(!bundle.contains(&b64("o-value")));
    assert!(!bundle.contains(&b64("gh-partitioned")));
    // The Space's browser was closed by exact process names first.
    assert!(
        b.docker
            .calls()
            .iter()
            .any(|c| c[0] == "exec" && c.last().is_some_and(|l| l.contains("pkill -TERM -x")))
    );

    // Removing it wipes it in the Space.
    let space = b.spaces.find("Signed").await.unwrap().id;
    let made = b.teleport.imports(&space).unwrap();
    assert_eq!(made.len(), 1);
    b.teleport.remove(&made[0].import_id).await.unwrap();
    assert_eq!(b.spacesd.wiped(), [made[0].import_id.clone()]);
    assert!(b.teleport.imports(&space).unwrap().is_empty());
}

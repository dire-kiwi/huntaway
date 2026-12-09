//! HE-141, R7.13: plugins (docs/plan/15-plugins.md) through the Node plugin host, the cases of apps/server/src/plugins/
//! Plugins.test.ts: the example `notes` plugin and the ones apps/plugin-host/tests/plugins.ts makes for the parts
//! `notes` doesn't use. Each starts on its own database with its migrations, its MCP server is the board's like gh's
//! (calls through the dispatcher, the run's context given), its pages and calls answer for a session, and one that fails
//! to start leaves the others running.
//!
//! They need Node and the plugin host's packages (`pnpm install`): without them each test says so and passes, as the
//! workspace's plain `cargo test` runs where nothing of Node's is installed.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use common::{AT, TestMcp, err, ok};
use futures_util::future::BoxFuture;
use huntaway_board::Fail;
use huntaway_mcp::Run;
use huntaway_mcp::calls::CallInput;
use huntaway_mcp::plugins::{BoardLinks, Failure, HostCommand, HostFacts, Plugins, Services};
use huntaway_mcp::servers::Defined;
use huntaway_mcp::tool::{Audience, ToolResult};
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{PluginPage, PluginPageRequest, PluginSlot};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::session::{Scope, Session, SessionKind};
use huntaway_runs::{NewRun, RunKind, RunPhase};
use serde_json::{Value, json};

const PORT: u16 = 7999;

struct Links;

impl BoardLinks for Links {
    fn board_url(&self) -> String {
        format!("http://127.0.0.1:{PORT}")
    }

    fn send_to_task(
        &self,
        _task: String,
        _text: String,
    ) -> BoxFuture<'static, Result<(), Failure>> {
        Box::pin(async { Err(Failure::new("unavailable", "no agents here")) })
    }
}

/// The board, its events and the plugins of `list` (apps/plugin-host/tests/plugins.ts's export), or None without Node.
struct Board {
    t: TestMcp,
    events: Arc<Events>,
    plugins: Arc<Plugins>,
}

fn checkout() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

async fn board(list: &str) -> Option<Board> {
    let root = checkout();
    let mut command = HostCommand::of_checkout(&root, false);
    if !command.installed()
        || std::process::Command::new(&command.node)
            .arg("--version")
            .output()
            .is_err()
    {
        eprintln!(
            "skipped: no plugin host here (Node, and pnpm install in {})",
            root.display()
        );
        return None;
    }
    command.args = vec![
        "--plugins".into(),
        format!("apps/plugin-host/tests/plugins.ts#{list}"),
    ];
    let t = TestMcp::new();
    let events = Arc::new(Events::new());
    let services = Arc::new(Services {
        db: t.db.clone(),
        events: events.clone(),
        links: Arc::new(Links),
    });
    let facts = HostFacts {
        root: t.tmp.path().to_path_buf(),
        host_id: "host-id".into(),
        host_name: "TestHost".into(),
    };
    let plugins = Plugins::start(&command, &facts, services, &t.servers).await;
    Some(Board { t, events, plugins })
}

/// An agent of profile `name`'s: in a task of a project named `project` (its key the name's first three letters), or,
/// with none, of the profile's assistant. Its profile's id, its task's id, its run.
fn caller(t: &TestMcp, name: &str, project: Option<&str>) -> (String, String, Run) {
    let profile = format!("profile-{name}");
    t.exec(
        "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES (?1, ?2, ?3)",
        &[&profile, &name, &AT],
    );
    let task = uuid::Uuid::new_v4().to_string();
    match project {
        Some(p) => {
            let id = format!("project-{p}");
            let key: String = p.chars().filter(char::is_ascii_alphabetic).take(3).collect::<String>().to_uppercase();
            t.exec(
                "INSERT OR IGNORE INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
                 VALUES (?1, ?2, ?3, ?4, '/tmp/repo', '/tmp/scratch', '/tmp/wt', ?5)",
                &[&id, &profile, &p, &key, &AT],
            );
            t.exec(
                "INSERT INTO tasks (id, profile_id, project_id, number, title, status, running, last_activity_at, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 1, ?4, 'in_progress', 1, ?5, ?5, ?5)",
                &[&task, &profile, &id, &format!("{name}'s task"), &AT],
            );
        }
        None => t.exec(
            "INSERT INTO tasks (id, profile_id, task_type, number, title, status, running, last_activity_at, created_at, updated_at)
             VALUES (?1, ?2, 'assistant', 1, 'Assistant', 'in_progress', 1, ?3, ?3, ?3)",
            &[&task, &profile, &AT],
        ),
    }
    let run = t
        .runs
        .insert(&NewRun {
            id: uuid::Uuid::new_v4().to_string(),
            task_id: task.clone(),
            kind: RunKind::Prompt,
            hops: 0,
            created_at: AT.into(),
        })
        .unwrap();
    t.runs.set_phase(&run.id, RunPhase::Running).unwrap();
    let folder = t.dirs.folder(&run.id);
    folder.make().unwrap();
    folder.create_input().unwrap();
    (profile, task, t.runs.get(&run.id).unwrap().unwrap())
}

async fn call(t: &TestMcp, run: &Run, server: &str, tool: &str, args: Value) -> ToolResult {
    t.calls
        .call(CallInput {
            call_id: uuid::Uuid::new_v4().to_string(),
            run: run.id.clone(),
            server: server.into(),
            tool: tool.into(),
            args,
            answer: None,
        })
        .await
}

/// A plugin tool's answer: the JSON it gave.
fn answer(result: ToolResult) -> Value {
    ok(result)
}

fn page_request(
    plugin: &str,
    slot: PluginSlot,
    path: &str,
    task: Option<&str>,
) -> PluginPageRequest {
    PluginPageRequest {
        plugin: plugin.into(),
        slot,
        path: path.into(),
        query: Default::default(),
        task_id: task.map(str::to_owned),
    }
}

fn reader() -> Session {
    Session {
        kind: SessionKind::Device,
        scopes: vec![Scope::Read],
        device_id: None,
        via_link: None,
    }
}

/// Why it failed: the error's tag, and its reason if it has one.
fn why<A: std::fmt::Debug>(r: Result<A, Fail>) -> (String, Option<String>) {
    match r {
        Ok(a) => panic!("it didn't fail: {a:?}"),
        Err(Fail::Error(RpcError::PluginFailed { reason, .. })) => {
            ("PluginFailed".into(), Some(reason.as_str().into()))
        }
        Err(Fail::Error(e)) => (e.tag().into(), None),
        Err(Fail::Defect(d)) => ("Defect".into(), Some(d)),
    }
}

fn html(page: PluginPage) -> String {
    match page {
        PluginPage::Html { html, .. } => html,
        PluginPage::Redirect { path } => panic!("a redirect to {path}"),
    }
}

#[tokio::test]
async fn plugins_start_on_a_database_of_their_own_brought_up_to_date_with_their_migrations() {
    let Some(b) = board("notesOnly").await else {
        return;
    };
    assert_eq!(
        serde_json::to_value(b.plugins.list()).unwrap(),
        json!([{
            "id": "notes",
            "name": "Notes",
            "version": "0.1.0",
            "description": "Notes agents keep for you, per profile and beside their task.",
            "nav": { "title": "Notes" },
            "settings": { "title": "Notes" },
            "task": true,
            "mcp": { "tools": ["add_note", "list_notes"] },
            "error": null,
        }])
    );
    let dir = b.t.tmp.path().join("plugins/notes");
    assert!(dir.join("plugin.db").is_file());
    assert!(dir.join("files").is_dir());
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    // Its migrations are recorded in its own database, which has its table and the board's secrets'.
    let own = rusqlite::Connection::open(dir.join("plugin.db")).unwrap();
    let applied: Vec<String> = own
        .prepare("SELECT name FROM migrations")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(applied, vec!["0001-notes"]);
    let tables: i64 = own
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name IN ('notes', 'huntaway_secrets')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 2);
    // Not in the board's database.
    let there: i64 =
        b.t.db
            .read(|c| {
                c.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE name = 'notes'",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap();
    assert_eq!(there, 0);
}

#[tokio::test]
async fn a_plugins_server_is_called_through_the_boards_dispatcher_as_the_runs_agent() {
    let Some(b) = board("notesOnly").await else {
        return;
    };
    let (profile, _, run) = caller(&b.t, "ivan", Some("Board"));
    let mut watch = b.events.watch(None);
    let r = answer(
        call(
            &b.t,
            &run,
            "notes",
            "add_note",
            json!({ "text": "Remember the milk" }),
        )
        .await,
    );
    let mut keys: Vec<_> = r.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, vec!["id", "url"]);
    assert_eq!(
        r["url"],
        json!(format!("http://127.0.0.1:{PORT}/notes/{profile}"))
    );
    let mine = answer(call(&b.t, &run, "notes", "list_notes", json!({ "mine": true })).await);
    assert_eq!(mine.as_array().map(Vec::len), Some(1));
    let event = watch.live.recv().await.unwrap();
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        json!({ "type": "plugin", "plugin": "notes", "topic": "notes", "profile_id": profile, "data": { "id": 1 }, "reload": true, "seq": 1 })
    );
    assert_eq!(
        b.t.servers.defined().await,
        vec![Defined {
            name: "notes".into(),
            pre_approved: true,
            tools: vec!["add_note".into(), "list_notes".into()],
        }]
    );
    assert!(b.t.servers.known("notes"));
    assert!(!b.t.servers.known("nope"));
    // A wrong argument is the dispatcher's to refuse, as for any server.
    let refused = err(call(&b.t, &run, "notes", "add_note", json!({ "txt": "x" })).await);
    assert!(refused.contains("has no argument \"txt\""), "{refused}");
    let refused = err(call(&b.t, &run, "notes", "add_note", json!({ "text": " " })).await);
    assert!(refused.contains("a note needs some text"), "{refused}");
}

#[tokio::test]
async fn a_plugins_server_tells_each_run_its_instructions_and_the_tools_its_offered() {
    let Some(b) = board("notesOnly").await else {
        return;
    };
    let (_, _, run) = caller(&b.t, "ivan", Some("Board"));
    let id = json!(1);
    let init =
        b.t.servers
            .answer_for(
                "notes",
                Audience::Thread,
                &id,
                "initialize",
                &json!({}),
                None,
                &run.id,
            )
            .await;
    assert!(
        init.to_string().contains("under the profile ivan"),
        "{init}"
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "notes");
    let listed =
        b.t.servers
            .answer_for(
                "notes",
                Audience::Thread,
                &id,
                "tools/list",
                &json!({}),
                None,
                &run.id,
            )
            .await;
    assert!(
        listed.to_string().contains("\"readOnlyHint\":true"),
        "{listed}"
    );
    let none =
        b.t.servers
            .answer_for(
                "notes",
                Audience::Thread,
                &id,
                "resources/list",
                &json!({}),
                None,
                &run.id,
            )
            .await;
    assert_eq!(none["result"], json!({ "resources": [] }));
}

#[tokio::test]
async fn a_plugins_tool_is_offered_to_the_runs_it_says_and_refused_to_the_others() {
    let Some(b) = board("pickyOnly").await else {
        return;
    };
    let (_, _, in_project) = caller(&b.t, "ivan", Some("Board"));
    let (_, _, assistant) = caller(&b.t, "other", None);
    assert_eq!(
        answer(call(&b.t, &in_project, "picky", "echo", json!({ "text": "hi" })).await),
        json!("BOA-1 Board: hi")
    );
    let refused = err(call(&b.t, &assistant, "picky", "echo", json!({ "text": "hi" })).await);
    assert!(refused.contains("isn't offered to this run"), "{refused}");
    let listed =
        b.t.servers
            .answer_for(
                "picky",
                Audience::Thread,
                &json!(1),
                "tools/list",
                &json!({}),
                None,
                &assistant.id,
            )
            .await;
    assert!(!listed.to_string().contains("echo"), "{listed}");
}

#[tokio::test]
async fn a_plugins_pages_render_for_a_session_in_their_slots() {
    let Some(b) = board("notesOnly").await else {
        return;
    };
    let (profile, task, run) = caller(&b.t, "ivan", Some("Board"));
    ok(call(
        &b.t,
        &run,
        "notes",
        "add_note",
        json!({ "text": "Ship <it>" }),
    )
    .await);
    let page = |slot, path: &str, task: Option<&str>| {
        let request = page_request("notes", slot, path, task);
        let plugins = b.plugins.clone();
        async move { plugins.page(&request, &Session::board()).await }
    };
    assert_eq!(
        page(PluginSlot::Page, "", None).await.unwrap(),
        PluginPage::Redirect {
            path: profile.clone()
        }
    );
    assert!(
        html(page(PluginSlot::Page, &profile, None).await.unwrap()).contains("Ship &lt;it&gt;")
    );
    assert!(
        html(page(PluginSlot::Task, "", Some(&task)).await.unwrap()).contains("Ship &lt;it&gt;")
    );
    // Another task's page has nothing of the plugin's.
    let (_, other, _) = caller(&b.t, "x", Some("Else"));
    assert_eq!(
        page(PluginSlot::Task, "", Some(&other)).await.unwrap(),
        PluginPage::Html {
            title: None,
            html: "".into(),
            empty: true
        }
    );
    assert!(html(page(PluginSlot::Settings, "", None).await.unwrap()).contains("keeps 1 notes"));
    assert_eq!(
        why(page(PluginSlot::Page, "no-such-profile", None).await),
        ("PluginFailed".into(), Some("not_found".into()))
    );
    let nope = page_request("nope", PluginSlot::Page, "", None);
    assert_eq!(
        why(b.plugins.page(&nope, &Session::board()).await),
        ("NotFound".into(), None)
    );
}

#[tokio::test]
async fn a_plugins_calls_are_refused_to_a_session_without_the_calls_scope() {
    let Some(b) = board("notesOnly").await else {
        return;
    };
    let (_, _, run) = caller(&b.t, "ivan", Some("Board"));
    ok(call(&b.t, &run, "notes", "add_note", json!({ "text": "x" })).await);
    let p = &b.plugins;
    assert_eq!(
        why(p
            .call("notes", "delete", json!({ "id": 1 }), &reader())
            .await),
        ("Forbidden".into(), None)
    );
    assert_eq!(
        why(p
            .call("notes", "delete", json!({ "id": "one" }), &Session::board())
            .await),
        ("PluginFailed".into(), Some("invalid".into()))
    );
    assert_eq!(
        p.call("notes", "delete", json!({ "id": 1 }), &Session::board())
            .await
            .unwrap(),
        json!({ "deleted": true })
    );
    assert_eq!(
        p.call("notes", "delete", json!({ "id": 1 }), &Session::board())
            .await
            .unwrap(),
        json!({ "deleted": false })
    );
    assert_eq!(
        why(p
            .call("notes", "toString", json!({}), &Session::board())
            .await),
        ("NotFound".into(), None)
    );
}

#[tokio::test]
async fn a_plugin_that_cant_start_is_listed_with_why_and_the_others_start() {
    let Some(b) = board("failing").await else {
        return;
    };
    let list = b.plugins.list();
    let shown: Vec<(String, Option<String>)> = list
        .iter()
        .map(|p| {
            (
                p.id.clone(),
                p.error.as_ref().map(|e| e.chars().take(40).collect()),
            )
        })
        .collect();
    assert_eq!(shown[0].0, "broken");
    assert!(shown[0].1.is_some());
    assert_eq!(
        shown[1..],
        [
            ("refusing".into(), Some("no config".into())),
            (
                "gh".into(),
                Some("gh is one of the board's own names, so a".into())
            ),
            (
                "My-Plugin".into(),
                Some("a plugin's id is a lowercase letter, the".into())
            ),
            ("notes".into(), None),
        ]
    );
    assert!(!b.t.servers.known("broken"));
    assert!(b.t.servers.known("notes"));
}

#[tokio::test]
async fn the_boards_services_keep_a_plugins_secrets_per_profile_in_its_own_database() {
    let Some(b) = board("keeperOnly").await else {
        return;
    };
    let (_, _, run) = caller(&b.t, "ivan", Some("Board"));
    assert_eq!(
        answer(call(&b.t, &run, "keeper", "secret", json!({})).await),
        json!("own")
    );
    let there: i64 =
        b.t.db
            .read(|c| {
                c.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE name = 'huntaway_secrets'",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap();
    assert_eq!(there, 0);
}

#[tokio::test]
async fn the_boards_services_let_a_migration_copy_only_the_boards_tables_listed_for_the_plugin() {
    let Some(b) = board("copierOnly").await else {
        return;
    };
    let page = b
        .plugins
        .page(
            &page_request("copier", PluginSlot::Page, "", None),
            &Session::board(),
        )
        .await
        .unwrap();
    assert_eq!(
        page,
        PluginPage::Html {
            title: None,
            html: "0:not_found".into(),
            empty: false
        }
    );
}

#[tokio::test]
async fn a_plugins_route_answers_as_the_plugin_does() {
    let Some(b) = board("notesOnly").await else {
        return;
    };
    let matched = b.plugins.route_for("GET", "/plugins/notes/count").unwrap();
    assert_eq!(
        (matched.plugin.as_str(), matched.route.auth.as_str()),
        ("notes", "board")
    );
    assert!(
        b.plugins
            .route_for("POST", "/plugins/notes/count")
            .is_none()
    );
    assert!(b.plugins.route_for("GET", "/plugins/notes/nope").is_none());
    let reply = b
        .plugins
        .route(&matched, "GET", "/plugins/notes/count", vec![], &[])
        .await
        .unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&reply.body).unwrap(),
        json!({ "notes": 0 })
    );
}

/// Asks for `path` as the route `matched`, with `headers`: its status and body.
async fn gate_reply(
    b: &Board,
    matched: &huntaway_mcp::plugins::Matched,
    path: &str,
    headers: &[(&str, &str)],
) -> (u16, String) {
    let headers = headers
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let reply = b
        .plugins
        .route(matched, "POST", path, headers, &[])
        .await
        .unwrap();
    (reply.status, String::from_utf8(reply.body).unwrap())
}

#[tokio::test]
async fn a_request_runs_the_route_it_matched_and_no_other() {
    let Some(b) = board("gateOnly").await else {
        return;
    };
    let open = b.plugins.route_for("POST", "/plugins/gate/open/x").unwrap();
    assert_eq!((open.index, open.route.auth.as_str()), (0, "public"));
    let secret = b.plugins.route_for("POST", "/plugins/gate/secret").unwrap();
    assert_eq!((secret.index, secret.route.auth.as_str()), (2, "board"));
    assert_eq!(
        gate_reply(&b, &open, "/plugins/gate/open/x?a=1", &[]).await,
        (200, "open x".into())
    );
    // The reviewer's request: a public route's path with a Host that names a board-only route. The URL the plugin host
    // routes is the path on 127.0.0.1, so the Host is only a header.
    let host = [("host", "127.0.0.1:7999/plugins/gate/secret#")];
    assert_eq!(
        gate_reply(&b, &open, "/plugins/gate/open/x", &host).await,
        (200, "open x".into())
    );
    // A path matched to the public wildcard that the plugin host's URL parsing makes the board-only route's (`..`, an
    // escaped `.`): that route alone may answer, and it doesn't match, so it's a 404, never the board-only one.
    for path in [
        "/plugins/gate/files/../secret",
        "/plugins/gate/files/%2e%2e/secret",
        "/plugins/gate/files/%2E%2E/secret",
    ] {
        let files = b.plugins.route_for("POST", path).unwrap();
        assert_eq!((files.index, files.route.auth.as_str()), (1, "public"));
        assert_eq!(gate_reply(&b, &files, path, &[]).await.0, 404, "{path}");
    }
    // A route the plugin host doesn't have, and one asked for by a path it doesn't match.
    let mut none = open.clone();
    none.index = 9;
    let refused = b
        .plugins
        .route(&none, "POST", "/plugins/gate/open/x", vec![], &[])
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "not_found");
    assert_eq!(
        gate_reply(&b, &open, "/plugins/gate/secret", &[]).await.0,
        404
    );
}

#[tokio::test]
async fn a_plugin_that_dies_answers_a_defect_not_a_plugins_failure() {
    let Some(b) = board("dyingOnly").await else {
        return;
    };
    let request = page_request("dying", PluginSlot::Page, "", None);
    let (tag, message) = why(b.plugins.page(&request, &Session::board()).await);
    assert_eq!(tag, "Defect");
    assert!(message.unwrap().contains("a bug"));
}

#[tokio::test]
async fn a_plugin_host_that_was_killed_is_started_again_on_the_plugins_databases() {
    let Some(b) = board("notesOnly").await else {
        return;
    };
    let (_, _, run) = caller(&b.t, "ivan", Some("Board"));
    answer(call(&b.t, &run, "notes", "add_note", json!({ "text": "Kept" })).await);
    let line = b.plugins.line().expect("a plugin host");
    let killed = line.pid().expect("its process");
    huntaway_runs::leftovers::signal(killed as i32, libc::SIGKILL);
    line.started(2).await;
    assert_ne!(line.pid(), Some(killed));
    let notes = answer(call(&b.t, &run, "notes", "list_notes", json!({ "mine": true })).await);
    assert_eq!(notes.as_array().map(Vec::len), Some(1), "{notes}");
    assert_eq!(b.plugins.list()[0].error, None);
}

//! apps/server/src/desktop/{desktop,CuaInstall}.test.ts: computer use against `fake-cua-driver` (this crate's binary),
//! which logs what it's called with, never a real driver or this machine's desktop: the `desktop` server's tools as a
//! run calls them (through the dispatcher), the viewer's frames, the host's page, and installing a release archive made
//! here and served by a web server on a free port of 127.0.0.1, never GitHub's.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use huntaway_machine::desktop::{Clock, CuaRelease, Desktop, DesktopParts, LEASE_MS, cua, tools};
use huntaway_mcp::Run;
use huntaway_mcp::calls::{CallInput, Parts, ToolCalls};
use huntaway_mcp::hooks::{NoHooks, NoRules};
use huntaway_mcp::jsonrpc::call_result;
use huntaway_mcp::servers::McpServers;
use huntaway_mcp::tool::Audience;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{
    DesktopDriverStatusState as State, DesktopInstallPhase, DesktopOpStatus,
    DesktopStatusInstalledSource,
};
use huntaway_runs::dir::RunDir;
use huntaway_runs::repo::RunRepo;
use huntaway_runs::{NewRun, RunKind, RunPhase};
use serde_json::{Value, json};
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const AT: &str = "2026-11-12T00:00:00.000Z";
const FAKE: &str = env!("CARGO_BIN_EXE_fake-cua-driver");
const WAIT: Duration = Duration::from_secs(30);

/// A clock the test moves: 0 until it does, as Effect's `TestClock`.
#[derive(Default)]
struct TestClock(AtomicI64);

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// The board's MCP area on a database in memory, with computer use over the fake driver.
struct Board {
    _tmp: tempfile::TempDir,
    db: Arc<Db>,
    dirs: Arc<RunDir>,
    runs: RunRepo,
    servers: Arc<McpServers>,
    calls: Arc<ToolCalls>,
    desktop: Arc<Desktop>,
    /// The fake's folder: its call log, and `fail`.
    fake: PathBuf,
}

/// The fake driver as a program of its own over `dir` (its calls logged there).
fn fake_driver(dir: &Path) -> PathBuf {
    let bin = dir.join("cua-driver");
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\nHUNTAWAY_FAKE_CUA_DIR='{}' exec '{FAKE}' \"$@\"\n",
            dir.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

fn board_with(locked: bool, idle: Duration) -> Board {
    let tmp = tempfile::tempdir().unwrap();
    let fake = tmp.path().join("fake");
    std::fs::create_dir_all(&fake).unwrap();
    let events = Arc::new(Events::new());
    let db = Arc::new(Db::memory(events.clone()));
    let dirs = Arc::new(RunDir::with_boot(
        tmp.path().join("runs"),
        Some("boot".into()),
        "0.1.0",
    ));
    let servers = Arc::new(McpServers::new("0.1.0"));
    huntaway_mcp::builtin::register(&servers, db.clone());
    let mut parts = DesktopParts::new(db.clone(), tmp.path().join("data"), events.boot.clone());
    parts.cua_driver = Some(fake_driver(&fake));
    parts.desktop_locked = Some(locked);
    parts.path = String::new();
    parts.platform = "linux".into();
    parts.own_env = Default::default();
    parts.clock = Arc::new(TestClock::default());
    parts.idle = idle;
    let desktop = Desktop::new(parts);
    tools::register(&servers, desktop.clone(), "test");
    let calls = Arc::new(ToolCalls::new(Parts {
        db: db.clone(),
        dirs: dirs.clone(),
        servers: servers.clone(),
        hooks: Arc::new(NoHooks),
        rules: Arc::new(NoRules),
        host_id: "host-id".into(),
        host_name: "test".into(),
    }));
    Board {
        runs: RunRepo::new(db.clone()),
        _tmp: tmp,
        db,
        dirs,
        servers,
        calls,
        desktop,
        fake,
    }
}

/// The whole board with computer use on, over a fake driver.
async fn with_desktop() -> Board {
    let b = board_with(false, Duration::from_secs(600));
    b.desktop.set_enabled(true).await;
    b
}

#[derive(Debug, Clone, PartialEq)]
struct Said {
    text: String,
    error: bool,
    images: Vec<String>,
    raw: Value,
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

    /// A running run of a new task.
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
                server: "desktop".into(),
                tool: tool.into(),
                args,
                answer: None,
            })
            .await;
        let v = call_result(&result, "desktop");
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
            raw: v,
        }
    }

    /// What the fake was called with, in order.
    fn fake_calls(&self) -> Vec<Value> {
        std::fs::read_to_string(self.fake.join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn fail(&self, tool: Option<&str>) {
        match tool {
            Some(t) => std::fs::write(self.fake.join("fail"), t).unwrap(),
            None => {
                let _ = std::fs::remove_file(self.fake.join("fail"));
            }
        }
    }

    /// The session the agent's task is driven under (`huntaway-<key>`).
    fn session_of(&self, run: &Run) -> String {
        let n: i64 = self
            .db
            .read(|c| {
                c.query_row(
                    "SELECT number FROM tasks WHERE id = ?1",
                    [&run.task_id],
                    |r| r.get(0),
                )
            })
            .unwrap();
        format!("huntaway-S-{n}")
    }
}

fn step() -> Value {
    json!({"pid": 1, "steps": [{"tool": "click", "args": {"x": 1, "y": 1}}]})
}

#[tokio::test]
async fn lists_its_11_tools_the_ones_that_only_look_saying_so() {
    let b = with_desktop().await;
    let listed = b.servers.tools("desktop", Audience::Thread);
    let names: Vec<&str> = listed.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, tools::DESKTOP_TOOLS);
    let reads = [
        "health",
        "apps",
        "windows",
        "read",
        "screen",
        "zoom",
        "verify",
        "op_status",
    ];
    for t in &listed {
        let name = t["name"].as_str().unwrap();
        assert_eq!(
            t["annotations"]["readOnlyHint"],
            reads.contains(&name),
            "{name}"
        );
    }
    let act = listed.iter().find(|t| t["name"] == "act").unwrap();
    assert_eq!(act["inputSchema"]["required"], json!(["pid", "steps"]));
    let init = b.servers.initialize_result("desktop", "2025-06-18", None);
    assert_eq!(
        init["serverInfo"],
        json!({"name": "huntaway-desktop", "version": "0.1.0"})
    );
    assert!(init["instructions"].as_str().is_some_and(|s| !s.is_empty()));
    // Runs get it while computer use is on and there's a driver; not once it's off.
    assert!(b.servers.serves("desktop").await);
    b.desktop.set_enabled(false).await;
    assert!(!b.servers.serves("desktop").await);
}

#[tokio::test]
async fn read_only_tools_pass_on_cuas_arguments_with_the_tasks_session() {
    let b = with_desktop().await;
    let agent = b.fake_agent();
    let session = b.session_of(&agent);
    let read = b
        .call(&agent, "read", json!({"pid": 4242, "query": "Save"}))
        .await;
    assert!(read.text.contains("button \"Save\""), "{read:?}");
    assert!(
        b.call(&agent, "apps", json!({}))
            .await
            .text
            .contains("Fake Notes")
    );
    let screen = b
        .call(&agent, "screen", json!({"pid": 4242, "window_id": 7}))
        .await;
    assert_eq!(screen.images, ["image/png"]);
    // An argument the tool doesn't have is refused, naming the ones it has.
    let bogus = b
        .call(&agent, "read", json!({"pid": 4242, "bogus": 1}))
        .await;
    assert!(bogus.text.contains("read has no argument"), "{bogus:?}");
    let calls = b.fake_calls();
    assert_eq!(
        calls[0],
        json!({"tool": "get_window_state", "args": {"include_screenshot": false, "pid": 4242, "query": "Save", "session": session}})
    );
    assert_eq!(calls[1], json!({"tool": "list_apps", "args": {}}));
    assert_eq!(
        calls[2]["args"],
        json!({"pid": 4242, "window_id": 7, "include_screenshot": true, "include_accessibility_tree": false, "session": session})
    );
    // The viewer shows the window it last looked at.
    let target = b.desktop.claims.target(&agent.task_id).unwrap();
    assert_eq!((target.pid, target.window_id), (4242, Some(7)));
}

#[tokio::test]
async fn agents_get_a_results_text_with_its_structured_fields_as_json() {
    let b = with_desktop().await;
    let agent = b.fake_agent();
    let read = b.call(&agent, "read", json!({"pid": 4242})).await;
    assert!(read.raw.get("structuredContent").is_none());
    assert!(
        read.text.contains("button \"Save\"")
            && read.text.contains("\"snapshot_id\":\"s00000001\""),
        "{}",
        read.text
    );
}

#[tokio::test]
async fn an_action_is_journaled_and_one_with_an_op_id_runs_once() {
    let b = with_desktop().await;
    let agent = b.fake_agent();
    let session = b.session_of(&agent);
    let steps = json!([
        {"tool": "type_text", "args": {"element_token": "s00000001:1", "text": "hi"}},
        {"tool": "press_key", "args": {"key": "return"}},
    ]);
    let args = json!({"pid": 4242, "steps": steps, "op_id": "a1"});
    assert!(
        b.call(&agent, "act", args.clone())
            .await
            .text
            .contains("ran 2 steps")
    );
    assert!(
        b.call(&agent, "act", args)
            .await
            .text
            .starts_with("op a1 already ran (ok)")
    );
    // Run once, and by default it reads what changed after.
    let runs: Vec<Value> = b
        .fake_calls()
        .into_iter()
        .filter(|c| c["tool"] == "run_steps")
        .collect();
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs[0]["args"],
        json!({"observe": {}, "pid": 4242, "steps": steps, "session": session})
    );
    let ops = b.desktop.of_task(&agent.task_id, 50);
    let op = &ops[0];
    assert_eq!(
        (
            op.tool.as_str(),
            op.op_id.as_deref(),
            op.status,
            op.summary.as_str()
        ),
        (
            "act",
            Some("a1"),
            DesktopOpStatus::Ok,
            "type \"hi\", press return"
        )
    );
    assert!(
        b.call(&agent, "op_status", json!({"op_id": "a1"}))
            .await
            .text
            .contains(": ok")
    );
    assert!(
        b.call(&agent, "op_status", json!({"op_id": "nope"}))
            .await
            .text
            .contains("didn't run")
    );
    // A failed one is journaled as failed, and comes back as the driver's error.
    b.fail(Some("launch_app"));
    let failed = b
        .call(&agent, "launch", json!({"name": "notes", "op_id": "l1"}))
        .await;
    assert!(failed.error);
    assert_eq!(
        b.desktop.find_op(&agent.task_id, "l1").unwrap().status,
        DesktopOpStatus::Failed
    );
    // A launched app's window is the one the viewer shows.
    b.fail(None);
    b.call(&agent, "launch", json!({"name": "notes"})).await;
    let target = b.desktop.claims.target(&agent.task_id).unwrap();
    assert_eq!((target.pid, target.window_id), (5151, Some(9)));
}

#[tokio::test]
async fn turned_off_its_tools_refuse_and_nothing_starts_the_driver_again() {
    let b = with_desktop().await;
    let agent = b.fake_agent();
    assert!(!b.call(&agent, "act", step()).await.error);
    b.desktop.set_enabled(false).await;
    let before = b.fake_calls().len();
    for (tool, args) in [
        ("act", step()),
        ("launch", json!({"name": "x"})),
        ("clipboard", json!({})),
        ("windows", json!({})),
    ] {
        let res = b.call(&agent, tool, args).await;
        assert!(res.error && res.text.contains("turned off"), "{res:?}");
    }
    let health: Value =
        serde_json::from_str(&b.call(&agent, "health", json!({})).await.text).unwrap();
    assert!(
        health["driver"]["error"]
            .as_str()
            .unwrap()
            .contains("turned off")
    );
    assert_eq!(b.fake_calls().len(), before);
    assert_eq!(b.desktop.driver.status().state, State::Stopped);
}

#[tokio::test]
async fn plan_mode_and_reviewers_only_look_and_a_plan_approved_mid_run_can_act() {
    let b = with_desktop().await;
    let agent = b.fake_agent();
    b.exec(
        "UPDATE tasks SET permission_mode = 'plan' WHERE id = ?1",
        &[&agent.task_id],
    );
    for (tool, args) in [
        ("act", step()),
        ("launch", json!({"name": "x"})),
        ("clipboard", json!({"text": "x"})),
    ] {
        let res = b.call(&agent, tool, args).await;
        assert!(res.error && res.text.contains("plan mode"), "{res:?}");
    }
    let run_steps = |b: &Board| {
        b.fake_calls()
            .iter()
            .filter(|c| c["tool"] == "run_steps")
            .count()
    };
    assert_eq!(run_steps(&b), 0);
    assert!(b.desktop.of_task(&agent.task_id, 50).is_empty());
    // It still looks.
    assert!(!b.call(&agent, "windows", json!({})).await.error);
    // Its plan approved, the same run acts.
    b.exec(
        "UPDATE tasks SET permission_mode = 'default' WHERE id = ?1",
        &[&agent.task_id],
    );
    assert!(!b.call(&agent, "act", step()).await.error);
    assert_eq!(run_steps(&b), 1);
    // A reviewer only looks, whatever its tool list.
    let reviewer = b.fake_agent();
    b.exec(
        "UPDATE tasks SET kind = 'review' WHERE id = ?1",
        &[&reviewer.task_id],
    );
    let res = b.call(&reviewer, "act", step()).await;
    assert!(res.error && res.text.contains("reviewers"), "{res:?}");
}

#[tokio::test]
async fn the_clipboard_reads_its_text() {
    let b = with_desktop().await;
    let agent = b.fake_agent();
    b.call(&agent, "clipboard", json!({"text": "copied words"}))
        .await;
    assert!(
        b.call(&agent, "clipboard", json!({}))
            .await
            .text
            .contains("copied words")
    );
    let read = b
        .fake_calls()
        .into_iter()
        .find(|c| c["tool"] == "clipboard_read")
        .unwrap();
    assert_eq!(
        read["args"],
        json!({"include_text": true, "session": b.session_of(&agent)})
    );
}

#[tokio::test]
async fn an_op_left_running_by_an_earlier_server_is_interrupted_and_not_run_again() {
    let b = with_desktop().await;
    let agent = b.fake_agent();
    b.desktop
        .start_op(
            "o1",
            &agent.task_id,
            Some(&agent.id),
            Some("c1"),
            huntaway_protocol::contracts::DesktopOpTool::Clipboard,
            "copy",
            &json!({}),
            AT,
        )
        .unwrap();
    b.exec(
        "UPDATE desktop_ops SET boot = 'an-older-boot' WHERE id = 'o1'",
        &[],
    );
    let res = b
        .call(&agent, "clipboard", json!({"text": "x", "op_id": "c1"}))
        .await;
    assert!(
        res.text
            .contains("already ran (interrupted: whether it took effect isn't known"),
        "{res:?}"
    );
    let status = b.call(&agent, "op_status", json!({"op_id": "c1"})).await;
    assert!(
        status
            .text
            .contains("interrupted (the board's server stopped while it ran"),
        "{status:?}"
    );
    assert!(b.fake_calls().is_empty());
}

#[tokio::test]
async fn a_locked_screen_stops_everything_but_health_and_op_status() {
    let b = board_with(true, Duration::from_secs(600));
    b.desktop.set_enabled(true).await;
    let agent = b.fake_agent();
    for (tool, args) in [("windows", json!({})), ("act", step())] {
        let res = b.call(&agent, tool, args).await;
        assert!(res.error && res.text.contains("is locked"), "{res:?}");
    }
    let health: Value =
        serde_json::from_str(&b.call(&agent, "health", json!({})).await.text).unwrap();
    assert_eq!(
        (
            health["locked"].clone(),
            health["driver"]["version"].clone()
        ),
        (json!(true), json!("0.0.0-fake"))
    );
    assert!(
        !b.call(&agent, "op_status", json!({"op_id": "a"}))
            .await
            .error
    );
    assert_eq!(
        b.fake_calls()
            .iter()
            .filter(|c| c["tool"] != "check_permissions")
            .count(),
        0
    );
}

#[tokio::test]
async fn one_task_drives_the_desktop_at_a_time() {
    let b = with_desktop().await;
    let agent = b.fake_agent();
    let other = b.fake_agent();
    b.exec(
        "UPDATE tasks SET title = 't' WHERE id = ?1",
        &[&agent.task_id],
    );
    assert!(!b.call(&agent, "act", step()).await.error);
    let refused = b.call(&other, "act", step()).await;
    let key = &b.session_of(&agent)["huntaway-".len()..];
    assert!(
        refused.error
            && refused
                .text
                .contains(&format!("{key} (\"t\") is using this desktop")),
        "{refused:?}"
    );
    // Reads don't wait for it, and once its lease is up the other task may act.
    assert!(!b.call(&other, "windows", json!({})).await.error);
    let claims = &b.desktop.claims;
    assert_eq!(claims.claim(&other.task_id, Some(LEASE_MS)), None);
    let h = claims.claim(&agent.task_id, Some(LEASE_MS)).unwrap();
    assert_eq!(
        (h.task_id.as_str(), h.at),
        (other.task_id.as_str(), LEASE_MS)
    );
}

#[tokio::test]
async fn the_viewer_gets_frames_of_the_window_the_agent_last_used() {
    let b = with_desktop().await;
    let d = &b.desktop;
    let agent = b.fake_agent();
    let task = agent.task_id.clone();
    assert!(
        d.frame(Some(&task), None, None)
            .await
            .reason
            .unwrap()
            .contains("isn't running")
    );
    b.call(&agent, "read", json!({"pid": 4242, "window_id": 7}))
        .await;
    let frame = d.frame(Some(&task), None, None).await.frame.unwrap();
    assert_eq!(
        (frame.mime.as_str(), frame.pid, frame.window_id, frame.width),
        ("image/png", Some(4242), Some(7), Some(160.0))
    );
    assert!(frame.data.len() > 100);
    assert_eq!(
        b.fake_calls().last().unwrap(),
        &json!({"tool": "get_window_state", "args": {"pid": 4242, "include_screenshot": true, "window_id": 7, "include_accessibility_tree": false, "display_only": true, "max_image_dimension": 1280}})
    );
    // A task that hasn't used it sees the desktop.
    let other = b.fake_agent();
    assert_eq!(
        d.frame(Some(&other.task_id), None, None)
            .await
            .frame
            .unwrap()
            .pid,
        None
    );
    assert_eq!(b.fake_calls().last().unwrap()["tool"], "get_desktop_state");
    // What the task did, newest first, with the window it last used.
    let mut act = step();
    act["pid"] = json!(4242);
    act["window_id"] = json!(7);
    b.call(&agent, "act", act).await;
    let ops = d.ops(&task).unwrap();
    assert_eq!(
        (
            ops.ops
                .iter()
                .map(|o| o.summary.as_str())
                .collect::<Vec<_>>(),
            ops.target.map(|t| t.pid)
        ),
        (vec!["click"], Some(4242))
    );
    assert!(d.ops("no-such-task").is_err());
    // Off, it shows nothing.
    d.set_enabled(false).await;
    assert!(d.frame(Some(&task), None, None).await.frame.is_none());
}

#[tokio::test]
async fn the_hosts_page_sees_the_driver_starts_it_to_check_it_and_stops_it() {
    let b = with_desktop().await;
    let d = &b.desktop;
    let before = d.status().await;
    let installed = before.installed.clone().unwrap();
    assert_eq!(
        (
            before.enabled,
            installed.source,
            installed.version,
            before.driver.state,
            before.locked
        ),
        (
            true,
            DesktopStatusInstalledSource::Env,
            None,
            State::Stopped,
            Some(false)
        )
    );
    assert_eq!(installed.path, b.fake.join("cua-driver").to_string_lossy());
    let checked = d.check().await;
    assert_eq!(
        (
            checked.check.as_str(),
            checked.driver.state,
            checked.driver.version.as_deref()
        ),
        (
            "accessibility: granted\nscreen_recording: granted",
            State::Running,
            Some("0.0.0-fake")
        )
    );
    // A task holding the desktop is shown.
    let agent = b.fake_agent();
    b.call(&agent, "act", step()).await;
    assert_eq!(d.status().await.in_use_by.unwrap().task_id, agent.task_id);
    assert_eq!(d.stop().await.driver.state, State::Stopped);
}

#[tokio::test]
async fn the_driver_stops_once_it_has_gone_its_idle_time_without_a_call() {
    // The TS case moves a test clock ten minutes; here the idle time is short and the test waits for the stop.
    let b = board_with(false, Duration::from_millis(300));
    b.desktop.set_enabled(true).await;
    let agent = b.fake_agent();
    b.call(&agent, "apps", json!({})).await;
    assert_eq!(b.desktop.driver.status().state, State::Running);
    tokio::time::timeout(WAIT, b.desktop.driver.wait_for(State::Stopped))
        .await
        .expect("the idle driver stopped");
    // A call starts it again.
    b.call(&agent, "apps", json!({})).await;
    assert_eq!(b.desktop.driver.status().state, State::Running);
    b.desktop.shutdown().await;
}

#[tokio::test]
async fn a_driver_that_isnt_there_says_so() {
    let b = with_desktop().await;
    std::fs::remove_file(b.fake.join("cua-driver")).unwrap();
    let checked = b.desktop.check().await;
    assert!(
        checked.check.starts_with("Cua Driver couldn't start"),
        "{}",
        checked.check
    );
    assert_eq!(checked.driver.state, State::Failed);
}

// ---- installing ---------------------------------------------------------------------------------------------------

/// A web server of `files` (path → bytes) on a free port of 127.0.0.1; until the test ends.
async fn downloads(files: Vec<(String, Vec<u8>)>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let files = Arc::new(files);
    tokio::spawn(async move {
        while let Ok((mut conn, _)) = listener.accept().await {
            let files = files.clone();
            tokio::spawn(async move {
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                    match conn.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => got.extend_from_slice(&buf[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&got).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("/").to_owned();
                let (status, body) = match files.iter().find(|(p, _)| *p == path) {
                    Some((_, b)) => ("200 OK", b.clone()),
                    None => ("404 Not Found", b"not found".to_vec()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = conn.write_all(head.as_bytes()).await;
                let _ = conn.write_all(&body).await;
            });
        }
    });
    url
}

/// A release archive with `files` in it (made with tar), and its SHA-256.
fn archive(dir: &Path, files: &[(&str, &str)]) -> (Vec<u8>, String) {
    let src = dir.join(format!("src-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&src).unwrap();
    for (name, body) in files {
        std::fs::write(src.join(name), body).unwrap();
    }
    let out = dir.join("a.tar.gz");
    let tar = std::process::Command::new("tar")
        .args([
            "-czf",
            &out.to_string_lossy(),
            "-C",
            &src.to_string_lossy(),
            ".",
        ])
        .status()
        .unwrap();
    assert!(tar.success());
    let bytes = std::fs::read(&out).unwrap();
    let sha = sha2::Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    (bytes, sha)
}

/// The installer with no `HUNTAWAY_CUA_DRIVER`: `find` looks in the install folder (and on an empty PATH).
fn installer() -> (tempfile::TempDir, Arc<Desktop>) {
    let tmp = tempfile::tempdir().unwrap();
    let events = Arc::new(Events::new());
    let db = Arc::new(Db::memory(events.clone()));
    let mut parts = DesktopParts::new(db, tmp.path().join("data"), events.boot.clone());
    parts.cua_driver = None;
    parts.path = String::new();
    parts.desktop_locked = Some(false);
    (tmp, Desktop::new(parts))
}

#[tokio::test]
async fn installs_a_release_once_its_size_and_checksum_match_and_replaces_older_ones() {
    let (tmp, d) = installer();
    let work = tmp.path();
    let (bad_sha, _) = archive(work, &[("cua-driver", "#!/bin/sh\n")]);
    let (no_driver, no_driver_sha) = archive(work, &[("other", "x")]);
    let (short, short_sha) = archive(work, &[("cua-driver", "#!/bin/sh\n")]);
    let (old, old_sha) = archive(work, &[("cua-driver", "#!/bin/sh\necho old\n")]);
    let (new, new_sha) = archive(work, &[("cua-driver", "#!/bin/sh\necho new\n")]);
    let url = downloads(vec![
        ("/1/a.tar.gz".into(), bad_sha.clone()),
        ("/2/a.tar.gz".into(), no_driver.clone()),
        ("/3/a.tar.gz".into(), short.clone()),
        ("/4/a.tar.gz".into(), old.clone()),
        ("/5/a.tar.gz".into(), new.clone()),
    ])
    .await;
    let release = |n: u32, version: &str, bytes: &[u8], sha: &str| CuaRelease {
        version: version.into(),
        url: format!("{url}/{n}/a.tar.gz"),
        bytes: bytes.len() as u64,
        sha256: sha.into(),
    };
    let failure = |r: CuaRelease| {
        let d = d.clone();
        async move { d.installs.install(&r).await.unwrap_err().reason }
    };
    assert!(
        failure(release(1, "1.0.0", &bad_sha, &"0".repeat(64)))
            .await
            .contains("SHA-256")
    );
    assert!(d.driver.find().is_none());
    assert!(
        failure(release(2, "1.0.0", &no_driver, &no_driver_sha))
            .await
            .contains("no cua-driver")
    );
    let mut cut = release(3, "1.0.0", &short, &short_sha);
    cut.bytes -= 1;
    assert!(failure(cut).await.contains("bigger than the release's"));
    let mut missing = release(3, "1.0.0", &short, &short_sha);
    missing.url = format!("{url}/none");
    assert!(failure(missing).await.contains("HTTP 404"));

    d.installs
        .install(&release(4, "1.0.0", &old, &old_sha))
        .await
        .unwrap();
    let found = d.driver.find().unwrap();
    assert_eq!(
        (found.path, found.source, found.version.as_deref()),
        (
            d.driver
                .install_root()
                .join("1.0.0/cua-driver")
                .to_string_lossy()
                .into_owned(),
            DesktopStatusInstalledSource::Installed,
            Some("1.0.0")
        )
    );
    d.installs
        .install(&release(5, "1.1.0", &new, &new_sha))
        .await
        .unwrap();
    assert_eq!(d.driver.installed_versions(), ["1.1.0"]);
    assert_eq!(d.driver.find().unwrap().version.as_deref(), Some("1.1.0"));
    // Nothing half-written is left beside them.
    let left: Vec<String> = std::fs::read_dir(d.driver.install_root())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["1.1.0"]);
    d.installs.uninstall();
    assert!(d.driver.installed_versions().is_empty());
}

#[tokio::test]
async fn the_pages_install_goes_in_the_background_and_says_how_it_went() {
    let (tmp, d) = installer();
    let (bytes, sha) = archive(tmp.path(), &[("cua-driver", "#!/bin/sh\n")]);
    let url = downloads(vec![("/a.tar.gz".into(), bytes.clone())]).await;
    let r = CuaRelease {
        version: "2.0.0".into(),
        url: format!("{url}/a.tar.gz"),
        bytes: bytes.len() as u64,
        sha256: sha,
    };
    let started = d.installs.start(r.clone());
    assert_eq!(
        (started.phase, started.total, started.version.as_str()),
        (
            DesktopInstallPhase::Downloading,
            bytes.len() as i64,
            "2.0.0"
        )
    );
    // Another start while it goes is the same install.
    assert_eq!(d.installs.start(r).started_at, started.started_at);
    let done = tokio::time::timeout(WAIT, d.installs.settled())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (done.phase, done.received, done.error),
        (DesktopInstallPhase::Done, bytes.len() as i64, None)
    );
    assert_eq!(d.driver.find().unwrap().version.as_deref(), Some("2.0.0"));
}

#[test]
fn the_fake_driver_is_built() {
    assert!(Path::new(FAKE).is_file());
    assert!(cua::pinned_release("linux", "x64").is_some());
}

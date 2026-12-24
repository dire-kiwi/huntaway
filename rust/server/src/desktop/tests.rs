use super::*;
use crate::contract::types::PermissionMode;
use crate::mcp::Caller;
use crate::platform::text::uuid;
use crate::runs::run::Run;
use crate::testing::{Board, board_with, script};

/// A driver that answers from files: `<tool>.json`, else that it has no such thing.
const FAKE: &str = r#"#!/bin/sh
[ "$1" = mcp ] || exit 2
dir='DIR'
while read -r line; do
  id=$(printf %s "$line" | sed -n 's/^{"jsonrpc":"2.0","id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) answer='{"serverInfo":{"name":"cua-driver","version":"0.0.0-fake"}}' ;;
    *'"method":"tools/list"'*) answer=$(cat "$dir/tools") ;;
    *'"method":"tools/call"'*)
      printf '%s\n' "$line" >> "$dir/calls"
      name=$(printf %s "$line" | sed 's/.*"params":{"name":"\([a-z_]*\)".*/\1/')
      [ "$name" = launch_app ] && [ -e "$dir/dies" ] && { echo "it broke" >&2; exit 3; }
      answer=$(cat "$dir/$name.json" 2>/dev/null) || answer='{"content":[]}' ;;
    *) continue ;;
  esac
  printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$answer"
done
"#;

struct Desk {
    board: Board,
    dir: String,
}
impl Desk {
    async fn new(locked: bool) -> Self {
        let b = board_with(|c| {
            c.cua_driver = Some(format!("{}/cua/cua-driver", c.home));
            c.desktop_locked = Some(locked);
        })
        .await;
        b.thread("t");
        b.thread("u");
        let dir = format!("{}/cua", b.config.home);
        std::fs::create_dir_all(&dir).unwrap();
        script(&format!("{dir}/cua-driver"), &FAKE.replace("DIR", &dir));
        let takes = |names: &[&str]| names.iter().map(|n| ((*n).to_owned(), json!({}))).collect::<serde_json::Map<_, _>>();
        let tools: [(&str, &[&str]); 10] = [
            ("check_permissions", &[]),
            ("list_apps", &[]),
            ("list_windows", &["pid"]),
            ("get_window_state", &["session", "include_accessibility_tree", "display_only", "max_image_dimension"]),
            ("get_desktop_state", &["session"]),
            ("run_steps", &["session"]),
            ("launch_app", &["name"]),
            ("clipboard_read", &["session", "include_text"]),
            ("clipboard_write", &["session", "text"]),
            ("zoom", &["session"]),
        ];
        let tools: Vec<_> = tools.iter().map(|(name, args)| json!({"name": name, "inputSchema": {"properties": takes(args)}})).collect();
        let desk = Self { board: b, dir };
        std::fs::write(format!("{}/tools", desk.dir), json!({"tools": tools}).to_string()).unwrap();
        desk.answers("check_permissions", &json!({"content": [{"type": "text", "text": "accessibility: granted"}]}));
        desk.answers("run_steps", &json!({"content": [{"type": "text", "text": "ran 2 steps"}]}));
        desk.answers("list_apps", &json!({"content": [{"type": "text", "text": "Fake Notes (pid 4242)"}]}));
        set_enabled(&desk.board, true).await.unwrap();
        desk
    }
    fn answers(&self, tool: &str, answer: &Value) {
        std::fs::write(format!("{}/{tool}.json", self.dir), answer.to_string()).unwrap();
    }
    fn picture(&self, data: &str) {
        let shot = json!({"content": [{"type": "text", "text": "tree"}, {"type": "image", "data": data, "mimeType": "image/png"}], "structuredContent": {"snapshot_id": "s1", "screenshot_width": 160}});
        self.answers("get_window_state", &shot);
        self.answers("get_desktop_state", &shot);
    }
    /// The calls it was given of a tool: their arguments.
    fn calls(&self, tool: &str) -> Vec<Value> {
        let all = std::fs::read_to_string(format!("{}/calls", self.dir)).unwrap_or_default();
        let all = all.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["params"].take());
        all.filter(|c| c["name"] == tool).map(|mut c| c["arguments"].take()).collect()
    }
    async fn ask(&self, task: &str, mode: PermissionMode, tool: &str, args: Value) -> (String, bool) {
        let task = self.board.read(|t| repo::need(t, task)).unwrap();
        let caller = Caller { own: Some((Run { id: "r".into(), ..Run::default() }, task)), mode, ..Caller::default() };
        let said = tools::run(&self.board, tool, &args, &caller).await.unwrap();
        (cua::texts(&said), said["isError"] == true)
    }
    async fn go(&self, tool: &str, args: Value) -> (String, bool) {
        self.ask("t", PermissionMode::Default, tool, args).await
    }
    async fn refused(&self, tool: &str, args: Value, why: &str) {
        let (said, is_error) = self.go(tool, args).await;
        assert!(is_error && said.contains(why), "{tool}: {said}");
    }
    fn state(&self) -> DesktopDriverStatusState {
        driver::status(&self.board).state
    }
}
fn click() -> Value {
    json!({"pid": 1, "steps": [{"tool": "click", "args": {"x": 1, "y": 1}}]})
}

#[tokio::test]
async fn looking_passes_on_what_cua_is_asked_and_says() {
    let d = Desk::new(false).await;
    assert!(crate::mcp::served(&d.board).desktop);
    d.picture("iVBOR");
    let (said, _) = d.go("read", json!({"pid": 4242, "query": "Save"})).await;
    assert_eq!(said, "tree\n{\"snapshot_id\":\"s1\",\"screenshot_width\":160}");
    let key = d.board.read(|t| repo::need(t, "t")).unwrap().number;
    assert_eq!(d.calls("get_window_state"), [json!({"include_screenshot": false, "pid": 4242, "query": "Save", "session": format!("huntaway-S-{key}")})]);
    d.go("screen", json!({"pid": 4242, "window_id": 7})).await;
    let look = d.calls("get_window_state").pop().unwrap();
    assert_eq!((&look["include_accessibility_tree"], &look["include_screenshot"]), (&json!(false), &json!(true)));
    assert_eq!(d.board.desktop.target("t").map(|t| (t.pid, t.window_id)), Some((4242, Some(7))));
    d.go("apps", json!({})).await;
    assert_eq!(d.calls("list_apps"), [json!({})]);
    d.go("clipboard", json!({})).await;
    assert_eq!(d.calls("clipboard_read")[0]["include_text"], true);
    d.refused("verify", json!({"pid": 1, "expect": []}), "(0.0.0-fake) has no verify_state tool").await;
    let health: Value = serde_json::from_str(&d.go("health", json!({})).await.0).unwrap();
    assert_eq!(
        (&health["driver"]["version"], &health["permissions"], &health["locked"]),
        (&json!("0.0.0-fake"), &json!("accessibility: granted"), &json!(false))
    );

    set_enabled(&d.board, false).await.unwrap();
    assert!(!crate::mcp::served(&d.board).desktop);
    assert_eq!(d.state(), DesktopDriverStatusState::Stopped);
}

#[tokio::test]
async fn an_action_is_done_once() {
    let d = Desk::new(false).await;
    let steps = json!([{"tool": "type_text", "args": {"text": "hi"}}, {"tool": "press_key", "args": {"key": "return"}}]);
    let act = json!({"pid": 4242, "steps": steps, "op_id": "a1"});
    assert_eq!(d.go("act", act.clone()).await, ("ran 2 steps".into(), false));
    assert!(d.go("act", act).await.0.starts_with("op a1 already ran (ok), so it wasn't run again.\n\nran 2 steps"));
    assert_eq!(d.calls("run_steps").len(), 1);
    assert_eq!(d.calls("run_steps")[0]["observe"], json!({}));
    let first = ops(&d.board, "t").unwrap().ops.remove(0);
    assert_eq!((first.op_id.as_deref(), first.status, first.summary.as_str()), (Some("a1"), DesktopOpStatus::Ok, "type \"hi\", press return"));
    assert!(d.go("op_status", json!({"op_id": "a1"})).await.0.contains(": ok"));
    assert!(d.go("op_status", json!({"op_id": "nope"})).await.0.contains("didn't run"));

    d.answers("launch_app", &json!({"content": [{"type": "text", "text": "no such app"}], "isError": true}));
    assert!(d.go("launch", json!({"name": "notes", "op_id": "l1"})).await.1);
    assert!(d.go("launch", json!({"name": "notes", "op_id": "l1"})).await.0.contains("already ran (failed)"));
    d.answers("launch_app", &json!({"content": [], "structuredContent": {"pid": 5151, "windows": [{"window_id": 9}]}}));
    d.go("launch", json!({"name": "notes"})).await;
    assert_eq!(d.board.desktop.target("t").map(|t| (t.pid, t.window_id)), Some((5151, Some(9))));

    let op = DesktopOp {
        id: "o1".into(),
        task_id: "t".into(),
        op_id: Some("c1".into()),
        tool: crate::contract::types::DesktopOpTool::Clipboard,
        created_at: time::now(),
        ..DesktopOp::default()
    };
    assert_eq!(begin_op(&d.board, &op, &json!({})).unwrap(), None);
    d.board.tx(|t| t.run("UPDATE desktop_ops SET boot = 'an-older-boot' WHERE id = 'o1'", [])).unwrap();
    assert!(d.go("clipboard", json!({"text": "x", "op_id": "c1"})).await.0.contains("already ran (interrupted: whether it took effect isn't known"));
    assert!(d.go("op_status", json!({"op_id": "c1"})).await.0.contains("interrupted (the board's server stopped while it ran"));
    assert!(d.calls("clipboard_write").is_empty());
}

#[tokio::test]
async fn one_task_acts_at_a_time_and_only_where_it_may() {
    let d = Desk::new(false).await;
    for (tool, args) in [("act", click()), ("launch", json!({"name": "x"})), ("clipboard", json!({"text": "x"}))] {
        let (said, is_error) = d.ask("t", PermissionMode::Plan, tool, args).await;
        assert!(is_error && said.contains("plan mode"), "{said}");
    }
    assert!(ops(&d.board, "t").unwrap().ops.is_empty());
    d.refused("act", json!({"pid": 1, "steps": []}), "act needs steps").await;
    assert!(!d.go("act", click()).await.1);
    let (said, is_error) = d.ask("u", PermissionMode::Default, "act", click()).await;
    assert!(is_error && said.contains("(\"A thread\") is using this desktop (its last action was 0s ago)"), "{said}");
    assert!(!d.ask("u", PermissionMode::Default, "apps", json!({})).await.1);
    let s = &d.board.desktop;
    let later = Instant::now() + LEASE + secs(1);
    assert_eq!(s.claim("u", later), None);
    assert_eq!(s.claim("t", later).unwrap().task, "u");

    set_enabled(&d.board, false).await.unwrap();
    for (tool, args) in [("act", click()), ("launch", json!({"name": "x"})), ("clipboard", json!({})), ("windows", json!({}))] {
        d.refused(tool, args, "turned off").await;
    }
    assert!(d.go("health", json!({})).await.0.contains("turned off"));
    assert_eq!(d.state(), DesktopDriverStatusState::Stopped);
}

#[tokio::test]
async fn nothing_is_done_behind_a_locked_screen() {
    let d = Desk::new(true).await;
    d.refused("windows", json!({}), "is locked").await;
    d.refused("act", click(), "is locked").await;
    d.refused("clipboard", json!({}), "is locked").await;
    let health: Value = serde_json::from_str(&d.go("health", json!({})).await.0).unwrap();
    assert_eq!(health["locked"], true);
    assert!(d.calls("run_steps").is_empty() && d.calls("clipboard_read").is_empty());
    assert_eq!(frame(&d.board, DesktopFramePayload::default()).await.reason.as_deref(), Some("The screen is locked."));
}

#[tokio::test]
async fn a_viewer_is_shown_a_picture_when_it_changed() {
    let d = Desk::new(false).await;
    let asked =
        |known: Option<&str>| DesktopFramePayload { task_id: Some("t".into()), if_none_match: known.map(str::to_owned), ..DesktopFramePayload::default() };
    assert!(frame(&d.board, asked(None)).await.reason.unwrap().contains("isn't running"));
    d.picture("one");
    d.go("read", json!({"pid": 4242, "window_id": 7})).await;
    let first = frame(&d.board, asked(None)).await.frame.unwrap();
    assert_eq!((first.data.as_str(), first.pid, first.window_id, first.width), ("one", Some(4242), Some(7), Some(160.0)));
    let wanted = json!({"pid": 4242, "include_screenshot": true, "window_id": 7, "include_accessibility_tree": false, "display_only": true, "max_image_dimension": 1280});
    assert_eq!(d.calls("get_window_state").pop().unwrap(), wanted);
    let again = frame(&d.board, asked(first.hash.as_deref())).await;
    assert_eq!((again.frame, again.unchanged), (None, Some(true)));
    // What was kept has gone by then.
    d.picture("two");
    held(&d.board.desktop.frames).clear();
    assert_eq!(frame(&d.board, asked(first.hash.as_deref())).await.frame.unwrap().data, "two");
    let whole = DesktopFramePayload { task_id: Some("u".into()), ..DesktopFramePayload::default() };
    assert_eq!(frame(&d.board, whole).await.frame.unwrap().pid, None);
    assert_eq!(d.calls("get_desktop_state").len(), 1);
}

#[tokio::test]
async fn the_driver_is_there_while_it_is_used() {
    let d = Desk::new(false).await;
    let b = &d.board;
    let before = status(b).await;
    assert_eq!((before.enabled, before.driver.state, before.locked), (true, DesktopDriverStatusState::Stopped, Some(false)));
    let checked = check(b).await.unwrap();
    assert_eq!(
        (&checked["check"], &checked["driver"]["state"], &checked["driver"]["tools"]),
        (&json!("accessibility: granted"), &json!("running"), &json!(10))
    );
    d.go("act", click()).await;
    assert_eq!(status(b).await.in_use_by.unwrap().task_id, "t");
    driver::rest(b, IDLE);
    assert_eq!(d.state(), DesktopDriverStatusState::Running);
    driver::rest(b, Duration::ZERO);
    assert_eq!(d.state(), DesktopDriverStatusState::Stopped);
    // It starts again when it is needed, and says so when it goes by itself.
    std::fs::write(format!("{}/dies", d.dir), "").unwrap();
    d.refused("launch", json!({"name": "notes"}), "Cua Driver exited (3): it broke").await;
    while d.state() == DesktopDriverStatusState::Running {
        tokio::task::yield_now().await;
    }
    let now = driver::status(b);
    assert_eq!((now.state, now.error.as_deref(), now.tools), (DesktopDriverStatusState::Failed, Some("Cua Driver exited (3)"), 0));
    script(&format!("{}/cua-driver", d.dir), "#!/bin/sh\nexit 0\n");
    assert!(check(b).await.unwrap()["check"].as_str().unwrap().contains("exited (0)"));
}

/// Serves an archive with these files, as a release.
async fn packed(version: &str, files: &[(&str, &str)]) -> CuaRelease {
    let dir = std::env::temp_dir().join(format!("huntaway-cua-{}", uuid()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    for (name, body) in files {
        script(&dir.join("src").join(name).to_string_lossy(), body);
    }
    let made = std::process::Command::new("tar").arg("-czf").arg(dir.join("a.tar.gz")).arg("-C").arg(dir.join("src")).arg(".").status().unwrap();
    assert!(made.success());
    let bytes = std::fs::read(dir.join("a.tar.gz")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let (size, sha256) = (bytes.len() as u64, hash(&bytes));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/a.tar.gz", listener.local_addr().unwrap());
    let router = axum::Router::new().route("/a.tar.gz", axum::routing::get(async move || bytes));
    tokio::spawn(async move { axum::serve(listener, router).await });
    CuaRelease { version: version.into(), url, bytes: size, sha256 }
}

#[tokio::test]
async fn a_release_is_checked_and_installed() {
    let b = board_with(|c| {
        c.cua_driver = None;
        c.path = "/nowhere".into();
        c.desktop_locked = Some(false);
    })
    .await;
    let try_it = async |r: CuaRelease| {
        begin(&b, r);
        let mut job = b.desktop.install.subscribe();
        let done = job.wait_for(|j| !is_going(j.as_ref())).await.unwrap().clone().unwrap();
        assert!(done.finished_at.is_some());
        done.error.unwrap_or_default()
    };
    let program = [("cua-driver", "#!/bin/sh\necho\n")];
    let good = packed("1.0.0", &program).await;
    assert!(try_it(CuaRelease { sha256: "0".repeat(64), ..good.clone() }).await.contains("SHA-256"));
    assert!(try_it(CuaRelease { bytes: good.bytes - 1, ..good.clone() }).await.contains("bigger than the release's"));
    assert!(try_it(CuaRelease { url: good.url.replace("a.tar", "b.tar"), ..good.clone() }).await.contains("404"));
    assert!(try_it(packed("1.0.0", &[("other", "x")]).await).await.contains("no cua-driver"));
    assert_eq!(driver::find(&b), None);
    let version = || driver::find(&b).and_then(|f| f.version);
    assert_eq!((try_it(good).await.as_str(), version().as_deref()), ("", Some("1.0.0")));
    assert_eq!((try_it(packed("1.10.0", &program).await).await.as_str(), version().as_deref()), ("", Some("1.10.0")));
    let left: Vec<_> = std::fs::read_dir(driver::root(&b)).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, ["1.10.0"]);
    let after = uninstall(&b).await.unwrap();
    assert_eq!((after.installed, after.install), (None, None));
}

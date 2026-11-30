//! apps/server/src/browser/{chrome,page,Browsers,HtmlRender}.test.ts: each task's browser in this machine's Chromium
//! (`system_chrome`; every test is skipped where there's none, and nothing downloads Chrome): CDP over the pipe, the
//! agent's actions on a real page, the `browser` server as a run calls it (through the dispatcher), a viewer's stream
//! over a socket in memory, the desktop app's pane played by a second Chromium's page relayed as the app relays its
//! <webview>, and `html_render`/`html_preview` on the board's server. The pages come from a web server on a free port
//! of 127.0.0.1.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use huntaway_machine::browser::cdp::{CdpPage, SEND_TIMEOUT, str_of};
use huntaway_machine::browser::chrome::{ChromeLaunch, ChromeProcess};
use huntaway_machine::browser::install::ChromeInstall;
use huntaway_machine::browser::page::{self, Go};
use huntaway_machine::browser::snapshot::parse_ref;
use huntaway_machine::browser::{
    BrowserBackend, BrowserError, Browsers, ViewQuery, ViewStart, html, system_chrome, tools,
};
use huntaway_machine::terminal::{Incoming, Outgoing};
use huntaway_mcp::Run;
use huntaway_mcp::calls::{CallInput, Parts, ToolCalls};
use huntaway_mcp::hooks::{NoHooks, NoRules};
use huntaway_mcp::jsonrpc::call_result;
use huntaway_mcp::servers::McpServers;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::rpc::browser::BrowserRole;
use huntaway_runs::dir::RunDir;
use huntaway_runs::repo::RunRepo;
use huntaway_runs::{NewRun, RunKind, RunPhase};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

const AT: &str = "2026-11-12T00:00:00.000Z";
const TIMEOUT: Duration = Duration::from_secs(60);

// ---- a web server of pages ------------------------------------------------------------------------------------------

/// A web server of `pages` on a free port of 127.0.0.1 that records the paths it was asked for; until dropped.
struct Site {
    url: String,
    hits: Arc<Mutex<Vec<String>>>,
    serving: tokio::task::JoinHandle<()>,
}

impl Drop for Site {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

async fn site(pages: &[(&str, &str)]) -> Site {
    let pages: Arc<HashMap<String, String>> = Arc::new(
        pages
            .iter()
            .map(|(p, b)| ((*p).to_owned(), (*b).to_owned()))
            .collect(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let hits: Arc<Mutex<Vec<String>>> = Arc::default();
    let h = hits.clone();
    let serving = tokio::spawn(async move {
        while let Ok((mut conn, _)) = listener.accept().await {
            let (pages, hits) = (pages.clone(), h.clone());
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
                hits.lock().unwrap().push(path.clone());
                let (status, body) = match pages.get(&path) {
                    Some(b) => ("200 OK", b.clone()),
                    None => ("404 Not Found", "not found".to_owned()),
                };
                let answer = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = conn.write_all(answer.as_bytes()).await;
            });
        }
    });
    Site { url, hits, serving }
}

const PAGES: &[(&str, &str)] = &[
    (
        "/",
        r#"<!doctype html><title>Form</title><h1>Sign up</h1><label>Name <input id="name"></label>
<button style="position:absolute;left:10px;top:200px;width:200px;height:60px" onclick="document.title = 'Hello ' + document.getElementById('name').value">Greet</button>
<a href="/second">Next page</a>"#,
    ),
    (
        "/second",
        "<!doctype html><title>Second</title><p>second page</p>",
    ),
    (
        "/blank",
        r#"<!doctype html><title>Opener</title><a href="/second" target="_blank">New window</a>"#,
    ),
    (
        "/alert",
        r#"<!doctype html><title>Alerts</title><button onclick="alert('hi')">Alert</button><input id="field">"#,
    ),
];

// ---- the board ------------------------------------------------------------------------------------------------------

/// The board's MCP area on a database in memory, with this machine's Chromium (or `chrome`) as the tasks' browser.
struct Board {
    tmp: tempfile::TempDir,
    db: Arc<Db>,
    dirs: Arc<RunDir>,
    runs: RunRepo,
    servers: Arc<McpServers>,
    calls: Arc<ToolCalls>,
    browsers: Arc<Browsers>,
}

impl Drop for Board {
    fn drop(&mut self) {
        // Panics don't unwind in these builds: a Chrome left behind ends with its pipe when the test process does.
        let b = self.browsers.clone();
        let _ = std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(b.shutdown())
        })
        .join();
    }
}

fn board_with(chrome: PathBuf) -> Board {
    let tmp = tempfile::tempdir().unwrap();
    let db = Arc::new(Db::memory(Arc::new(Events::new())));
    let dirs = Arc::new(RunDir::with_boot(
        tmp.path().join("runs"),
        Some("boot".into()),
        "0.1.0",
    ));
    let servers = Arc::new(McpServers::new("0.1.0"));
    huntaway_mcp::builtin::register(&servers, db.clone());
    let install = Arc::new(ChromeInstall::new(
        tmp.path(),
        Some(chrome),
        None,
        "linux-x64",
    ));
    let browsers = Browsers::new(db.clone(), tmp.path(), install, false);
    tools::register(&servers, browsers.clone());
    html::register(&servers, browsers.clone(), tmp.path().to_owned());
    let calls = Arc::new(ToolCalls::new(Parts {
        db: db.clone(),
        dirs: dirs.clone(),
        servers: servers.clone(),
        hooks: Arc::new(NoHooks),
        rules: Arc::new(NoRules),
        host_id: "host-id".into(),
        host_name: "TestHost".into(),
    }));
    Board {
        runs: RunRepo::new(db.clone()),
        tmp,
        db,
        dirs,
        servers,
        calls,
        browsers,
    }
}

/// The board with this machine's Chromium; None (the test is skipped) where there's none.
fn board() -> Option<Board> {
    match system_chrome() {
        Some(c) => Some(board_with(c)),
        None => {
            eprintln!("no Chromium on this machine: skipped");
            None
        }
    }
}

/// What a tool's call said: its text, whether it's an error, its images' types.
#[derive(Debug, Clone, PartialEq)]
struct Said {
    text: String,
    error: bool,
    images: Vec<String>,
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
        self.exec(
            "INSERT INTO tasks (id, profile_id, title, status, running, last_activity_at, created_at, updated_at)
             VALUES (?1, 'p', 'A task', 'in_progress', 1, ?2, ?2, ?2)",
            &[&task, &AT],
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

    async fn call_on(&self, server: &str, run: &Run, tool: &str, args: Value) -> Said {
        let result = self
            .calls
            .call(CallInput {
                call_id: uuid::Uuid::new_v4().to_string(),
                run: run.id.clone(),
                server: server.into(),
                tool: tool.into(),
                args,
                answer: None,
            })
            .await;
        let v = call_result(&result, server);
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

    async fn call(&self, run: &Run, tool: &str, args: Value) -> Said {
        self.call_on("browser", run, tool, args).await
    }
}

/// The ref of the outline's line that has `text`.
fn ref_of(outline: &str, text: &str) -> String {
    let line = outline
        .lines()
        .find(|l| l.contains(text))
        .unwrap_or_else(|| panic!("no {text} in:\n{outline}"));
    let at = line
        .find("[ref=")
        .unwrap_or_else(|| panic!("no ref on: {line}"));
    line[at + 5..].split(']').next().unwrap().to_owned()
}

// ---- a socket in memory ---------------------------------------------------------------------------------------------

/// A viewer's or a pane's socket: what the test sends, and what the server sent.
struct Sock {
    send: Option<mpsc::Sender<Incoming>>,
    sent: mpsc::Receiver<Outgoing>,
    /// The last few frames passed over (text and closes), said when the socket closes before what was waited for.
    passed: Vec<String>,
}

impl Sock {
    async fn send(&self, text: &str) {
        self.send
            .as_ref()
            .unwrap()
            .send(Incoming::Text(text.into()))
            .await
            .unwrap();
    }

    fn hang_up(&mut self) {
        self.send = None;
    }

    async fn next(&mut self) -> Outgoing {
        let got = tokio::time::timeout(TIMEOUT, self.sent.recv())
            .await
            .unwrap_or_else(|_| panic!("the server sent nothing after {:?}", self.passed));
        let Some(got) = got else {
            panic!("the socket closed after {:?}", self.passed);
        };
        let said = match &got {
            Outgoing::Text(t) => t.chars().take(200).collect(),
            Outgoing::Close(code, why) => format!("close {code} {why}"),
            Outgoing::Binary(b) => format!("{} bytes", b.len()),
        };
        if self.passed.len() == 8 {
            self.passed.remove(0);
        }
        self.passed.push(said);
        got
    }

    /// The next JSON frame of `kind` (binary frames and others passed over).
    async fn next_json(&mut self, kind: &str) -> Value {
        loop {
            if let Outgoing::Text(t) = self.next().await
                && let Ok(v) = serde_json::from_str::<Value>(&t)
                && v["type"] == kind
            {
                return v;
            }
        }
    }

    async fn next_frame(&mut self) -> Vec<u8> {
        loop {
            if let Outgoing::Binary(b) = self.next().await {
                return b;
            }
        }
    }
}

/// Serve `ticket` on a socket in memory: the socket, and the server's side running.
fn serve(
    browsers: &Arc<Browsers>,
    ticket: &str,
    query: ViewQuery,
) -> (Sock, tokio::task::JoinHandle<()>) {
    let s = browsers.prepare(ticket).unwrap();
    let (send, from) = mpsc::channel(64);
    let (to, sent) = mpsc::channel(64);
    let running = tokio::spawn(s.run(query, from, to));
    (
        Sock {
            send: Some(send),
            sent,
            passed: Vec::new(),
        },
        running,
    )
}

fn query(width: i64, height: i64, url: Option<&str>) -> ViewQuery {
    ViewQuery {
        width,
        height,
        url: url.map(str::to_owned),
    }
}

fn mouse(action: &str, x: i64, y: i64) -> String {
    let buttons = if action == "down" { 1 } else { 0 };
    format!(
        r#"{{"type":"mouse","action":"{action}","x":{x},"y":{y},"button":"left","buttons":{buttons},"clickCount":1,"modifiers":0}}"#
    )
}

// ---- chrome.test.ts -------------------------------------------------------------------------------------------------

fn launch(executable: PathBuf, profile: &Path) -> ChromeLaunch {
    ChromeLaunch {
        executable,
        profile_dir: profile.to_owned(),
        sandbox: false,
        proxy: None,
    }
}

/// A fresh page of a Chrome of its own, attached and prepared.
async fn fresh_page(chrome: &ChromeProcess) -> CdpPage {
    let made = chrome
        .cdp
        .send(
            "Target.createTarget",
            json!({"url": "about:blank"}),
            None,
            SEND_TIMEOUT,
        )
        .await
        .unwrap();
    let attached = chrome
        .cdp
        .send(
            "Target.attachToTarget",
            json!({"targetId": str_of(&made, "targetId"), "flatten": true}),
            None,
            SEND_TIMEOUT,
        )
        .await
        .unwrap();
    let page = CdpPage::of(&chrome.cdp, Some(str_of(&attached, "sessionId").to_owned()));
    page::prepare_page(&page).await.unwrap();
    page
}

#[tokio::test]
async fn chrome_speaks_cdp_over_the_pipe_makes_a_page_loads_it_reads_it() {
    let Some(exe) = system_chrome() else { return };
    let profile = tempfile::tempdir().unwrap();
    let chrome = ChromeProcess::start(&launch(exe, profile.path()));
    let version = chrome
        .cdp
        .send("Browser.getVersion", json!({}), None, SEND_TIMEOUT)
        .await
        .unwrap();
    assert!(
        str_of(&version, "product").contains("Chrome"),
        "{version:?}"
    );
    let page = fresh_page(&chrome).await;
    // Page.navigate answers before the new document has loaded: its load is waited for.
    let mut events = page.subscribe();
    page.send(
        "Page.navigate",
        json!({"url": "data:text/html,<title>Hi</title><p>there</p>"}),
    )
    .await
    .unwrap();
    let loaded = page
        .next_event(&mut events, |e| e.method == "Page.loadEventFired", TIMEOUT)
        .await;
    assert!(loaded.is_some(), "the page loaded");
    let r = page
        .send(
            "Runtime.evaluate",
            json!({"expression": "document.title", "returnByValue": true}),
        )
        .await
        .unwrap();
    assert_eq!(r["result"], json!({"type": "string", "value": "Hi"}));
    chrome.shutdown().await;
    assert!(chrome.cdp.status().is_some());
}

#[tokio::test]
async fn a_program_that_isnt_there_fails_its_commands_with_why() {
    let chrome = ChromeProcess::start(&launch("/nonexistent/chrome".into(), Path::new("/tmp")));
    let e = chrome
        .cdp
        .send("Browser.getVersion", json!({}), None, SEND_TIMEOUT)
        .await
        .unwrap_err();
    assert!(e.reason().contains("Chrome"), "{e:?}");
}

// ---- page.test.ts ---------------------------------------------------------------------------------------------------

const FORM_HTML: &str = r#"<!doctype html><title>Form</title>
<h1>Sign up</h1>
<label>Name <input id="name" value="old"></label>
<button onclick="document.title = 'Hello ' + document.getElementById('name').value">Greet</button>
<a href="second.html">Next page</a>
<div style="height: 3000px"></div><p id="end">The end</p>"#;

/// A fresh Chromium page, prepared, with the form's file:// address.
async fn with_page() -> Option<(tempfile::TempDir, ChromeProcess, CdpPage, String)> {
    let exe = system_chrome()?;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("form.html"), FORM_HTML).unwrap();
    std::fs::write(
        dir.path().join("second.html"),
        "<title>Second</title><p>second page</p>",
    )
    .unwrap();
    std::fs::create_dir(dir.path().join("profile")).unwrap();
    let chrome = ChromeProcess::start(&launch(exe, &dir.path().join("profile")));
    let page = fresh_page(&chrome).await;
    let form = format!("file://{}/form.html", dir.path().display());
    Some((dir, chrome, page, form))
}

#[tokio::test]
async fn a_page_reads_as_an_outline_with_refs_and_clicks_types_and_presses_keys_on_them() {
    let Some((_dir, chrome, page, form)) = with_page().await else {
        return;
    };
    page::navigate(&page, &form).await.unwrap();
    let outline = page::snapshot(&page).await.unwrap();
    let general = regex_lite_e(&outline);
    assert_eq!(
        general,
        [
            r#"- heading "Sign up" [level=1] [ref=e]"#,
            "- LabelText [ref=e]",
            "  - text: Name",
            r#"  - textbox "Name" value="old" [ref=e]"#,
            r#"- button "Greet" [ref=e]"#,
            r#"- link "Next page" [ref=e]"#,
            "- paragraph [ref=e]: The end",
        ]
        .join("\n")
    );
    page::type_text(
        &page,
        Some(&ref_of(&outline, r#"textbox "Name""#)),
        "Ada",
        true,
        false,
    )
    .await
    .unwrap();
    page::click(&page, &ref_of(&outline, r#"button "Greet""#), 1)
        .await
        .unwrap();
    assert_eq!(page::page_info(&page).await.unwrap().title, "Hello Ada");
    // A click that navigates waits for the new page.
    page::click(&page, &ref_of(&outline, r#"link "Next page""#), 1)
        .await
        .unwrap();
    assert_eq!(page::page_info(&page).await.unwrap().title, "Second");
    page::history(&page, Go::Back).await.unwrap();
    assert_eq!(page::page_info(&page).await.unwrap().title, "Form");
    // Keys: Tab moves the focus to the input.
    page::press(&page, "Tab").await.unwrap();
    assert_eq!(
        page::evaluate(&page, "document.activeElement.id")
            .await
            .unwrap()
            .text,
        "name"
    );
    let refused = page::press(&page, "NotAKey").await.unwrap_err();
    assert!(refused.reason().contains("isn't a key"));
    chrome.shutdown().await;
}

/// `e<digits>` as `e`, as the TypeScript's test compares outlines.
fn regex_lite_e(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == 'e' {
            while chars.peek().is_some_and(char::is_ascii_digit) {
                chars.next();
            }
        }
    }
    out
}

#[tokio::test]
async fn a_page_scrolls_evaluates_with_what_it_threw_and_takes_a_picture() {
    let Some((_dir, chrome, page, form)) = with_page().await else {
        return;
    };
    page::navigate(&page, &form).await.unwrap();
    page::scroll(&page, None, 0.0, 1000.0).await.unwrap();
    let y: f64 = page::evaluate(&page, "Math.round(scrollY)")
        .await
        .unwrap()
        .text
        .parse()
        .unwrap();
    assert!(y > 0.0);
    let outline = page::snapshot(&page).await.unwrap();
    page::scroll(&page, Some(&ref_of(&outline, "The end")), 0.0, 0.0)
        .await
        .unwrap();
    assert_eq!(
        page::evaluate(
            &page,
            "document.getElementById('end').getBoundingClientRect().top < innerHeight"
        )
        .await
        .unwrap()
        .text,
        "true"
    );
    let promised = page::evaluate(&page, "Promise.resolve({ a: 1 })")
        .await
        .unwrap();
    assert!(promised.ok);
    assert_eq!(promised.text, "{\n  \"a\": 1\n}");
    let thrown = page::evaluate(&page, "nope.nope").await.unwrap();
    assert!(!thrown.ok);
    assert!(
        thrown.text.contains("nope is not defined"),
        "{}",
        thrown.text
    );
    let png = page::screenshot(&page).await.unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(png)
        .unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
    // A stale or bad ref says so.
    assert!(
        page::click(&page, "e999999", 1)
            .await
            .unwrap_err()
            .reason()
            .contains("take a new snapshot")
    );
    assert!(
        page::click(&page, "button", 1)
            .await
            .unwrap_err()
            .reason()
            .contains("isn't a ref")
    );
    assert_eq!(parse_ref("e12"), Some(12));
    chrome.shutdown().await;
}

#[tokio::test]
async fn a_page_that_cant_load_says_why() {
    let Some((_dir, chrome, page, _)) = with_page().await else {
        return;
    };
    let e = page::navigate(&page, "http://127.0.0.1:2/")
        .await
        .unwrap_err();
    assert!(e.reason().contains("didn't load: net::ERR_"), "{e:?}");
    chrome.shutdown().await;
}

#[tokio::test]
async fn a_host_that_never_answers_is_stopped_and_the_page_goes_on_working() {
    let Some((_dir, chrome, page, _)) = with_page().await else {
        return;
    };
    // A server that takes the connection and never answers.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let held = tokio::spawn(async move {
        let mut kept = Vec::new();
        while let Ok((c, _)) = listener.accept().await {
            kept.push(c);
        }
    });
    let e = page::navigate(&page, &format!("http://127.0.0.1:{port}/"))
        .await
        .unwrap_err();
    assert!(e.reason().contains("so it was stopped"), "{e:?}");
    assert_eq!(page::evaluate(&page, "1 + 1").await.unwrap().text, "2");
    held.abort();
    chrome.shutdown().await;
}

// ---- Browsers.test.ts -----------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_browser_server_its_tools_open_the_tasks_page_read_it_act_on_it_and_show_it() {
    let Some(b) = board() else { return };
    let s = site(PAGES).await;
    let url = &s.url;
    assert!(b.servers.serves("browser").await);
    let agent = b.fake_agent();
    let task = agent.task_id.clone();
    assert_eq!(b.browsers.state(&task), None);

    let opened = b.call(&agent, "navigate", json!({"url": url})).await;
    assert!(!opened.error, "{}", opened.text);
    assert!(
        opened
            .text
            .contains(&format!("The page is now Form ({url}/)")),
        "{}",
        opened.text
    );
    let outline = b.call(&agent, "snapshot", json!({})).await.text;
    assert!(outline.contains(r#"- button "Greet""#), "{outline}");
    let typed = b
        .call(
            &agent,
            "type",
            json!({"ref": ref_of(&outline, r#"textbox "Name""#), "text": "Ada"}),
        )
        .await;
    assert!(typed.text.contains("Typed 3 characters"), "{}", typed.text);
    let clicked = b
        .call(
            &agent,
            "click",
            json!({"ref": ref_of(&outline, r#"button "Greet""#)}),
        )
        .await;
    assert!(
        clicked.text.contains("The page is now Hello Ada"),
        "{}",
        clicked.text
    );
    let next = b
        .call(
            &agent,
            "click",
            json!({"ref": ref_of(&outline, r#"link "Next page""#)}),
        )
        .await;
    assert!(
        next.text
            .contains(&format!("The page is now Second ({url}/second)")),
        "{}",
        next.text
    );
    // Back comes from the back/forward cache, as the page was.
    let back = b.call(&agent, "navigate", json!({"go": "back"})).await;
    assert!(
        back.text.contains("The page is now Hello Ada"),
        "{}",
        back.text
    );
    assert_eq!(
        b.call(&agent, "evaluate", json!({"expression": "1 + 1"}))
            .await,
        Said {
            text: "2".into(),
            error: false,
            images: vec![]
        }
    );
    let shot = b.call(&agent, "screenshot", json!({})).await;
    assert_eq!(shot.images, vec!["image/png"]);

    // What it can't do says so.
    assert!(
        b.call(&agent, "navigate", json!({"url": "file:///etc/passwd"}))
            .await
            .error
    );
    assert!(
        b.call(&agent, "click", json!({"ref": "e999999"}))
            .await
            .text
            .contains("take a new snapshot")
    );
    assert!(
        b.call(&agent, "press", json!({"key": "Hyper+q"}))
            .await
            .text
            .contains("isn't a key")
    );

    let state = b.browsers.state(&task).unwrap();
    assert_eq!(
        (state.backend, state.url.as_str(), state.title.as_str()),
        (
            BrowserBackend::Headless,
            format!("{url}/").as_str(),
            "Hello Ada"
        )
    );
    assert!(
        b.call(&agent, "close", json!({}))
            .await
            .text
            .contains("Closed")
    );
    assert_eq!(b.browsers.state(&task), None);
    // The next call opens it again where it was.
    let again = b.call(&agent, "snapshot", json!({})).await;
    assert!(
        again.text.contains(&format!("Form ({url}/)")),
        "{}",
        again.text
    );
}

#[tokio::test]
async fn a_viewer_gets_the_page_as_frames_and_its_address_and_title_and_its_clicks_reach_the_page()
{
    let Some(b) = board() else { return };
    let s = site(PAGES).await;
    let agent = b.fake_agent();
    let task = agent.task_id.clone();
    let ticket = b
        .browsers
        .ticket(&task, BrowserRole::View, ViewStart::default())
        .unwrap();
    let (mut sock, viewer) = serve(&b.browsers, &ticket, query(640, 480, Some(&s.url)));
    assert_eq!(
        sock.next_json("viewport").await,
        json!({"type": "viewport", "width": 640, "height": 480})
    );
    let first = sock.next_frame().await;
    assert_eq!(&first[..2], &[0xff, 0xd8]);
    sock.send(r#"{"type":"ack"}"#).await;
    // The ticket was used.
    assert_eq!(
        b.browsers.prepare(&ticket).err(),
        Some(BrowserError::TicketInvalid)
    );

    // The agent types; the viewer clicks the button (in the middle of it) and sees the title change.
    let outline = b.call(&agent, "snapshot", json!({})).await.text;
    b.call(
        &agent,
        "type",
        json!({"ref": ref_of(&outline, r#"textbox "Name""#), "text": "Bo"}),
    )
    .await;
    for action in ["down", "up"] {
        sock.send(&mouse(action, 110, 230)).await;
    }
    sock.send(r#"{"type":"ack"}"#).await;
    loop {
        let p = sock.next_json("page").await;
        if p["title"] == "Hello Bo" {
            break;
        }
        sock.send(r#"{"type":"ack"}"#).await;
    }
    assert_eq!(b.browsers.state(&task).unwrap().watching, 1);
    sock.hang_up();
    viewer.await.unwrap();
    assert_eq!(b.browsers.state(&task).unwrap().watching, 0);
}

#[tokio::test]
async fn the_desktop_apps_pane_takes_the_tasks_page_and_the_agent_drives_it() {
    let Some(b) = board() else { return };
    let s = site(PAGES).await;
    let url = s.url.clone();
    let agent = b.fake_agent();
    let task = agent.task_id.clone();
    b.call(&agent, "navigate", json!({"url": format!("{url}/second")}))
        .await;
    // A viewer of the headless page.
    let ticket = b
        .browsers
        .ticket(&task, BrowserRole::View, ViewStart::default())
        .unwrap();
    let (mut watcher, watching) = serve(&b.browsers, &ticket, query(640, 480, None));
    watcher.next_json("viewport").await;

    // The "desktop app": a page of another Chromium, whose session's commands and events go over the socket.
    let profile = tempfile::tempdir().unwrap();
    let desk = ChromeProcess::start(&launch(system_chrome().unwrap(), profile.path()));
    let pane = fresh_page(&desk).await;
    page::navigate(&pane, &format!("{url}/")).await.unwrap();
    let mut loads = pane.subscribe();
    let ticket = b
        .browsers
        .ticket(&task, BrowserRole::Desktop, ViewStart::default())
        .unwrap();
    let (mut sock, attached) = serve(&b.browsers, &ticket, query(1, 1, None));
    let relay = {
        let pane = pane.clone();
        let mut events = pane.subscribe();
        let send = sock.send.clone().unwrap();
        let mut sent = std::mem::replace(&mut sock.sent, mpsc::channel(1).1);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    e = events.recv() => {
                        let Some(e) = e else { return };
                        if e.session_id == pane.session {
                            let m = json!({"method": e.method, "params": e.params}).to_string();
                            if send.send(Incoming::Text(m)).await.is_err() { return; }
                        }
                    }
                    f = sent.recv() => {
                        let Some(Outgoing::Text(f)) = f else {
                            if f.is_none() { return; }
                            continue;
                        };
                        let m: Value = serde_json::from_str(&f).unwrap();
                        let answer = pane.send(m["method"].as_str().unwrap(), m["params"].clone()).await;
                        let reply = match answer {
                            Ok(r) => json!({"id": m["id"], "result": r}),
                            Err(e) => json!({"id": m["id"], "error": {"message": e.reason()}}),
                        };
                        if send.send(Incoming::Text(reply.to_string())).await.is_err() { return; }
                    }
                }
            }
        })
    };

    // The viewer is told, and the pane loads the page the agent was on.
    assert_eq!(
        watcher.next_json("desktop").await,
        json!({"type": "desktop"})
    );
    watching.await.unwrap();
    pane.next_event(&mut loads, |e| e.method == "Page.loadEventFired", TIMEOUT)
        .await
        .expect("the pane loaded the agent's page");
    assert_eq!(page::page_info(&pane).await.unwrap().title, "Second");
    assert_eq!(
        b.browsers.state(&task).unwrap().backend,
        BrowserBackend::Desktop
    );
    // The agent's tools act on the pane now.
    let went = b
        .call(&agent, "navigate", json!({"url": format!("{url}/")}))
        .await;
    assert!(
        went.text
            .contains("(in the user's desktop app, beside the thread)"),
        "{}",
        went.text
    );
    assert_eq!(page::page_info(&pane).await.unwrap().title, "Form");
    assert!(
        b.call(&agent, "close", json!({}))
            .await
            .text
            .contains("it's theirs to close")
    );

    // Once the pane goes, the next call opens a headless page where the pane was.
    relay.abort();
    sock.hang_up();
    attached.await.unwrap();
    let back = b.call(&agent, "snapshot", json!({})).await;
    assert!(
        back.text.contains(&format!("Form ({url}/)")),
        "{}",
        back.text
    );
    assert_eq!(
        b.browsers.state(&task).unwrap().backend,
        BrowserBackend::Headless
    );
    desk.shutdown().await;
}

#[tokio::test]
async fn a_viewer_opens_web_pages_only_not_the_hosts_files() {
    let Some(b) = board() else { return };
    let agent = b.fake_agent();
    let task = agent.task_id.clone();
    let ticket = b
        .browsers
        .ticket(&task, BrowserRole::View, ViewStart::default())
        .unwrap();
    // The start address is passed over, and the page opens blank.
    let (mut sock, _viewer) = serve(
        &b.browsers,
        &ticket,
        query(640, 480, Some("file:///etc/hostname")),
    );
    sock.next_json("viewport").await;
    assert_eq!(b.browsers.state(&task).unwrap().url, "about:blank");
    sock.send(r#"{"type":"navigate","url":"file:///etc/hostname"}"#)
        .await;
    let e = sock.next_json("error").await;
    assert!(
        e["message"]
            .as_str()
            .unwrap()
            .contains("isn't a web address")
    );
    sock.send(r#"{"type":"navigate","url":"chrome://version"}"#)
        .await;
    let e = sock.next_json("error").await;
    assert!(
        e["message"]
            .as_str()
            .unwrap()
            .contains("isn't a web address")
    );
    assert_eq!(b.browsers.state(&task).unwrap().url, "about:blank");
    sock.hang_up();
}

#[tokio::test]
async fn a_dialog_the_page_shows_is_told_to_the_agent_once() {
    let Some(b) = board() else { return };
    let s = site(PAGES).await;
    let agent = b.fake_agent();
    b.call(
        &agent,
        "navigate",
        json!({"url": format!("{}/alert", s.url)}),
    )
    .await;
    let outline = b.call(&agent, "snapshot", json!({})).await.text;
    let clicked = b
        .call(
            &agent,
            "click",
            json!({"ref": ref_of(&outline, r#"button "Alert""#)}),
        )
        .await;
    assert!(
        clicked
            .text
            .contains("The page showed a dialog, which was accepted: alert: hi"),
        "{}",
        clicked.text
    );
    let next = b
        .call(
            &agent,
            "type",
            json!({"ref": ref_of(&outline, "textbox"), "text": "x"}),
        )
        .await;
    assert!(!next.text.contains("dialog"), "{}", next.text);
}

#[tokio::test]
async fn a_viewer_is_let_go_when_its_page_closes_and_connects_again_to_the_new_one() {
    let Some(b) = board() else { return };
    let s = site(PAGES).await;
    let agent = b.fake_agent();
    let task = agent.task_id.clone();
    b.call(&agent, "navigate", json!({"url": s.url})).await;
    let ticket = b
        .browsers
        .ticket(&task, BrowserRole::View, ViewStart::default())
        .unwrap();
    let (mut sock, viewer) = serve(&b.browsers, &ticket, query(640, 480, None));
    sock.next_frame().await;
    b.call(&agent, "close", json!({})).await;
    // The socket closes as "service restart", and the relay ends.
    loop {
        if let Outgoing::Close(code, _) = sock.next().await {
            assert_eq!(code, 1012);
            break;
        }
    }
    viewer.await.unwrap();
    assert_eq!(b.browsers.state(&task).map_or(0, |s| s.watching), 0);
    // The agent opens the page again; a new viewer gets its frames.
    b.call(
        &agent,
        "navigate",
        json!({"url": format!("{}/second", s.url)}),
    )
    .await;
    let ticket = b
        .browsers
        .ticket(&task, BrowserRole::View, ViewStart::default())
        .unwrap();
    let (mut again, _v) = serve(&b.browsers, &ticket, query(640, 480, None));
    let frame = again.next_frame().await;
    assert_eq!(&frame[..2], &[0xff, 0xd8]);
    assert_eq!(b.browsers.state(&task).unwrap().title, "Second");
    again.hang_up();
}

#[tokio::test]
async fn a_reap_while_chrome_is_starting_for_a_page_leaves_that_chrome_alone() {
    let Some(exe) = system_chrome() else { return };
    // A Chrome that says it has started (into one FIFO) and waits for the test (on another) before it runs.
    let dir = tempfile::tempdir().unwrap();
    let (started, go) = (dir.path().join("started"), dir.path().join("go"));
    for f in [&started, &go] {
        assert!(
            std::process::Command::new("mkfifo")
                .arg(f)
                .status()
                .unwrap()
                .success()
        );
    }
    let bin = dir.path().join("chrome");
    huntaway_platform::proc::write_executable(
        &bin,
        format!(
            "#!/bin/sh\necho started > {}\nread line < {}\nexec {} \"$@\"\n",
            started.display(),
            go.display(),
            exe.display()
        ),
    )
    .unwrap();
    let b = board_with(bin);
    let s = site(PAGES).await;
    let agent = b.fake_agent();
    let task = agent.task_id.clone();
    let opening = {
        let (browsers, task, url) = (b.browsers.clone(), task.clone(), s.url.clone());
        tokio::spawn(async move { browsers.page(&task, Some(&url)).await.map(|_| ()) })
    };
    let started_ = started.clone();
    tokio::task::spawn_blocking(move || std::fs::read_to_string(started_).unwrap())
        .await
        .unwrap();
    // The reap waits for the page being opened, then sees it.
    let reaping = {
        let browsers = b.browsers.clone();
        tokio::spawn(async move { browsers.reap().await })
    };
    tokio::task::spawn_blocking(move || std::fs::write(go, "go\n").unwrap())
        .await
        .unwrap();
    opening.await.unwrap().unwrap();
    reaping.await.unwrap();
    assert_eq!(
        b.browsers.state(&task).unwrap().backend,
        BrowserBackend::Headless
    );
    assert!(
        b.call(&agent, "snapshot", json!({}))
            .await
            .text
            .contains("Form")
    );
}

#[tokio::test]
async fn two_viewers_of_one_page_follow_its_size_whichever_gave_it() {
    let Some(b) = board() else { return };
    let s = site(PAGES).await;
    let agent = b.fake_agent();
    let task = agent.task_id.clone();
    b.call(&agent, "navigate", json!({"url": s.url})).await;
    let t = b
        .browsers
        .ticket(&task, BrowserRole::View, ViewStart::default())
        .unwrap();
    let (mut a, _va) = serve(&b.browsers, &t, query(400, 700, None));
    assert_eq!(
        a.next_json("viewport").await,
        json!({"type": "viewport", "width": 400, "height": 700})
    );
    let t = b
        .browsers
        .ticket(&task, BrowserRole::View, ViewStart::default())
        .unwrap();
    let (mut bb, _vb) = serve(&b.browsers, &t, query(1200, 800, None));
    assert_eq!(
        bb.next_json("viewport").await,
        json!({"type": "viewport", "width": 1200, "height": 800})
    );
    // The first is told the page's new size, which it maps its pointer onto.
    assert_eq!(
        a.next_json("viewport").await,
        json!({"type": "viewport", "width": 1200, "height": 800})
    );
    // And back, when the first resizes.
    a.send(r#"{"type":"resize","width":500,"height":600}"#)
        .await;
    assert_eq!(
        bb.next_json("viewport").await,
        json!({"type": "viewport", "width": 500, "height": 600})
    );
    a.hang_up();
    bb.hang_up();
}

#[tokio::test]
async fn a_link_that_opens_a_window_opens_in_the_tasks_page_and_no_other_page_is_left() {
    let Some(b) = board() else { return };
    let s = site(PAGES).await;
    let agent = b.fake_agent();
    let task = agent.task_id.clone();
    b.call(
        &agent,
        "navigate",
        json!({"url": format!("{}/blank", s.url)}),
    )
    .await;
    let t = b
        .browsers
        .ticket(&task, BrowserRole::View, ViewStart::default())
        .unwrap();
    let (mut sock, _v) = serve(&b.browsers, &t, query(640, 480, None));
    sock.next_json("viewport").await;
    let outline = b.call(&agent, "snapshot", json!({})).await.text;
    b.call(
        &agent,
        "click",
        json!({"ref": ref_of(&outline, r#"link "New window""#)}),
    )
    .await;
    let second = format!("{}/second", s.url);
    loop {
        let p = sock.next_json("page").await;
        if p["url"] == second.as_str() && p["loading"] == false {
            break;
        }
    }
    assert_eq!(b.browsers.open_pages().await, 1);
    sock.hang_up();
}

#[tokio::test]
async fn a_page_that_didnt_load_keeps_the_address_it_was_asked_for_not_chromes_error_page() {
    let Some(b) = board() else { return };
    let agent = b.fake_agent();
    let went = b
        .call(&agent, "navigate", json!({"url": "http://127.0.0.1:2/"}))
        .await;
    assert!(went.error);
    assert_eq!(
        b.browsers.state(&agent.task_id).unwrap().url,
        "http://127.0.0.1:2/"
    );
}

#[tokio::test]
async fn an_address_a_desktop_pane_reports_that_isnt_a_web_pages_isnt_kept() {
    let Some(b) = board() else { return };
    let agent = b.fake_agent();
    let task = agent.task_id.clone();
    // A "pane" that answers every command with nothing and says it went to a file.
    let t = b
        .browsers
        .ticket(&task, BrowserRole::Desktop, ViewStart::default())
        .unwrap();
    let (mut pane, attached) = serve(&b.browsers, &t, query(1, 1, None));
    loop {
        let Outgoing::Text(f) = pane.next().await else {
            continue;
        };
        let m: Value = serde_json::from_str(&f).unwrap();
        pane.send(&json!({"id": m["id"], "result": {}}).to_string())
            .await;
        if m["method"] == "Page.getFrameTree" {
            pane.send(
                &json!({"method": "Page.frameNavigated", "params": {"frame": {"id": "F", "url": "file:///etc/os-release"}}})
                    .to_string(),
            )
            .await;
            pane.hang_up();
            break;
        }
    }
    attached.await.unwrap();
    // The next page opens blank.
    b.call(&agent, "snapshot", json!({})).await;
    assert_eq!(b.browsers.state(&task).unwrap().url, "about:blank");
}

#[tokio::test]
async fn a_panes_answer_bigger_than_a_websocket_message_comes_in_parts_and_the_snapshot_gets_all_of_it()
 {
    use huntaway_shared::pane_parts::{PaneFrame, pane_parts};
    let Some(b) = board() else { return };
    let agent = b.fake_agent();
    let task = agent.task_id.clone();
    let t = b
        .browsers
        .ticket(&task, BrowserRole::Desktop, ViewStart::default())
        .unwrap();
    let (mut pane, _attached) = serve(&b.browsers, &t, query(1, 1, None));
    // A long page's tree, as a pane relays it: 20 MiB of JSON, over the listener's 16 MiB a message.
    let mut nodes = vec![
        json!({"nodeId": "1", "role": {"value": "heading"}, "name": {"value": "The last row"}}),
    ];
    nodes.extend((0..100_000).map(|i| {
        json!({"nodeId": format!("r{i}"), "ignored": true, "role": {"value": "row"}, "name": {"value": "x".repeat(150)}})
    }));
    let tree = json!({"nodes": nodes});
    let (tracking_tx, tracking) = tokio::sync::oneshot::channel::<()>();
    let sizes: Arc<Mutex<Vec<usize>>> = Arc::default();
    let send = pane.send.clone().unwrap();
    let mut sent = std::mem::replace(&mut pane.sent, mpsc::channel(1).1);
    let seen = sizes.clone();
    let answering = tokio::spawn(async move {
        let mut tracking_tx = Some(tracking_tx);
        while let Some(out) = sent.recv().await {
            let Outgoing::Text(f) = out else { continue };
            let m: Value = serde_json::from_str(&f).unwrap();
            if m["method"] == "Page.getFrameTree"
                && let Some(t) = tracking_tx.take()
            {
                let _ = t.send(());
            }
            let big = m["method"] == "Accessibility.getFullAXTree";
            let text = json!({"id": m["id"], "result": if big { tree.clone() } else { json!({}) }})
                .to_string();
            if big {
                seen.lock().unwrap().push(text.len());
            }
            for part in pane_parts(&text).unwrap() {
                let frame = match part {
                    PaneFrame::Text(t) => Incoming::Text(t.into_owned()),
                    PaneFrame::Binary(bytes) => Incoming::Binary(bytes.to_vec()),
                };
                if send.send(frame).await.is_err() {
                    return;
                }
            }
        }
    });
    // The pane is the task's page once the server watches its frames.
    tracking.await.unwrap();
    let got = b.call(&agent, "snapshot", json!({})).await;
    assert!(sizes.lock().unwrap()[0] > 16 << 20);
    assert!(
        got.text.contains(r#"heading "The last row""#),
        "{}",
        &got.text[..got.text.len().min(300)]
    );
    answering.abort();
}

// ---- HtmlRender.test.ts ---------------------------------------------------------------------------------------------

/// A 1×1 PNG.
fn png() -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==")
        .unwrap()
}

#[tokio::test]
async fn html_render_keeps_the_page_as_an_attachment_with_its_local_images_put_in() {
    let b = board_with("/nonexistent/chrome".into());
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("shot.png"), png()).unwrap();
    let agent = b.fake_agent();
    let listed: Vec<String> = b
        .servers
        .tools("huntaway", huntaway_mcp::tool::Audience::Thread)
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    assert!(
        listed.contains(&"html_preview".to_owned()) && listed.contains(&"html_render".to_owned())
    );

    let said = b
        .call_on(
            "huntaway",
            &agent,
            "html_render",
            json!({"title": "Shots", "html": format!("<h2>Shots</h2><img src=\"{}/shot.png\">", dir.path().display()), "height": 120}),
        )
        .await;
    assert!(!said.error, "{}", said.text);
    assert!(said.text.contains(html::SHOWN));
    let kept = huntaway_shared::html_render::html_render_attachment(&said.text)
        .unwrap_or_else(|| panic!("no attachment in: {}", said.text));
    assert_eq!(kept.name, "Shots.html");
    let file = huntaway_store::datadir::attachments::read(
        &huntaway_store::datadir::DataDir::at(b.tmp.path()),
        &kept.id,
        &kept.name,
    )
    .unwrap();
    let page = String::from_utf8(file).unwrap();
    assert!(page.contains(r#"<img src="data:image/png;base64,iVBORw0KGgo"#));
    assert!(!page.contains(&dir.path().display().to_string()));
}

#[tokio::test]
async fn html_render_refuses_a_page_sized_to_the_viewport_and_one_whose_images_arent_images() {
    let b = board_with("/nonexistent/chrome".into());
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("key.png"),
        "-----BEGIN OPENSSH PRIVATE KEY-----",
    )
    .unwrap();
    let agent = b.fake_agent();
    let tall = b
        .call_on(
            "huntaway",
            &agent,
            "html_render",
            json!({"title": "Tall", "html": "<style>main{height:100vh}</style><main>x</main>"}),
        )
        .await;
    assert!(tall.error);
    assert!(
        tall.text.contains("viewport height unit (100vh)"),
        "{}",
        tall.text
    );
    let d = dir.path().display();
    let key = b
        .call_on(
            "huntaway",
            &agent,
            "html_render",
            json!({"title": "Key", "html": format!("<img src=\"{d}/key.png\"><img src=\"{d}/gone.png\">")}),
        )
        .await;
    assert!(key.error);
    assert!(
        key.text.contains(&format!("{d}/key.png, {d}/gone.png")),
        "{}",
        key.text
    );
}

#[tokio::test]
async fn html_preview_loads_the_page_in_the_theme_and_says_its_height_and_console_with_a_screenshot()
 {
    let Some(b) = board() else { return };
    let agent = b.fake_agent();
    let html = concat!(
        r#"<div style="height:300px;background:var(--panel)">x</div>"#,
        "<script>console.log('bg', getComputedStyle(document.documentElement).getPropertyValue('--bg')); console.warn('careful'); undefinedThing()</script>",
        r#"<img style="position:absolute;top:0" src="https://example.com/remote.png">"#
    );
    let said = b
        .call_on(
            "huntaway",
            &agent,
            "html_preview",
            json!({"html": html, "width": 400}),
        )
        .await;
    assert!(!said.error, "{}", said.text);
    assert_eq!(said.images, vec!["image/png"]);
    assert!(
        said.text.contains("Width 400px; the page is 300px tall"),
        "{}",
        said.text
    );
    assert!(said.text.contains("[log] bg #0b0b0e"), "{}", said.text);
    assert!(said.text.contains("[warning] careful"));
    assert!(
        said.text
            .contains("[exception] ReferenceError: undefinedThing is not defined"),
        "{}",
        said.text
    );
    // The board's policy holds in the preview: a remote image doesn't load, and the agent is told.
    assert!(
        said.text
            .lines()
            .any(|l| l.starts_with("[error] ") && l.contains("remote.png")),
        "{}",
        said.text
    );
    let tall = b
        .call_on(
            "huntaway",
            &agent,
            "html_preview",
            json!({"html": "<div style='height:50svh'></div>"}),
        )
        .await;
    assert!(tall.error);
}

#[tokio::test]
async fn html_preview_gives_the_page_what_the_boards_policy_allows_nothing_stricter() {
    let Some(b) = board() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("shot.png"), png()).unwrap();
    let agent = b.fake_agent();
    let html = format!(
        "<img src=\"{}/shot.png\" onload=\"console.log('image loaded')\" onerror=\"console.log('image FAILED')\">{}{}",
        dir.path().display(),
        "<script>console.log('eval', eval('1 + 1'))</script>",
        "<script>const w = new Worker(URL.createObjectURL(new Blob(['postMessage(6 * 7)']))); w.onmessage = (e) => console.log('worker', e.data)</script>"
    );
    let said = b
        .call_on("huntaway", &agent, "html_preview", json!({"html": html}))
        .await;
    assert!(!said.error, "{}", said.text);
    assert!(said.text.contains("[log] image loaded"), "{}", said.text);
    assert!(said.text.contains("[log] eval 2"), "{}", said.text);
    assert!(said.text.contains("[log] worker 42"), "{}", said.text);
    assert!(!said.text.contains("violates"), "{}", said.text);
}

#[tokio::test]
async fn html_preview_holds_the_page_as_the_thread_does() {
    let Some(b) = board() else { return };
    let agent = b.fake_agent();
    let s = site(&[]).await;
    let ways = [
        format!(
            r#"<script>location = "{}/location?d=secret"</script>"#,
            s.url
        ),
        format!(r#"<script>top.location = "{}/top"</script>"#, s.url),
        format!(r#"<script>window.open("{}/open")</script>"#, s.url),
        format!(
            r#"<meta http-equiv="refresh" content="0;url={}/refresh">"#,
            s.url
        ),
        format!(r#"<iframe src="{}/frame"></iframe>"#, s.url),
    ];
    for way in ways {
        let said = b
            .call_on(
                "huntaway",
                &agent,
                "html_preview",
                json!({"html": format!(r#"<p style="margin:0;height:50px">hi</p>{way}"#)}),
            )
            .await;
        assert!(!said.error, "{}", said.text);
    }
    // A dialog is ignored, as the thread's sandboxed frame ignores it, and the preview carries on.
    let alerted = b
        .call_on(
            "huntaway",
            &agent,
            "html_preview",
            json!({"html": r#"<p style="margin:0;height:50px">hi</p><script>alert("x"); console.log("after")</script>"#}),
        )
        .await;
    assert!(!alerted.error, "{}", alerted.text);
    assert!(
        alerted.text.contains("the page is 50px tall"),
        "{}",
        alerted.text
    );
    assert!(alerted.text.contains("[log] after"), "{}", alerted.text);
    // Nothing reached the site: a request would have been recorded as it came.
    assert_eq!(s.hits.lock().unwrap().clone(), Vec::<String>::new());
}

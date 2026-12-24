//! With a real Chrome (`$CHROMIUM`, else `/usr/bin/chromium`) on pages of its own; without one there is nothing to check.

use std::path::Path;

use axum::response::Html;
use axum::routing::get;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use super::*;
use crate::contract::types::Task;
use crate::mcp::Caller;
use crate::runs::run::Run;
use crate::testing::{Board, board_with, script};

fn chromium() -> Option<String> {
    let own = std::env::var("CHROMIUM").unwrap_or_else(|_| "/usr/bin/chromium".into());
    Path::new(&own).exists().then_some(own)
}

const FORM: &str = "<!doctype html><title>Form</title><h1>Sign up</h1><label>Name <input id=name></label>\
    <button style='position:absolute;left:10px;top:200px;width:200px;height:60px' onclick=\"document.title = 'Hello ' + document.getElementById('name').value\">Greet</button>\
    <a href='/second'>Next page</a>";

/// A site of a few pages, on this computer only.
async fn site() -> String {
    let page = |html: &'static str| get(async move || Html(html));
    let router = axum::Router::new()
        .route("/", page(FORM))
        .route("/second", page("<!doctype html><title>Second</title><p>second page</p>"))
        .route("/blank", page("<!doctype html><title>Opener</title><a href='/second' target=_blank>New window</a>"))
        .route("/alert", page("<!doctype html><title>Alerts</title><button onclick=\"alert('hi')\">Alert</button><input id=field>"));
    serve(router).await
}
async fn serve(router: axum::Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await });
    at.to_string()
}

/// The same Chrome without what a computer adds to each profile: it would unpack that into the temp folder, and leave it
/// there when a test ends meanwhile.
fn without_extensions(dir: &str, chrome: &str) -> String {
    std::fs::create_dir_all(dir).unwrap();
    let own = format!("{dir}/chrome");
    script(&own, &format!("#!/bin/sh\nexec '{chrome}' --disable-extensions \"$@\"\n"));
    own
}

struct Browsing {
    board: Board,
    site: String,
    /// Where the board itself listens.
    at: String,
}
impl Browsing {
    async fn with(chrome: String) -> Self {
        let board = board_with(|c| {
            c.chrome_bin = Some(if Path::new(&chrome).exists() { without_extensions(&c.home, &chrome) } else { chrome });
            c.chrome_sandbox = false;
        })
        .await;
        board.thread("t");
        let at = serve(crate::http::router(App::clone(&board))).await;
        Self { board, site: format!("http://{}", site().await), at }
    }
    async fn call(&self, task: &str, tool: &str, args: Value) -> Said {
        let own = Some((Run::default(), Task { id: task.into(), ..Task::default() }));
        let caller = Caller { own, ..Caller::default() };
        Said(tools::run(&self.board, tool, &args, &caller).await.unwrap())
    }
    async fn go(&self, tool: &str, args: Value) -> Said {
        self.call("t", tool, args).await
    }
    fn shown(&self, task: &str) -> Shown {
        shown(&self.board, task).unwrap()
    }
    async fn attach(&self, task: &str, role: BrowserRole, query: &str) -> Socket {
        let asked = BrowserOpenPayload { task_id: task.into(), ..BrowserOpenPayload::default() };
        let ticket = ticket(&self.board, role, asked).unwrap()["ticket"].as_str().unwrap().to_owned();
        Socket(connect_async(format!("ws://{}/api/browser/{ticket}?{query}", self.at)).await.unwrap().0)
    }
    async fn view(&self, task: &str, query: &str) -> Socket {
        self.attach(task, BrowserRole::View, query).await
    }
}

struct Said(Value);
impl Said {
    fn text(&self) -> &str {
        self.0["content"].as_array().unwrap().iter().find_map(|c| c["text"].as_str()).unwrap_or_default()
    }
    fn has(&self, what: &str) {
        assert!(self.text().contains(what), "no {what} in {}", self.text());
    }
    fn failed(&self) -> bool {
        self.0["isError"] == true
    }
    fn reference(&self, of: &str) -> String {
        let line = self.text().lines().find(|l| l.contains(of)).unwrap_or_else(|| panic!("no {of} in {}", self.text()));
        line.split("[ref=").nth(1).unwrap().split(']').next().unwrap().to_owned()
    }
}

struct Socket(WebSocketStream<MaybeTlsStream<TcpStream>>);
impl Socket {
    async fn next(&mut self) -> Message {
        self.0.next().await.expect("more from the board").unwrap()
    }
    /// The next frame of that kind; what else comes is passed over.
    async fn json(&mut self, kind: &str) -> Value {
        loop {
            if let Message::Text(text) = self.next().await {
                let v: Value = serde_json::from_str(&text).unwrap();
                if v["type"] == kind {
                    return v;
                }
            }
        }
    }
    async fn picture(&mut self) -> Vec<u8> {
        loop {
            if let Message::Binary(bytes) = self.next().await {
                return bytes.to_vec();
            }
        }
    }
    async fn send(&mut self, message: Value) {
        self.0.send(Message::Text(message.to_string().into())).await.unwrap();
    }
    async fn size(&mut self) -> (i64, i64) {
        let v = self.json("viewport").await;
        (v["width"].as_i64().unwrap(), v["height"].as_i64().unwrap())
    }
    /// The desktop app's side: the next command it is given.
    async fn command(&mut self) -> Value {
        loop {
            if let Message::Text(text) = self.next().await {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }
}

macro_rules! browsing {
    () => {{
        let Some(chrome) = chromium() else { return };
        Browsing::with(chrome).await
    }};
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_s_tools_open_read_and_act() {
    let b = browsing!();
    let site = &b.site;
    assert!(shown(&b.board, "t").is_none());
    b.go("navigate", json!({"url": site})).await.has(&format!("The page is now Form ({site}/)"));
    let outline = b.go("snapshot", json!({})).await;
    outline.has("- button \"Greet\"");
    b.go("type", json!({"ref": outline.reference("textbox \"Name\""), "text": "Ada"})).await.has("Typed 3 characters");
    b.go("click", json!({"ref": outline.reference("button \"Greet\"")})).await.has("The page is now Hello Ada");
    b.go("click", json!({"ref": outline.reference("link \"Next page\"")})).await.has(&format!("The page is now Second ({site}/second)"));
    b.go("navigate", json!({"go": "back"})).await.has("The page is now Hello Ada");
    assert_eq!(b.go("evaluate", json!({"expression": "1 + 1"})).await.text(), "2");
    let thrown = b.go("evaluate", json!({"expression": "nope()"})).await;
    thrown.has("It threw: ReferenceError");
    assert!(thrown.failed());
    assert_eq!(b.go("screenshot", json!({})).await.0["content"][0]["mimeType"], "image/png");
    assert!(b.go("navigate", json!({"url": "file:///etc/passwd"})).await.failed());
    b.go("click", json!({"ref": "e999999"})).await.has("take a new snapshot");
    b.go("click", json!({"x": 1})).await.has("both x and y");
    b.go("press", json!({"key": "Hyper+q"})).await.has("isn't a key");
    let now = b.shown("t");
    assert_eq!((now.in_desktop, now.page.url, now.page.title), (false, format!("{site}/"), "Hello Ada".into()));

    b.go("close", json!({})).await.has("Closed");
    assert!(shown(&b.board, "t").is_none());
    b.go("close", json!({})).await.has("wasn't open");
    // It opens where it was.
    b.go("snapshot", json!({})).await.has(&format!("Form ({site}/)"));
    b.go("navigate", json!({"url": format!("{site}/alert")})).await;
    let outline = b.go("snapshot", json!({})).await;
    b.go("click", json!({"ref": outline.reference("button \"Alert\"")})).await.has("The page showed a dialog, which was accepted: alert: hi");
    let typed = b.go("type", json!({"ref": outline.reference("textbox"), "text": "x"})).await;
    assert!(!typed.text().contains("dialog"));
    assert!(b.go("navigate", json!({"url": "http://127.0.0.1:2/"})).await.failed());
    until(&b, "t", |s| s.is_some_and(|s| s.page.url == "http://127.0.0.1:2/")).await;
    end(&b.board).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_viewer_sees_the_page_and_uses_it() {
    let b = browsing!();
    let mut s = b.view("t", &format!("width=640&height=480&url={}", b.site)).await;
    assert_eq!(s.size().await, (640, 480));
    assert_eq!(s.picture().await[..2], [0xff, 0xd8]);
    s.send(json!({"type": "ack"})).await;
    let outline = b.go("snapshot", json!({})).await;
    b.go("type", json!({"ref": outline.reference("textbox \"Name\""), "text": "Bo"})).await;
    for (action, buttons) in [("down", 1), ("up", 0)] {
        s.send(json!({"type": "mouse", "action": action, "x": 110, "y": 230, "button": "left", "buttons": buttons, "clickCount": 1, "modifiers": 0})).await;
    }
    while s.json("page").await["title"] != "Hello Bo" {
        s.send(json!({"type": "ack"})).await;
    }
    s.send(json!({"type": "navigate", "url": "file:///etc/hostname"})).await;
    assert!(s.json("error").await["message"].as_str().unwrap().contains("isn't a web address"));
    let tab = b.board.browsers.known("t").unwrap();
    assert_eq!(held(&tab.now).viewers, 1);
    // One looked at isn't closed, however long ago it was used.
    reap(&b.board, Duration::ZERO).await;
    assert!(shown(&b.board, "t").is_some());
    b.go("close", json!({})).await;
    let why = loop {
        if let Message::Close(why) = s.next().await {
            break why.unwrap();
        }
    };
    assert_eq!(u16::from(why.code), 1012);
    // Nobody has a page now, so Chrome ends.
    reap(&b.board, IDLE).await;
    assert!(b.board.browsers.running().is_none());

    b.board.thread("u");
    let mut blank = b.view("u", "width=640&height=480&url=file:///etc/hostname").await;
    blank.size().await;
    assert_eq!(b.shown("u").page.url, BLANK);
    drop(blank);
    b.go("navigate", json!({"url": format!("{}/second", b.site)})).await;
    let mut again = b.view("t", "").await;
    assert_eq!(again.size().await, (1280, 800));
    assert_eq!(again.picture().await[..2], [0xff, 0xd8]);
    end(&b.board).await;
}

#[tokio::test]
async fn a_ticket_is_for_one_use() {
    let b = Browsing::with("/nowhere/chrome".into()).await;
    assert!(ticket(&b.board, BrowserRole::View, BrowserOpenPayload { task_id: "gone".into(), ..BrowserOpenPayload::default() }).is_err());
    let mut s = b.view("t", "").await;
    let said = s.json("error").await["message"].as_str().unwrap().to_owned();
    assert!(said.contains("Chrome couldn't start (/nowhere/chrome"), "{said}");
    let refused = reqwest::Client::new()
        .get(format!("http://{}/api/browser/none", b.at))
        .header("connection", "upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==");
    assert_eq!(refused.send().await.unwrap().status(), 403);
}

#[tokio::test(flavor = "multi_thread")]
async fn viewers_share_a_size_and_a_link_to_a_new_window_opens_in_the_page() {
    let b = browsing!();
    b.go("navigate", json!({"url": b.site})).await;
    let mut one = b.view("t", "width=400&height=700").await;
    assert_eq!(one.size().await, (400, 700));
    let mut two = b.view("t", "width=1200&height=800").await;
    assert_eq!((two.size().await, one.size().await), ((1200, 800), (1200, 800)));
    one.send(json!({"type": "resize", "width": 500, "height": 600})).await;
    assert_eq!(two.size().await, (500, 600));
    drop(two);
    b.go("navigate", json!({"url": format!("{}/blank", b.site)})).await;
    let link = b.go("snapshot", json!({})).await.reference("link \"New window\"");
    b.go("click", json!({"ref": link})).await;
    loop {
        let page = one.json("page").await;
        if page["url"] == format!("{}/second", b.site) && page["loading"] == false {
            break;
        }
    }
    let cdp = b.board.browsers.running().unwrap().chrome.cdp.clone();
    let targets = cdp.send("Target.getTargets", json!({}), None, secs(10)).await.unwrap();
    let pages = targets["targetInfos"].as_array().unwrap().iter().filter(|t| t["type"] == "page" && t["url"] != BLANK).count();
    assert_eq!(pages, 1);
    end(&b.board).await;
}

/// Answers the board as the desktop app's pane would, of a page at `url` whose outline is `tree`: it says once the board
/// follows it, and is there until it is told to go.
async fn pane(mut s: Socket, url: String, tree: Value, followed: oneshot::Sender<()>, mut go: oneshot::Receiver<()>) {
    let mut followed = Some(followed);
    loop {
        let m = tokio::select! { m = s.command() => m, _ = &mut go => return };
        let method = m["method"].as_str().unwrap();
        let answer = json!({"id": m["id"], "result": if method == "Accessibility.getFullAXTree" { tree.clone() } else { json!({}) }}).to_string();
        let pieces: Vec<_> = answer.as_bytes().chunks(8 << 20).map(<[u8]>::to_vec).collect();
        if pieces.len() > 1 {
            s.send(json!({"parts": pieces.len()})).await;
            for piece in pieces {
                s.0.send(Message::Binary(piece.into())).await.unwrap();
            }
        } else {
            s.0.send(Message::Text(answer.into())).await.unwrap();
        }
        if method == "Page.getFrameTree" {
            s.send(json!({"method": "Page.frameNavigated", "params": {"frame": {"id": "F", "url": url}}})).await;
            if let Some(followed) = followed.take() {
                let _ = followed.send(());
            }
        }
    }
}
/// Waits for a task's browser to be there, as one says of it.
async fn until(b: &Browsing, task: &str, is: impl Fn(Option<&Shown>) -> bool) {
    let tab = b.board.browsers.tab(task);
    let mut info = tab.info.subscribe();
    let mut taken = tab.taken.subscribe();
    while !is(shown(&b.board, task).as_ref()) {
        tokio::select! { r = info.changed() => r.unwrap(), r = taken.changed() => r.unwrap() }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_desktop_app_s_pane_takes_the_browser_over() {
    let b = browsing!();
    let second = format!("{}/second", b.site);
    b.go("navigate", json!({"url": second})).await;
    let mut watcher = b.view("t", "").await;
    watcher.size().await;
    let socket = b.attach("t", BrowserRole::Desktop, "").await;
    let ((followed, follows), (go, gone)) = (oneshot::channel(), oneshot::channel());
    // Bigger than one message may be.
    let row = |i: usize| json!({"nodeId": format!("r{i}"), "ignored": true, "role": {"value": "row"}, "name": {"value": "x".repeat(150)}});
    let mut rows = vec![json!({"nodeId": "1", "role": {"value": "heading"}, "name": {"value": "The last row"}})];
    rows.extend((0..100_000).map(row));
    let serving = tokio::spawn(pane(socket, "http://127.0.0.1:9/pane".into(), json!({"nodes": rows}), followed, gone));
    watcher.json("desktop").await;
    follows.await.unwrap();
    until(&b, "t", |s| s.is_some_and(|s| s.in_desktop && s.page.url == "http://127.0.0.1:9/pane")).await;
    let outline = b.go("snapshot", json!({})).await;
    outline.has("heading \"The last row\"");
    b.go("press", json!({"key": "Enter"})).await.has("(in the user's desktop app, beside the thread)");
    b.go("close", json!({})).await.has("it's theirs to close");
    go.send(()).unwrap();
    serving.await.unwrap();
    // Whoever used the pane last finds it closed; the next opens the headless one.
    let tab = b.board.browsers.known("t").unwrap();
    while held(&tab.now).desktop.is_some() {
        tokio::task::yield_now().await;
    }
    tab.change(|i| i.url.clone_from(&second));
    b.go("snapshot", json!({})).await.has(&format!("Second ({second})"));
    assert!(!b.shown("t").in_desktop);
    end(&b.board).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pane_that_shows_a_file_isn_t_remembered_and_one_that_comes_while_chrome_starts_wins() {
    let Some(chrome) = chromium() else { return };
    let dir = std::env::temp_dir().join(format!("huntaway-browser-{}", crate::platform::text::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.to_str().unwrap();
    let made = std::process::Command::new("mkfifo").args([format!("{dir}/started"), format!("{dir}/go")]).status().unwrap();
    assert!(made.success());
    script(&format!("{dir}/chrome"), &format!("#!/bin/sh\necho started > {dir}/started\nread line < {dir}/go\nexec {chrome} \"$@\"\n"));
    let b = std::sync::Arc::new(Browsing::with(format!("{dir}/chrome")).await);

    let opening = tokio::spawn({
        let b = b.clone();
        async move { open(&b.board, "t", None).await.is_ok_and(|o| matches!(o, Open::Desktop(_))) }
    });
    let started = format!("{dir}/started");
    tokio::task::spawn_blocking(move || std::fs::read(started)).await.unwrap().unwrap();
    // Nothing has a page yet, but one is on its way: it isn't ended.
    let reaping = tokio::spawn({
        let b = b.clone();
        async move { reap(&b.board, IDLE).await }
    });
    let second = format!("{}/second", b.site);
    let socket = b.attach("t", BrowserRole::Desktop, "").await;
    let ((followed, follows), (go, gone)) = (oneshot::channel(), oneshot::channel());
    let serving = tokio::spawn(pane(socket, second.clone(), json!({}), followed, gone));
    follows.await.unwrap();
    until(&b, "t", |s| s.is_some_and(|s| s.in_desktop && s.page.url == second)).await;
    let ready = format!("{dir}/go");
    tokio::task::spawn_blocking(move || std::fs::write(ready, "go\n")).await.unwrap().unwrap();
    assert!(opening.await.unwrap());
    reaping.await.unwrap();
    go.send(()).unwrap();
    serving.await.unwrap();

    b.board.thread("u");
    let socket = b.attach("u", BrowserRole::Desktop, "").await;
    let ((followed, follows), (go, gone)) = (oneshot::channel(), oneshot::channel());
    let serving = tokio::spawn(pane(socket, "file:///etc/os-release".into(), json!({}), followed, gone));
    follows.await.unwrap();
    go.send(()).unwrap();
    serving.await.unwrap();
    assert_eq!(b.board.browsers.known("u").unwrap().info.borrow().url, BLANK);
    end(&b.board).await;
    std::fs::remove_dir_all(dir).unwrap();
}

/// A SOCKS proxy that notes what it is asked for, and answers all of it from one place.
async fn socks(to: String) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("socks5://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(vec![]));
    let notes = asked.clone();
    let one = async |mut s: TcpStream, to: String, notes: Arc<Mutex<Vec<String>>>| -> std::io::Result<()> {
        let mut head = [0; 2];
        s.read_exact(&mut head).await?;
        s.read_exact(&mut vec![0; head[1].into()]).await?;
        s.write_all(&[5, 0]).await?;
        let mut head = [0; 5];
        s.read_exact(&mut head).await?;
        let mut name = vec![0; usize::from(head[4]) + 2];
        s.read_exact(&mut name).await?;
        name.truncate(name.len() - 2);
        held(&notes).push(String::from_utf8_lossy(&name).into_owned());
        s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        let mut on = TcpStream::connect(to).await?;
        tokio::io::copy_bidirectional(&mut s, &mut on).await?;
        Ok(())
    };
    tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            tokio::spawn(one(s, to.clone(), notes.clone()));
        }
    });
    (at, asked)
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_pages_go_through_the_proxy_the_settings_name() {
    let b = browsing!();
    let far = serve(axum::Router::new().fallback(async || Html("<title>Far</title>far away"))).await;
    let ((one, first), (two, second)) = (socks(far.clone()).await, socks(far).await);
    let set = |to: &str| b.board.tx(|t| crate::settings::store::set(t, "socks_proxy", Some(to))).unwrap();
    set(&one);
    b.go("navigate", json!({"url": "http://pr-3.preview.test/"})).await.has("The page is now Far");
    b.go("navigate", json!({"url": b.site})).await.has("The page is now Form");
    b.go("navigate", json!({"url": "http://pr-3.preview.test/"})).await.has("The page is now Far");
    assert!(held(&first).iter().any(|a| a == "pr-3.preview.test") && !held(&first).iter().any(|a| a.starts_with("127.")));
    set(&two);
    follow_proxy(&b.board).await;
    b.go("snapshot", json!({})).await.has("Far (http://pr-3.preview.test/)");
    assert!(held(&second).iter().any(|a| a == "pr-3.preview.test"));
    end(&b.board).await;
}

#[tokio::test]
async fn a_chrome_that_can_t_be_downloaded_isn_t_tried_again_at_once() {
    let release = json!({"version": "0", "url": "http://127.0.0.1:2/chrome.zip", "bytes": 1, "sha256": "0", "program": "chrome"});
    let board = board_with(|c| {
        c.chrome_bin = None;
        c.chrome_release = serde_json::from_value(release).unwrap();
    })
    .await;
    let first = install::executable(&board).await.unwrap_err();
    assert!(first.contains("downloading"), "{first}");
    assert!(install::executable(&board).await.unwrap_err().contains("tried again five minutes after it failed"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_previewed_as_the_thread_shows_it() {
    let b = browsing!();
    let look = async |html: &str, width: i64| Said(html::run(&b.board, "html_preview", &json!({"html": html, "width": width})).await.unwrap());
    let said = look(
        "<div style='height:300px;background:var(--panel)'>x</div>\
         <script>console.log('bg', getComputedStyle(document.documentElement).getPropertyValue('--bg')); console.warn('careful'); undefinedThing()</script>\
         <img style='position:absolute;top:0' src='https://example.com/remote.png'>",
        400,
    )
    .await;
    assert!(!said.failed());
    assert_eq!(said.0["content"][0]["mimeType"], "image/png");
    for part in [
        "Width 400px; the page is 300px tall",
        "[log] bg #0b0b0e",
        "[warning] careful",
        "[exception] ReferenceError: undefinedThing is not defined",
        "remote.png",
    ] {
        said.has(part);
    }
    assert!(look("<div style='height:50svh'></div>", 400).await.failed());

    let shot = format!("{}/shot.png", b.board.config.home);
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    std::fs::write(&shot, base64::engine::general_purpose::STANDARD.decode(png).unwrap()).unwrap();
    let allowed = look(
        &format!(
            "<img src=\"{shot}\" onload=\"console.log('image loaded')\"><script>console.log('eval', eval('1 + 1'))</script>\
             <script>const w = new Worker(URL.createObjectURL(new Blob(['postMessage(6 * 7)']))); w.onmessage = (e) => console.log('worker', e.data)</script>"
        ),
        760,
    )
    .await;
    for part in ["[log] image loaded", "[log] eval 2", "[log] worker 42"] {
        allowed.has(part);
    }
    // Nothing it does reaches the network.
    let hits = Arc::new(AtomicUsize::new(0));
    let counting = hits.clone();
    let away = serve(axum::Router::new().fallback(async move || counting.fetch_add(1, Ordering::SeqCst).to_string())).await;
    for way in [
        format!("<script>location = 'http://{away}/location?d=secret'</script>"),
        format!("<script>top.location = 'http://{away}/top'</script>"),
        format!("<script>window.open('http://{away}/open')</script>"),
        format!("<meta http-equiv=refresh content='0;url=http://{away}/refresh'>"),
        format!("<iframe src='http://{away}/frame'></iframe>"),
    ] {
        assert!(!look(&format!("<p style='margin:0;height:50px'>hi</p>{way}"), 400).await.failed());
    }
    let alerted = look("<p style='margin:0;height:50px'>hi</p><script>alert('x'); console.log('after')</script>", 400).await;
    alerted.has("the page is 50px tall");
    alerted.has("[log] after");
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    end(&b.board).await;
}

#[tokio::test]
async fn a_page_is_kept_for_the_thread() {
    let board = board_with(|_| ()).await;
    let render = async |args: Value| Said(html::run(&board, "html_render", &args).await.unwrap());
    let said = render(json!({"title": "Shots", "html": "<h2>Shots</h2>"})).await;
    assert!(!said.failed());
    said.has("The user sees the page in your thread");
    let path = said.text().split("(Kept as ").nth(1).unwrap().trim_end_matches(".)");
    assert!(path.ends_with("/Shots.html"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "<h2>Shots</h2>");
    render(json!({"title": "Key", "html": "<img src='/nowhere/gone.png'>"})).await.has("couldn't be read as images: /nowhere/gone.png");
}

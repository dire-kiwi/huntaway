//! What a task shows in the room beside its thread: terminals, its browser and its host's desktop.

use huntaway_client::{Heard, Peer, Said};
use rune::Runtime;

use super::*;
use crate::task::Tab;
use crate::terminal::SCREEN;

const CTRL: Mods = Mods { cmd: true, ctrl: true, ..Mods::NONE };

fn t() -> TaskRef {
    task_ref(TASK)
}

/// A board whose terminals are there, on which everything else is agreed to.
fn hosted(rt: &mut Runtime<State>) -> Calls {
    let calls = answering(rt, |method| {
        Ok(match method {
            "terminal.status" => json!({ "available": true, "running": true, "cwd": "/work/177", "reason": null }),
            _ => Value::Null,
        })
    });
    settle(rt);
    calls
}

/// The far end of the terminal that was opened last.
fn peer(rt: &Runtime<State>) -> Peer {
    let mut all = rt.state.client.as_ref().unwrap().peers();
    assert_eq!(all.len(), 1, "one terminal was opened");
    all.remove(0)
}

fn bytes(peer: &Peer) -> String {
    let all = peer.said().into_iter().filter_map(|said| if let Said::Bytes(b) = said { Some(b) } else { None });
    String::from_utf8(all.flatten().collect()).unwrap().replace('\x1b', "^")
}

fn texts(peer: &Peer) -> Vec<Value> {
    peer.said().into_iter().filter_map(|said| if let Said::Text(t) = said { serde_json::from_str(&t).ok() } else { None }).collect()
}

fn wrote(rt: &mut Runtime<State>, peer: &Peer, what: &str) {
    peer.tell(Heard::Bytes(what.as_bytes().to_vec()));
    settle(rt);
}

fn ready(rt: &mut Runtime<State>, peer: &Peer) {
    peer.tell(Heard::Open);
    peer.tell(Heard::Text(json!({ "type": "ready" }).to_string()));
    settle(rt);
}

/// The shell of the open task, ready to be typed to.
fn shell() -> (Runtime<State>, Calls, Peer) {
    let mut rt = app("terminal-connecting");
    let calls = hosted(&mut rt);
    let peer = peer(&rt);
    ready(&mut rt, &peer);
    (rt, calls, peer)
}

fn at(rt: &Runtime<State>, col: f32, row: f32) -> (f32, f32) {
    let [x, y, ..] = element(rt, SCREEN).rect;
    let cell = rune::text::measure("0", &[], rune::tok::TextStyle::new(13.0, 400.0).mono(), None).0;
    (x + (col + 0.5) * cell, y + (row + 0.5) * 17.0)
}

fn select(rt: &mut Runtime<State>, from: (f32, f32), to: (f32, f32)) {
    rt.pointer_move(from.0, from.1);
    rt.pointer_down(from.0, from.1);
    rt.pointer_move(to.0, to.1);
    rt.pointer_up(to.0, to.1);
    settle(rt);
}

#[test]
fn a_terminal_opens_at_its_size_and_takes_what_is_typed() {
    let mut rt = app("terminal-connecting");
    assert!(shows(&rt, "Connecting…"));
    let _calls = hosted(&mut rt);
    let peer = peer(&rt);
    assert_eq!((peer.door.method, peer.door.path), ("terminal.open", "/api/terminal/"));
    assert_eq!(peer.door.payload, json!({ "task_id": TASK, "tool": null }));
    ready(&mut rt, &peer);
    let sizes = texts(&peer);
    let (cols, rows) = (sizes[0]["cols"].as_u64().unwrap(), sizes[0]["rows"].as_u64().unwrap());
    assert!(sizes[0]["type"] == "resize" && cols > 100 && rows > 30, "{sizes:?}");
    assert_eq!(peer.door.search, format!("?cols={cols}&rows={rows}"));
    assert!(shows(&rt, "tmux") && shows(&rt, "/work/177") && element(&rt, SCREEN).focused);

    wrote(&mut rt, &peer, "$ ");
    let said = texts(&peer);
    assert_eq!(said, [json!({ "type": "resize", "cols": cols, "rows": rows }), json!({ "type": "ack", "bytes": 2 })]);
    assert!(rt.state.terminals.text().starts_with('$'));
    for key in ["l", "j", "/", "?"] {
        typed(&mut rt, key);
    }
    write(&mut rt, "ā");
    press(&mut rt, Key::Enter, Mods::NONE);
    press(&mut rt, Key::Tab, Mods::NONE);
    press(&mut rt, Key::Command('c'), CTRL);
    press(&mut rt, Key::Command('k'), CTRL);
    press(&mut rt, Key::Up, Mods::NONE);
    escape(&mut rt);
    assert_eq!(bytes(&peer), "lj/?ā\r\t\x03\x0b^[A^", "none of it is the app's");
    assert_eq!(rt.state.open, Some(t()));
    peer.tell(Heard::Text(json!({ "type": "ping" }).to_string()));
    settle(&mut rt);
    assert_eq!(texts(&peer), [json!({ "type": "pong" })]);
}

#[test]
fn a_terminal_stays_behind_the_other_tabs_and_goes_with_the_task() {
    let (mut rt, _calls, peer) = shell();
    click(&mut rt, "task/tab/details");
    wrote(&mut rt, &peer, "kia ora");
    click(&mut rt, "task/tab/terminal");
    assert!(rt.state.terminals.text().starts_with("kia ora") && element(&rt, SCREEN).focused);
    assert!(rt.state.client.as_ref().unwrap().peers().is_empty(), "it is the same one");
    peer.said();
    click(&mut rt, "task/close");
    assert!(peer.is_left());
}

#[test]
fn a_lost_terminal_comes_back_until_it_is_given_up() {
    let (mut rt, _calls, first) = shell();
    wrote(&mut rt, &first, "before");
    first.tell(Heard::Closed { code: Some(1006), why: String::new() });
    settle(&mut rt);
    assert!(shows(&rt, "Connecting…"));
    let mut last = None;
    for _ in 0..6 {
        rt.state.terminals.hurry();
        settle(&mut rt);
        let next = peer(&rt);
        next.tell(Heard::Closed { code: None, why: "no route".into() });
        settle(&mut rt);
        last = Some(next);
    }
    drop(last);
    assert!(shows(&rt, "Terminal disconnected: no route"));
    rt.state.terminals.hurry();
    settle(&mut rt);
    assert!(rt.state.client.as_ref().unwrap().peers().is_empty(), "it isn't tried for ever");
    click(&mut rt, "terminal/again");
    let again = peer(&rt);
    ready(&mut rt, &again);
    wrote(&mut rt, &again, "after");
    assert!(rt.state.terminals.text().starts_with("after") && shows(&rt, "tmux"));

    again.tell(Heard::Closed { code: Some(1011), why: "tmux is gone".into() });
    settle(&mut rt);
    assert!(shows(&rt, "Terminal disconnected: tmux is gone"));
}

#[test]
fn a_shell_is_restarted_and_ended() {
    let (mut rt, calls, peer1) = shell();
    click(&mut rt, "terminal/restart");
    assert_eq!(called(&calls, "terminal.kill"), [json!({ "task_id": TASK, "tool": null })]);
    peer1.said();
    assert!(peer1.is_left());
    let next = peer(&rt);
    ready(&mut rt, &next);
    click(&mut rt, "terminal/end");
    assert_eq!(called(&calls, "terminal.kill").len(), 2);
    next.tell(Heard::Closed { code: Some(1000), why: String::new() });
    settle(&mut rt);
    assert!(shows(&rt, "Session ended.") && shows(&rt, "Start a new session"));
}

#[test]
fn a_tool_has_a_terminal_of_its_own_until_it_is_closed() {
    let mut rt = app("terminal");
    rt.state.beside = true;
    let calls = hosted(&mut rt);
    drop(rt.state.client.as_ref().unwrap().peers());
    click(&mut rt, "tool/top");
    assert!(!rt.state.beside, "it has the whole window");
    let peer = peer(&rt);
    assert_eq!(peer.door.payload, json!({ "task_id": TASK, "tool": "top" }));
    ready(&mut rt, &peer);
    assert_eq!(called(&calls, "terminal.keepalive"), [json!({ "task_id": TASK, "tool": "top" })]);
    assert!(shows(&rt, "htop -d 20") && shows(&rt, "in /work/177"));
    peer.tell(Heard::Closed { code: Some(1000), why: String::new() });
    settle(&mut rt);
    assert!(shows(&rt, "htop exited."));
    click(&mut rt, "terminal/again-close");
    assert_eq!((rt.state.task.tab.clone(), called(&calls, "terminal.kill").len()), (Some(Tab::Thread), 1));
    assert!(!crate::terminal::is_open(&rt.state, &t(), "top"));
}

#[test]
fn a_tool_that_settings_has_no_more_is_ended() {
    let mut rt = app("terminal-tool");
    let board = Arc::make_mut(&mut rt.state.board);
    board.hosts.iter_mut().find(|h| h.id == STUDIO).unwrap().settings.terminal_tools.remove(0);
    let calls = hosted(&mut rt);
    assert_eq!(called(&calls, "terminal.kill"), [json!({ "task_id": TASK, "tool": "git" })]);
    assert!(!shows(&rt, "lazygit") && shows(&rt, "htop"));
}

#[test]
fn text_of_a_terminal_is_selected_copied_and_pasted() {
    let (mut rt, _calls, peer) = shell();
    let had = rune::clipboard::memory();
    rt.use_clipboard(&had);
    wrote(&mut rt, &peer, "kia ora koutou");
    let (from, to) = (at(&rt, -0.4, 0.0), at(&rt, 6.4, 0.0));
    select(&mut rt, from, to);
    press(&mut rt, Key::Command('c'), CTRL);
    assert_eq!(had.text().map(|t| t.to_string()).as_deref(), Some("kia ora"));
    assert_eq!(bytes(&peer), "", "it was copied, not interrupted");
    press(&mut rt, Key::Command('c'), CTRL);
    assert_eq!(bytes(&peer), "\x03", "nothing is selected any more");
    wrote(&mut rt, &peer, "\x1b[?2004h");
    press(&mut rt, Key::Command('v'), CTRL);
    assert_eq!(bytes(&peer), "^[200~kia ora^[201~");
}

#[test]
fn a_program_that_asked_has_the_mouse_unless_shift_is_held() {
    let (mut rt, _calls, peer) = shell();
    wrote(&mut rt, &peer, "one two\x1b[?1002h\x1b[?1006h");
    let (from, to) = (at(&rt, 0.0, 0.0), at(&rt, 2.0, 0.0));
    select(&mut rt, from, to);
    assert_eq!(bytes(&peer), "^[<0;1;1M^[<32;3;1M^[<0;3;1m");
    let mut turn = rune::WheelEvent::new(0.0, 40.0).at(from.0, from.1);
    turn.ticks = Some(1.0);
    rt.wheel_event(turn);
    settle(&mut rt);
    assert_eq!(bytes(&peer), "^[<64;1;1M");
}

/// The browser of the open task, with a page in it.
fn browsing() -> (Runtime<State>, Peer) {
    let mut rt = app("task");
    let _calls = hosted(&mut rt);
    click(&mut rt, "task/browser");
    assert!(shows(&rt, "Opening the task's browser…") && element(&rt, "browser/address").focused);
    let peer = peer(&rt);
    peer.tell(Heard::Open);
    say(&mut rt, &peer, json!({ "type": "page", "url": "about:blank", "title": "", "loading": false }));
    say(&mut rt, &peer, json!({ "type": "viewport", "width": 600, "height": 300 }));
    (rt, peer)
}

fn say(rt: &mut Runtime<State>, peer: &Peer, what: Value) {
    peer.tell(Heard::Text(what.to_string()));
    settle(rt);
}

/// A page of 300 by 150, half as large as the page says it is, drawn once it is decoded.
fn painted(rt: &mut Runtime<State>, peer: &Peer) {
    let (tx, wakes) = channel();
    rt.state.waker = Some(Arc::new(move || tx.send(()).unwrap_or_default()));
    let png = rune::ClipboardImage::from_rgba(300, 150, &[200; 300 * 150 * 4]).unwrap().png().to_vec();
    peer.said();
    peer.tell(Heard::Bytes(png));
    until(rt, &wakes, "the page", |rt| rt.find("browser/page").is_some());
    assert_eq!(texts(peer), [json!({ "type": "ack" })], "the next is sent once this one is taken");
}

#[test]
fn a_browser_opens_at_its_room_and_goes_where_it_is_told() {
    let (mut rt, peer) = browsing();
    assert_eq!((peer.door.method, peer.door.path), ("browser.open", "/api/browser/"));
    let (width, height) = (peer.door.payload["width"].as_u64().unwrap(), peer.door.payload["height"].as_u64().unwrap());
    assert!((500..800).contains(&width) && (500..900).contains(&height), "{width} by {height}");
    assert_eq!(peer.door.search, format!("?width={width}&height={height}"));
    write(&mut rt, "file:///etc/passwd");
    press(&mut rt, Key::Enter, Mods::NONE);
    assert!(texts(&peer).is_empty(), "it isn't a page");
    press(&mut rt, Key::Escape, Mods::NONE);
    assert!(rt.state.open.is_some() && rt.state.browser.address.text.is_empty());
    click(&mut rt, "browser/address");
    write(&mut rt, "5173");
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(texts(&peer), [json!({ "type": "navigate", "url": "http://localhost:5173/" })]);
    say(&mut rt, &peer, json!({ "type": "page", "url": "http://localhost:5173/a", "title": "A", "loading": true }));
    assert_eq!(rt.state.browser.address.text, "http://localhost:5173/a");
    click(&mut rt, "browser/reload");
    click(&mut rt, "browser/back");
    assert_eq!(texts(&peer), [json!({ "type": "go", "go": "stop" }), json!({ "type": "go", "go": "back" })]);
    say(&mut rt, &peer, json!({ "type": "error", "message": "That page can't be reached." }));
    assert!(shows(&rt, "That page can't be reached."));

    click(&mut rt, "browser/close");
    peer.said();
    assert!(peer.is_left() && rt.find("browser").is_none());
    click(&mut rt, "task/browser");
    let again = rt.state.client.as_ref().unwrap().peers().remove(0);
    assert_eq!(again.door.payload["url"], "http://localhost:5173/a", "where it was");
    assert!(again.door.search.ends_with("&url=http%3A%2F%2Flocalhost%3A5173%2Fa"));
}

#[test]
fn the_page_has_the_mouse_and_the_keys() {
    let (mut rt, peer) = browsing();
    painted(&mut rt, &peer);
    let (x, y) = middle(&rt, "browser/page");
    rt.pointer_move(x, y);
    settle(&mut rt);
    peer.said();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    let said = texts(&peer);
    let of = |i: usize| (said[i]["action"].as_str().unwrap(), said[i]["button"].as_str().unwrap(), said[i]["buttons"].as_u64().unwrap());
    assert_eq!((of(0), of(1)), (("down", "left", 1), ("up", "left", 0)));
    let near = |v: &Value, to: f64| (v.as_f64().unwrap() - to).abs() < 2.0;
    assert!(near(&said[0]["x"], 300.0) && near(&said[0]["y"], 150.0), "{said:?}");
    typed(&mut rt, "c");
    press(&mut rt, Key::Escape, Mods::NONE);
    write(&mut rt, "ā");
    let said = texts(&peer);
    let keys: Vec<_> = said.iter().map(|k| (k["type"].as_str().unwrap(), k["key"].as_str().unwrap_or_default())).collect();
    assert_eq!(keys, [("key", "c"), ("key", "Escape"), ("text", "")]);
    assert_eq!((said[0]["text"].clone(), said[2]["text"].clone()), (json!("c"), json!("ā")));
    assert!(rt.state.open.is_some() && rt.state.over.is_none(), "none of it is the app's");
    rt.wheel_event(rune::WheelEvent::new(0.0, -30.0).at(x, y));
    settle(&mut rt);
    assert_eq!(texts(&peer)[0]["dy"], 30.0, "down the page");
}

#[test]
fn a_browser_says_why_it_shows_nothing() {
    let (mut rt, peer) = browsing();
    say(&mut rt, &peer, json!({ "type": "desktop" }));
    peer.tell(Heard::Closed { code: Some(1000), why: String::new() });
    settle(&mut rt);
    assert!(shows(&rt, "open in the desktop app on its host"));
    let mut rt = app("browser-failed");
    let _calls = hosted(&mut rt);
    assert!(shows(&rt, "There is no Chromium for this host.") && rt.state.client.as_ref().unwrap().peers().is_empty());
    click(&mut rt, "browser/again");
    self::peer(&rt).tell(Heard::Closed { code: None, why: "no route".into() });
    settle(&mut rt);
    assert!(shows(&rt, "no route"));
}

#[test]
fn the_line_beside_the_browser_shares_the_width_out() {
    let mut rt = app("browser");
    let wide = |rt: &Runtime<State>| element(rt, "browser").rect[2];
    let (before, (x, y)) = (wide(&rt), middle(&rt, "browser/share"));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_move(x - 60.0, y);
    rt.pointer_move(x - 120.0, y);
    rt.pointer_up(x - 120.0, y);
    settle(&mut rt);
    assert!((wide(&rt) - before - 120.0).abs() < 10.0, "{before} to {}", wide(&rt));
    assert!(rt.state.prefs.browser_share.is_some());
}

#[test]
fn a_desktop_is_looked_at_while_it_shows() {
    let mut rt = app("desktop");
    assert!(shows(&rt, "window 7 of pid 4120") && shows(&rt, "Click “Save” in Text Editor") && shows(&rt, "· failed"));
    let calls = answering(&mut rt, |method| {
        Ok(match method {
            "desktop.frame" => json!({ "frame": null, "reason": "The screen is locked.", "unchanged": true }),
            "desktop.status" => json!({ "enabled": true, "installed": {} }),
            _ => Value::Null,
        })
    });
    settle(&mut rt);
    assert_eq!(called(&calls, "desktop.frame")[0], json!({ "task_id": TASK, "if_none_match": "a" }));
    assert!(shows(&rt, "The screen is locked.") && shows(&rt, "window 7 of pid 4120"), "the last picture stays");
    click(&mut rt, "task/desktop");
    assert!(!shows(&rt, "What it did"));
    click(&mut rt, "task/browser");
    click(&mut rt, "task/desktop");
    assert!(shows(&rt, "What it did") && rt.find("browser").is_none(), "one of them at a time");
}

/// `eval "$(scripts/test-server.sh --seed --demo --fake-claude)"`, then `cargo test -p huntaway-desktop real_shell -- --ignored`.
/// The board's own token: a device that was paired has no terminals.
#[test]
#[ignore = "needs a test server with the fake agent"]
fn a_real_shell_is_typed_to_and_a_real_page_opens() {
    let env = |name: &str| std::env::var(format!("HUNTAWAY_TEST_{name}")).expect(name);
    let mut rt = app("connect");
    let (tx, wakes) = channel();
    rt.state.waker = Some(Arc::new(move || tx.send(()).unwrap_or_default()));
    let link = huntaway_client::BoardLink { url: env("URL"), token: env("TOKEN") };
    rt.state.use_board(link.clone());
    let of_test = |rt: &Runtime<State>| rt.state.board.projects.iter().find(|p| p.id == env("PROJECT")).map(|p| p.host_id.clone());
    until(&mut rt, &wakes, "the board", |rt| of_test(rt).is_some());
    let host = of_test(&rt).unwrap();
    let other = Client::connect(link, Arc::new(|| {}));
    let task = json!({ "project_id": env("PROJECT"), "title": "A shell", "description": "Say hello", "status": "todo", "start": true });
    let mut made = other.call(&host, "tasks.create", json!({ "task": task }));
    let mut t = None;
    until(&mut rt, &wakes, "the task", |rt| {
        if t.is_none()
            && let Some(answer) = made.take()
        {
            t = Some(TaskRef { host: host.clone(), id: answer.expect("a task")["id"].as_str().expect("its id").to_owned() });
        }
        t.as_ref().and_then(|t| rt.state.task(t)).is_some_and(|t| t.status == Status::InReview)
    });
    rt.state.open = t;
    settle(&mut rt);
    click(&mut rt, "task/tab/terminal");
    until(&mut rt, &wakes, "the shell", |rt| shows(rt, "tmux"));
    write(&mut rt, "echo kia-$((40 + 2))");
    press(&mut rt, Key::Enter, Mods::NONE);
    until(&mut rt, &wakes, "what the shell says", |rt| rt.state.terminals.text().contains("kia-42"));
    click(&mut rt, "terminal/end");
    until(&mut rt, &wakes, "the end of the shell", |rt| shows(rt, "Session ended."));

    click(&mut rt, "task/tab/thread");
    click(&mut rt, "task/browser");
    write(&mut rt, &format!("{}/api/health", env("URL")));
    until(&mut rt, &wakes, "the browser", |rt| rt.find("browser/page").is_some());
    click(&mut rt, "browser/address");
    write(&mut rt, &format!("{}/api/health", env("URL")));
    press(&mut rt, Key::Enter, Mods::NONE);
    until(&mut rt, &wakes, "the page", |rt| rt.state.browser.address.text.ends_with("/api/health") && rt.state.prefs.browsed.len() == 1);
}

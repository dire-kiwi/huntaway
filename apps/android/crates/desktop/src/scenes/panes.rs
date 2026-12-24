//! What a task shows in the whole of its room: its terminal and its host's tools.

use std::sync::Arc;

use serde_json::json;

use super::{STUDIO, TASK, opened, task_ref};
use crate::state::State;
use crate::task::Tab;
use crate::terminal::{self, Shown};
use crate::{browser, desk};

const SHELL: &str = "\x1b[1;32m➜\x1b[0m \x1b[1;36m177-port-ui-to-rune\x1b[0m \x1b[1;34mgit:(\x1b[31mia/he-177-port-ui-to-rune\x1b[34m)\x1b[0m cargo test\r\n\
\x1b[1;32m   Compiling\x1b[0m huntaway-desktop v0.1.0\r\n\
\x1b[1;32m    Finished\x1b[0m `test` profile in 14.02s\r\n\
\x1b[1;32m     Running\x1b[0m unittests src/lib.rs\r\n\r\n\
running 3 tests\r\n\
test board::columns_fit_the_window ... \x1b[32mok\x1b[0m\r\n\
test board::a_card_moves ... \x1b[32mok\x1b[0m\r\n\
test cards::a_long_title_wraps ... \x1b[31mFAILED\x1b[0m\r\n\r\n\
\x1b[33mwarning\x1b[0m: see https://doc.rust-lang.org/book/ch11-00-testing.html\r\n\r\n\
\x1b[1;32m➜\x1b[0m \x1b[1;36m177-port-ui-to-rune\x1b[0m \x1b[1;34mgit:(\x1b[31mia/he-177-port-ui-to-rune\x1b[34m)\x1b[0m ";

const TOOL: &str = "\x1b[?1049h\x1b[H\x1b[2J\x1b[7m Status                       \x1b[0m  Unstaged changes\r\n\
 ✓ huntaway → ia/he-177       \x1b[31m-    let each = 240.0;\x1b[0m\r\n\
\x1b[7m Files                        \x1b[0m\x1b[32m +    let each = (width / shown as f32).max(COLUMN);\x1b[0m\r\n\
 \x1b[31mM\x1b[0m src/board.rs\r\n \x1b[32mA\x1b[0m src/cards/title.rs\r\n \x1b[33m?\x1b[0m notes.md\r\n";

/// The open task's host has two tools.
fn tooled(s: &mut State) {
    opened(s, |_| {});
    let board = Arc::make_mut(&mut s.board);
    let host = board.hosts.iter_mut().find(|h| h.id == STUDIO).expect("the host of the scene");
    let tools = json!([{ "id": "git", "name": "lazygit", "command": "lazygit" }, { "id": "top", "name": "htop", "command": "htop -d 20" }]);
    host.settings.terminal_tools = serde_json::from_value(tools).expect("tools");
    for tool in [None, Some("git"), Some("top")] {
        let answer = json!({ "available": true, "running": true, "cwd": "/home/me/code/huntaway/worktrees/177-port-ui-to-rune" });
        s.reads.put(STUDIO, terminal::STATUS, json!({ "task_id": TASK, "tool": tool }), answer);
    }
}

pub(super) fn connecting(s: &mut State) {
    tooled(s);
    s.task.tab = Some(Tab::Terminal);
}

pub(super) fn shell(s: &mut State) {
    connecting(s);
    terminal::put(s, &task_ref(TASK), None, SHELL, Shown::Open);
}

pub(super) fn tool(s: &mut State) {
    tooled(s);
    terminal::open_tool(s, &task_ref(TASK), "git");
    terminal::put(s, &task_ref(TASK), Some("git"), TOOL, Shown::Open);
}

pub(super) fn ended(s: &mut State) {
    tool(s);
    terminal::put(s, &task_ref(TASK), Some("git"), "", Shown::Ended);
}

pub(super) fn lost(s: &mut State) {
    shell(s);
    terminal::put(s, &task_ref(TASK), None, SHELL, Shown::Lost("the host went away"));
}

pub(super) fn unavailable(s: &mut State) {
    connecting(s);
    let answer = json!({ "available": false, "running": false, "cwd": null, "reason": "tmux isn't installed on studio" });
    s.reads.put(STUDIO, terminal::STATUS, json!({ "task_id": TASK, "tool": null }), answer);
}

/// A made-up page, and a made-up window: areas of one colour each, `w` by `h`.
fn picture(w: u32, h: u32, areas: &[([u32; 4], [u8; 3])]) -> Vec<u8> {
    let mut rgba = vec![255; (w * h * 4) as usize];
    for ([x, y, wide, high], ink) in areas {
        for at in (*y..y + high).flat_map(|row| (*x..x + wide).map(move |col| ((row * w + col) * 4) as usize)) {
            rgba[at..at + 3].copy_from_slice(ink);
        }
    }
    rune::ClipboardImage::from_rgba(w, h, &rgba).expect("a picture").png().to_vec()
}

fn page() -> Vec<u8> {
    let line = |y: u32, w: u32| ([60, y, w, 10], [198, 204, 214]);
    let card = |x: u32| ([x, 300, 180, 120], [228, 236, 248]);
    picture(
        700,
        760,
        &[([0, 0, 700, 64], [30, 58, 95]), ([60, 110, 320, 28], [40, 46, 58]), line(170, 560), line(194, 520), line(218, 340), card(60), card(260), card(460)],
    )
}

pub(super) fn browsed(s: &mut State) {
    tooled(s);
    browser::put(s, &task_ref(TASK), r#"{ "type": "viewport", "width": 700, "height": 760 }"#, Some(page()));
}

pub(super) fn browser_empty(s: &mut State) {
    tooled(s);
    browser::put(s, &task_ref(TASK), "{}", None);
}

pub(super) fn browser_installing(s: &mut State) {
    tooled(s);
    let said = r#"{ "type": "installing", "phase": "downloading", "received": 41000000, "total": 118000000 }"#;
    browser::put(s, &task_ref(TASK), said, None);
}

pub(super) fn browser_failed(s: &mut State) {
    tooled(s);
    browser::put(s, &task_ref(TASK), r#"{ "type": "error", "message": "There is no Chromium for this host." }"#, None);
}

/// The host's agents may use its desktop.
fn desktop(s: &mut State) {
    tooled(s);
    s.reads.put(
        STUDIO,
        "desktop.status",
        serde_json::Value::Null,
        json!({ "enabled": true, "installed": { "path": "/opt/cua", "source": "installed", "version": "1" } }),
    );
}

pub(super) fn watched(s: &mut State) {
    desktop(s);
    let ago = |minutes| super::ago(minutes);
    let ops = json!([
        { "id": "o3", "summary": "Click “Save” in Text Editor", "status": "running", "result": null, "created_at": ago(0) },
        { "id": "o2", "summary": "Type 41 characters into the document", "status": "ok", "result": "The text is there.", "created_at": ago(1) },
        { "id": "o1", "summary": "Open Text Editor", "status": "failed", "result": "It isn't installed.", "created_at": ago(3) },
    ]);
    s.reads.put(STUDIO, "desktop.ops", json!({ "task_id": TASK }), json!({ "ops": ops, "target": null }));
    let window = picture(
        640,
        400,
        &[([0, 0, 640, 400], [36, 38, 46]), ([0, 0, 640, 30], [58, 62, 74]), ([30, 60, 420, 10], [150, 156, 170]), ([30, 84, 360, 10], [150, 156, 170])],
    );
    let data = huntaway_client::logic::base64::encode(&window);
    desk::put(s, &task_ref(TASK), &json!({ "frame": { "mime": "image/png", "data": data, "pid": 4120, "window_id": 7, "hash": "a" } }));
}

pub(super) fn unwatched(s: &mut State) {
    desktop(s);
    desk::put(s, &task_ref(TASK), &json!({ "frame": null, "reason": "The agent hasn't looked at the desktop yet." }));
}

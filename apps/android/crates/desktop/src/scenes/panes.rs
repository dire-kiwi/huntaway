//! What a task shows in the whole of its room: its terminal and its host's tools.

use std::sync::Arc;

use serde_json::json;

use super::{STUDIO, TASK, opened, task_ref};
use crate::state::State;
use crate::task::Tab;
use crate::terminal::{self, Shown};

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

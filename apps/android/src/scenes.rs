//! Named states for `--scene` and for the screens' tests: a board that needs no server.
//!
//! Each scene sets the state up as a person would have left it. Add yours to [`SCENES`]; start from [`board`].

use std::sync::Arc;

use huntaway_client::logic::board::iso;
use huntaway_client::{Board, BoardLink, FoundBoard, ThreadView, model};
use rune::TextEdit;
use serde_json::{Value, json};

use crate::screens::{connect::Way, new_task, page};
use crate::state::{Phase, Screen, Sheet, State, Tab, TaskRef};

/// The clock every scene shows.
pub const NOW: i64 = 1_795_000_000_000;
/// The scenes' own computer, the one the hub runs on, and another.
pub const STUDIO: &str = "studio";
pub const LAPTOP: &str = "laptop";
/// The task whose thread has a row of every kind, and the assistant's.
pub const TASK: &str = "t-177";
pub const ASSISTANT: &str = "t-assistant";

/// A scene's name, and what sets it up.
pub type Scene = (&'static str, fn(&mut State));

pub const SCENES: &[Scene] = &[
    ("starting", |_| {}),
    ("connect", connect),
    ("connect-looking", |s| {
        connect(s);
        s.connect.found.clear();
        s.connect.looking = true;
    }),
    ("connect-pin", |s| {
        connect(s);
        s.connect.open = Some(STUDIO.into());
        s.connect.pin = TextEdit::new("123 45");
        s.connect.error = Some((Way::Found, "That PIN is wrong or has run out. Look at the board for a new one.".into()));
    }),
    ("connect-address", |s| {
        connect(s);
        s.connect.found.clear();
        s.connect.link = TextEdit::new("http://my-computer:7879");
    }),
    ("inbox", board),
    ("inbox-empty", |s| {
        board(s);
        let board = Arc::make_mut(&mut s.board);
        board.prompts.clear();
        board.tasks.clear();
    }),
    ("tasks", |s| on(s, Tab::Tasks)),
    ("tasks-search", |s| {
        on(s, Tab::Tasks);
        (s.tasks.searching, s.tasks.text) = (true, TextEdit::new("phone"));
    }),
    ("tasks-none", |s| {
        on(s, Tab::Tasks);
        (s.tasks.searching, s.tasks.text) = (true, TextEdit::new("nothing like it"));
    }),
    ("tasks-many", |s| {
        on(s, Tab::Tasks);
        many(s, 5000);
    }),
    ("project", |s| {
        on(s, Tab::Tasks);
        s.sheet = Some(Sheet::Project);
    }),
    ("profile", |s| {
        on(s, Tab::Tasks);
        s.sheet = Some(Sheet::Profile);
    }),
    ("new-task", |s| {
        on(s, Tab::Tasks);
        new_task::begin(s);
    }),
    ("ask-link", |s| {
        board(s);
        s.sheet = Some(Sheet::AskLink("https://github.com/dire-kiwi/huntaway-effect/pull/177/files#diff-0f1e2d3c4b5a69788796a5b4c3d2e1f0".into()));
    }),
    ("reconnecting", |s| away(s, model::Session::Offline("The board closed the connection.".into()))),
    ("refused", |s| {
        away(s, model::Session::Unauthorized);
        s.tab = Tab::Board;
    }),
    ("forget", |s| {
        on(s, Tab::Board);
        s.sheet = Some(Sheet::Forget);
    }),
    ("assistant", |s| assistant(s, Ok(ASSISTANT))),
    ("assistant-failed", |s| assistant(s, Err("The host didn't answer in time."))),
    ("docs", |s| on(s, Tab::Docs)),
    ("board", |s| on(s, Tab::Board)),
    ("task", |s| {
        board(s);
        s.open(Screen::Task(task_ref(TASK)));
    }),
    ("task-tools", |s| {
        opened(s, |v| {
            v.items.truncate(5);
            v.requests.clear();
        });
        crate::screens::thread::toggle(s, &task_ref(TASK), "tools:c1");
    }),
    ("task-streaming", |s| {
        opened(s, |v| {
            v.requests.clear();
            v.preview = Some("The thread is a **virtual list**: a reply that streams in costs\n\n- its own row".into());
        });
    }),
    ("task-empty", |s| opened(s, |v| *v = ThreadView { loaded: true, ..ThreadView::default() })),
    ("task-loading", |s| opened(s, |v| *v = ThreadView::default())),
    ("task-failed", |s| opened(s, |v| v.failed = Some("This task's thread can't be read.".into()))),
    ("task-short", |s| {
        opened(s, |v| {
            v.items.truncate(2);
            v.requests.clear();
            v.older = true;
        });
    }),
    ("task-attention", |s| {
        board(s);
        s.threads.insert(task_ref("t-168"), Arc::new(assistant_thread()));
        s.open(Screen::Task(task_ref("t-168")));
    }),
    ("task-menu", |s| over(s, Sheet::TaskMenu(task_ref(TASK)))),
    ("task-move", |s| over(s, Sheet::TaskMove(task_ref(TASK)))),
    ("task-held", |s| over(s, Sheet::TaskHeld(task_ref(TASK), model::Status::InReview))),
    ("task-details", |s| over(s, Sheet::TaskDetails(task_ref(TASK)))),
];

/// The open task with its thread changed.
fn opened(s: &mut State, change: fn(&mut ThreadView)) {
    board(s);
    let mut view = thread();
    change(&mut view);
    s.threads.insert(task_ref(TASK), Arc::new(view));
    s.open(Screen::Task(task_ref(TASK)));
}

fn over(s: &mut State, sheet: Sheet) {
    opened(s, |_| {});
    s.sheet = Some(sheet);
}

fn assistant(s: &mut State, answer: Result<&str, &str>) {
    on(s, Tab::Assistant);
    let answer = answer.map(str::to_owned).map_err(str::to_owned);
    s.assistant.tasks.insert((STUDIO.into(), "work".into()), Some(answer));
}

macro_rules! read {
    ($v:expr) => {
        serde_json::from_value($v).expect("a scene's fixture has the model's shape")
    };
}

pub fn task_ref(id: &str) -> TaskRef {
    TaskRef { host: STUDIO.into(), id: id.into() }
}

fn on(s: &mut State, tab: Tab) {
    board(s);
    s.tab = tab;
}

fn connect(s: &mut State) {
    s.phase = Phase::Connect;
    s.connect.port = TextEdit::new("7879");
    let board = |id: &str, name: &str, url: &str, pairs| FoundBoard { host_id: id.into(), name: name.into(), url: url.into(), pairs };
    s.connect.found = vec![board(STUDIO, "Studio", "http://192.168.1.20:7879", true), board("mini", "Mac mini", "http://192.168.1.31:7879", false)];
}

fn away(s: &mut State, session: model::Session) {
    board(s);
    Arc::make_mut(&mut s.board).sessions.insert(STUDIO.into(), session);
}

/// Fills the board with `count` more tasks, as one in use for years has.
pub fn many(s: &mut State, count: usize) {
    let statuses = ["in_progress", "in_review", "todo", "backlog", "done"];
    let board = Arc::make_mut(&mut s.board);
    for (i, minutes) in (0..count).zip(0..) {
        let title = format!("Task {i} of a board in use for years");
        let made = task([STUDIO, &format!("m-{i}"), &format!("HE-{}", 1000 + i), "p-he"], statuses[i % 5], minutes, &title, json!({}));
        board.tasks.insert((STUDIO.to_owned(), made.id.clone()), Arc::new(made));
    }
}

fn ago(minutes: i64) -> String {
    iso(NOW - minutes * 60_000)
}

/// Several hosts, profiles and projects, a task in every status, prompts and two threads.
pub fn board(s: &mut State) {
    s.phase = Phase::Board;
    s.now = NOW;
    s.link = BoardLink { url: "http://192.168.1.20:7879".into(), token: "secret".into() };
    s.board = Arc::new(fixture());
    s.threads.insert(task_ref(TASK), Arc::new(thread()));
    s.threads.insert(task_ref(ASSISTANT), Arc::new(assistant_thread()));
    let plugin = |id: &str, name: &str| read!(json!({ "id": id, "name": name, "nav": { "title": name } }));
    page::set_plugins(s, STUDIO, vec![plugin("docs", "Docs"), plugin("images", "Images")]);
}

/// A task by its host, id, key and project.
fn task([host, id, key, project]: [&str; 4], status: &str, minutes: i64, title: &str, more: Value) -> model::Task {
    let mut v = json!({
        "host_id": host, "id": id, "key": key, "kind": "task", "profile_id": if project == "p-site" { "home" } else { "work" }, "project_id": project,
        "title": title, "status": status, "position": minutes, "created_at": ago(minutes + 90), "updated_at": ago(minutes), "last_activity_at": ago(minutes),
    });
    if let (Some(v), Value::Object(more)) = (v.as_object_mut(), more) {
        v.extend(more);
    }
    read!(v)
}

fn fixture() -> Board {
    let host = |id: &str, name: &str, local: bool, connected: bool| -> model::Host {
        read!(json!({ "id": id, "name": name, "local": local, "connected": connected, "status": "connected", "protocol": 1 }))
    };
    let profile = |host: &str, id: &str, name: &str| -> model::Profile { read!(json!({ "host_id": host, "id": id, "name": name })) };
    let project = |host: &str, id: &str, of: &str, name: &str, key: &str| -> model::Project {
        read!(json!({ "host_id": host, "id": id, "profile_id": of, "name": name, "key": key }))
    };
    let tasks = [
        task(
            [STUDIO, TASK, "HE-177", "p-he"],
            "in_progress",
            2,
            "Port the phone app to Rune and draw it natively on Android",
            json!({
                "running": true, "steerable": true, "run_started_at": ago(14), "branch": "ia/he-177-port-ui-to-rune", "model": "opus",
                "description": "Port **apps/mobile** to Rune.\n\n- the same screens\n- the same words\n\nSee `docs/plan/11-mobile.md`.",
                "pr_url": "https://github.com/dire-kiwi/huntaway-effect/pull/177", "pr_checks": { "outcome": "pending", "pending": 3, "passed": 4 },
                "todos": [
                    { "text": "Port the board's lists", "status": "completed" },
                    { "text": "Port the thread", "status": "in_progress" },
                    { "text": "Check it on a phone", "status": "pending" },
                ],
            }),
        ),
        task([STUDIO, "t-170", "HE-170", "p-he"], "needs_attention", 6, "Merge the desktop build into the release workflow", json!({ "running": true })),
        task(
            [STUDIO, "t-168", "HE-168", "p-he"],
            "needs_attention",
            31,
            "Restore a board from a backup made by an older version",
            json!({
                "attention_reason": "The run failed: the backup's schema is newer than this server knows, and it can't be read back without a migration that isn't written yet.",
            }),
        ),
        task([LAPTOP, "t-12", "RN-12", "p-notes"], "needs_attention", 48, "Which spring do sheets open with?", json!({ "running": true })),
        task(
            [STUDIO, "t-172", "HE-172", "p-he"],
            "in_progress",
            9,
            "Wait on CI before moving a task to review",
            json!({
                "running": true, "agent_wait": { "reason": "CI on #172", "since": ago(9), "until": ago(-20) },
            }),
        ),
        task(
            [STUDIO, "t-173", "HE-173", "p-he"],
            "in_progress",
            12,
            "Rebuild the search index",
            json!({ "running": true, "background_work": { "idle": true } }),
        ),
        task(
            [STUDIO, "t-165", "HE-165", "p-he"],
            "in_review",
            22,
            "Show diffs with word-level highlights",
            json!({
                "review_unread": true, "pr_url": "https://github.com/dire-kiwi/huntaway-effect/pull/165", "pr_checks": { "outcome": "failed", "more_failed": 1 },
            }),
        ),
        task(
            [LAPTOP, "t-9", "RN-9", "p-notes"],
            "in_review",
            150,
            "Notes on virtual rows",
            json!({ "review_unread": true, "pr_checks": { "outcome": "passed" } }),
        ),
        task(
            [STUDIO, "t-160", "HE-160", "p-he"],
            "ready_for_merge",
            300,
            "Keep model picks when a config is reset",
            json!({ "pr_checks": { "outcome": "pending" } }),
        ),
        task([STUDIO, "t-178", "HE-178", "p-he"], "todo", 65, "Widget with the agents at work", json!({ "waiting": true })),
        task([STUDIO, "t-179", "HE-179", "p-he"], "todo", 3000, "Notifications that say what a prompt asks", json!({})),
        task([LAPTOP, "t-14", "RN-14", "p-notes"], "backlog", 20_000, "Try the glass bar", json!({})),
        task([STUDIO, "t-150", "HE-150", "p-he"], "done", 1500, "Pair a phone with a PIN", json!({ "done_at": ago(1500) })),
        task([STUDIO, "t-148", "HE-148", "p-he"], "done", 4500, "Search the network for boards", json!({ "done_at": ago(4500) })),
        task([STUDIO, "t-30", "WEB-30", "p-site"], "in_progress", 1, "New photos on the front page", json!({ "running": true })),
        task([STUDIO, ASSISTANT, "HE-1", "p-he"], "in_progress", 3, "Assistant", json!({ "task_type": "assistant", "project_id": null })),
    ];
    let prompt = |host: &str, id: &str, task: &str, tool: &str, minutes: i64, input: Value| -> model::Prompt {
        read!(json!({ "host_id": host, "id": id, "task_id": task, "tool_name": tool, "input": input, "created_at": ago(minutes) }))
    };
    Board {
        revision: 1,
        loaded: true,
        configs: Vec::new(),
        local_host_id: Some(STUDIO.into()),
        hosts: vec![host(STUDIO, "Studio", true, true), host(LAPTOP, "Ivan's laptop", false, true), host("mini", "Mac mini", false, false)],
        sessions: [(STUDIO.to_owned(), model::Session::Live), (LAPTOP.to_owned(), model::Session::Connecting)].into(),
        profiles: vec![profile(STUDIO, "work", "Work"), profile(LAPTOP, "work", "Work"), profile(STUDIO, "home", "Personal")],
        projects: vec![
            project(STUDIO, "p-he", "work", "Huntaway", "HE"),
            project(LAPTOP, "p-notes", "work", "Rune notes", "RN"),
            project(STUDIO, "p-site", "home", "Website", "WEB"),
        ],
        tasks: tasks.into_iter().map(|t| ((t.host_id.clone(), t.id.clone()), Arc::new(t))).collect(),
        pens: Vec::new(),
        archived: Vec::new(),
        prompts: vec![
            prompt(
                STUDIO,
                "r-1",
                "t-170",
                "Bash",
                6,
                json!({ "command": "git push --force-with-lease origin ia/he-170-desktop-build-into-the-release-workflow" }),
            ),
            prompt(LAPTOP, "r-2", "t-12", "AskUserQuestion", 48, json!({ "questions": [] })),
        ],
    }
}

fn view(items: Value, requests: Value) -> ThreadView {
    let items: Vec<model::Item> = read!(items);
    let requests: Vec<model::Request> = read!(requests);
    ThreadView {
        revision: 1,
        loaded: true,
        items: items.into_iter().map(Arc::new).collect(),
        requests: requests.into_iter().map(Arc::new).collect(),
        ..ThreadView::default()
    }
}

/// A thread with a row of every kind.
pub fn thread() -> ThreadView {
    let call = |id: &str, minutes: i64, name: &str, kind: &str, status: &str, more: Value| {
        let mut v = json!({ "id": id, "type": "tool_call", "name": name, "kind": kind, "status": status, "created_at": ago(minutes) });
        if let (Some(v), Value::Object(more)) = (v.as_object_mut(), more) {
            v.extend(more);
        }
        v
    };
    view(
        json!([
            { "id": "u1", "type": "user_message", "created_at": ago(60), "text": "Port the phone app to Rune, please. Start with the lists." },
            { "id": "a1", "type": "assistant_message", "created_at": ago(59), "text": "I'll read the app first, then port **one screen at a time**." },
            call("c1", 58, "Read", "read", "completed", json!({ "path": "apps/mobile/src/components/ui.tsx" })),
            call("c2", 57, "Bash", "shell", "completed", json!({ "command": "cargo check --workspace" })),
            call("c3", 56, "Bash", "shell", "failed", json!({ "command": "cargo clippy --all-targets -- -D warnings" })),
            { "id": "a2", "type": "assistant_message", "created_at": ago(50), "text": concat!(
                "## What's done\n\nThe **lists** are ported:\n\n1. Inbox\n2. Tasks, with `virtual_rows`\n   - folded *Backlog*\n   - folded *Done*\n\n",
                "```rust\npub fn view(s: &State, cx: &mut Cx<State>) -> El {\n    col().w_full().h_full()\n}\n```\n\n",
                "| Screen | State |\n|---|---|\n| Inbox | done |\n| Thread | next |\n\n> Rune draws at the display's own rate.\n\nSee [HE-165](/t/t-165) and https://github.com/anomalyco/rune.") },
            call("c4", 45, "publish_document", "mcp", "completed", json!({ "server": "docs", "result": { "content": "{\"slug\":\"rune-port\",\"version\":2,\"url\":\"http://127.0.0.1:7879/docs/work/d/rune-port/\"}" } })),
            { "id": "n1", "type": "notice", "level": "info", "created_at": ago(40), "text": "The agent's model was changed to Opus." },
            { "id": "n2", "type": "notice", "level": "warning", "created_at": ago(39), "text": "The context is 80% full." },
            { "id": "n3", "type": "notice", "level": "info", "code": "routine_report", "created_at": ago(38), "text": "All green.",
                "metadata": { "automation": "Nightly checks", "outcome": "reported", "text": "All **214** tests passed." } },
            { "id": "u2", "type": "user_message", "created_at": ago(30), "text": "Good. Now the thread, and keep the look: the bubble on the right wraps a longer message like this one." },
            { "id": "f1", "type": "turn_result", "ok": false, "created_at": ago(29), "error": "The run failed: the model was overloaded." },
            { "id": "u3", "type": "user_message", "created_at": ago(20), "text": "Try again" },
            { "id": "a3", "type": "assistant_message", "created_at": ago(18), "text": "Trying again." },
            call("c5", 16, "Edit", "edit", "completed", json!({ "changes": [{ "path": "apps/android/src/screens/thread.rs" }] })),
            call("c6", 2, "Bash", "shell", "running", json!({ "command": "cargo build --bin huntaway-phone" })),
        ]),
        json!([
            { "id": "q-old", "type": "permission", "created_at": ago(17), "name": "Edit", "input": { "file_path": "src/ui.rs" }, "resolution": { "outcome": "allow" } },
            { "id": "q-1", "type": "permission", "tool_call_id": "c6", "created_at": ago(2), "name": "Bash", "input": { "command": "cargo build --bin huntaway-phone" } },
            { "id": "q-2", "type": "question", "created_at": ago(1), "questions": [
                { "id": "spring", "header": "Motion", "question": "How should a screen come in?", "allow_other": true, "options": [
                    { "label": "Slide", "description": "From the right, as Android 14 does" }, { "label": "Fade" }] },
                { "id": "abi", "question": "Which phones?", "multi_select": true, "options": [{ "label": "arm64" }, { "label": "x86_64" }] },
            ] },
            { "id": "q-3", "type": "plan", "created_at": ago(0), "name": "ExitPlanMode", "plan": "## Plan\n\n1. Port the thread\n2. Check it on a phone" },
        ]),
    )
}

pub fn assistant_thread() -> ThreadView {
    view(
        json!([
            { "id": "u1", "type": "user_message", "created_at": ago(20), "text": "What needs me?" },
            { "id": "a1", "type": "assistant_message", "created_at": ago(19), "text": "Three tasks wait on you:\n\n- **HE-170** asks to push\n- **HE-168** failed\n- **RN-12** has a question" },
        ]),
        json!([]),
    )
}

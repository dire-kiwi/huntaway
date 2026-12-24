//! What an agent does beside its own words: its subagents, its finished turns, what goes on in the background.

use std::sync::Arc;

use huntaway_client::logic::base64;
use huntaway_client::logic::message::{Attached, with_attachments};
use huntaway_client::{ThreadView, model};
use rune::TextEdit;
use serde_json::{Value, json};

use super::{STUDIO, State, TASK, ago, change, opened, task_ref, turns};
use crate::state::Over;
use crate::task::{Here, Shared};

pub(crate) const AGENT: &str = "legacy:31:s1";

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

pub(super) fn put(s: &mut State, items: Value, requests: Value) {
    opened(s, |_| {});
    s.threads.insert(task_ref(TASK), Arc::new(view(items, requests)));
}

/// A thread whose agent started three subagents, one of which started another and asks for something.
pub(crate) fn agents(s: &mut State) {
    let agent = |id: &str, status: &str, input: Value, more: Value| {
        let mut one = json!({ "id": id, "type": "tool_call", "kind": "subagent", "name": "Task", "status": status, "created_at": ago(9), "input": input });
        one.as_object_mut().expect("an object").extend(more.as_object().expect("an object").clone());
        one
    };
    put(
        s,
        json!([
            { "id": "legacy:30", "type": "user_message", "created_at": ago(10), "text": "Look into the routes" },
            agent(AGENT, "running", json!({ "description": "Find the routes", "prompt": "Find every route.\nSay which are unused.", "subagent_type": "Explore" }),
                json!({ "subagent": { "status": "running", "activity": "Reading src/route.rs", "tool_uses": 3, "model": "haiku" } })),
            agent("legacy:31:s2", "completed", json!({ "description": "Read the notes", "prompt": "Read them." }),
                json!({ "subagent": { "status": "completed", "ended_at": ago(8) }, "result": { "content": "The notes are **short**." } })),
            agent("legacy:31:s3", "failed", json!({ "description": "Run the linter", "prompt": "Run it." }),
                json!({ "subagent": { "status": "failed" }, "result": { "content": "No such command: lint" } })),
            { "id": "legacy:32", "type": "assistant_message", "parent_id": AGENT, "created_at": ago(8), "text": "I start with `src/route.rs`." },
            agent("legacy:33:s4", "running", json!({ "description": "Count them", "prompt": "Count the routes." }),
                json!({ "parent_id": AGENT, "subagent": { "status": "running", "background": true } })),
            { "id": "legacy:34:c1", "type": "tool_call", "kind": "shell", "name": "Bash", "parent_id": "legacy:33:s4", "status": "running", "created_at": ago(7), "input": { "command": "grep -c route src" } },
        ]),
        json!([{ "id": "legacy:35", "type": "permission", "tool_call_id": "legacy:34:c1", "parent_id": "legacy:33:s4", "created_at": ago(7), "name": "Bash", "input": { "command": "grep -c route src" } }]),
    );
}

pub(super) fn agents_open(s: &mut State) {
    agents(s);
    crate::thread::toggle(s, &task_ref(TASK), AGENT);
}

pub(super) fn agent(s: &mut State) {
    agents(s);
    crate::agents::show(s, &task_ref(TASK), Some(AGENT));
}

pub(super) fn agents_menu(s: &mut State) {
    agents(s);
    s.beside = true;
    s.over = Some(Over::Agents(task_ref(TASK)));
}

/// Finished turns, in one line each.
pub(crate) fn turns_done(s: &mut State) {
    put(
        s,
        json!([
            { "id": "legacy:10", "type": "user_message", "created_at": ago(200), "text": "Move the routes into a file of their own" },
            { "id": "legacy:11:c1", "type": "tool_call", "kind": "shell", "name": "Bash", "status": "completed", "created_at": ago(199), "input": { "command": "cat src/main.rs" }, "result": { "content": "fn main() {}" } },
            { "id": "legacy:12:c2", "type": "tool_call", "kind": "shell", "name": "Bash", "status": "failed", "created_at": ago(198), "input": { "command": "cargo clippy" }, "result": { "content": "an error" } },
            { "id": "legacy:14", "type": "assistant_message", "created_at": ago(197), "text": "The routes are in `route.rs` now." },
            { "id": "legacy:15", "type": "turn_result", "ok": true, "created_at": ago(196), "duration_ms": 252_000.0, "metadata": { "total_cost_usd": 0.412, "subtype": "success" } },
            { "id": "legacy:20", "type": "user_message", "created_at": ago(100), "text": "Say why in the notes" },
            { "id": "legacy:21:c3", "type": "tool_call", "kind": "edit", "name": "Edit", "status": "completed", "created_at": ago(99), "input": { "file_path": "notes.md" } },
            { "id": "legacy:22", "type": "turn_result", "ok": false, "interrupted": true, "created_at": ago(98), "duration_ms": 9_000.0 },
        ]),
        json!([{ "id": "legacy:13", "type": "permission", "created_at": ago(198), "name": "Bash", "input": { "command": "cargo clippy" }, "resolution": { "outcome": "allow" } }]),
    );
    change(s, TASK, |t| (t.running, t.use_worktree) = (false, true));
    let board = Arc::make_mut(&mut s.board);
    board.hosts[0].settings.experiments = vec!["fold_turns".into()];
    let mut all = turns();
    all["turns"][1]["stale"] = json!(true);
    s.reads.put(STUDIO, "checkpoints.turns", json!({ "task_id": TASK }), all);
}

/// Commands that go on after the agent's turn, and the servers it left.
pub(crate) fn background(s: &mut State) {
    turns_done(s);
    change(s, TASK, |t| {
        t.running = true;
        t.background_work = Some(read!(json!({ "idle": true, "tasks": [
            { "id": "bash_1", "kind": "shell", "description": "Watch the tests", "command": "cargo watch -x test", "since": ago(42), "waited": false },
            { "id": "bash_2", "kind": "shell", "command": "sleep 60", "since": ago(1), "waited": true },
        ] })));
        t.servers = vec![
            read!(
                json!({ "port": 5173, "address": "127.0.0.1", "pid": 4242, "pgid": 4242, "command": "vite --port 5173", "since": ago(30), "detached": true })
            ),
            read!(
                json!({ "port": 8080, "address": "0.0.0.0", "pid": 4343, "pgid": 4343, "command": "python -m http.server", "since": ago(3), "forwarded": "abc" })
            ),
        ];
    });
    s.task.shared = Some(Shared { port: 8080, command: "tailcat forward abcdef0123456789 8080".into(), here: Here::Failed("tailcat: no such share".into()) });
}

/// A thread that asks for each of `asked`: a tool's request with its input, or a question of the board's.
fn asking(s: &mut State, asked: Vec<Value>) {
    put(s, json!([{ "id": "legacy:1", "type": "user_message", "created_at": ago(30), "text": "Tidy the board up" }]), Value::Array(asked));
}

fn tool(id: &str, name: &str, input: Value, kind: Option<&str>) -> Value {
    json!({
        "id": id, "type": "permission", "name": name, "kind": "tool", "created_at": ago(5), "input": input,
        "metadata": { "tool_name": name, "request_id": format!("p-{id}"), "status": "pending", "kind": kind, "message_id": 40 },
    })
}

fn settled(mut one: Value, status: &str, outcome: &str) -> Value {
    one["metadata"]["status"] = status.into();
    one["resolution"] = json!({ "outcome": outcome });
    one
}

pub(super) fn approvals(s: &mut State) {
    let project = json!({ "key": "HE", "name": "Huntaway" });
    let graph = json!({
        "nodes": [
            { "id": "a", "kind": "column", "status": "in_review", "prompt": "" },
            { "id": "b", "kind": "agent", "name": "Security review", "output": "verdict", "prompt": "Look for holes.", "tab": "Security", "model": "opus" },
            { "id": "c", "kind": "send_to_task", "message": "", "max_rounds": 2 },
        ],
        "edges": [{ "from": "a", "to": "b", "port": "out" }, { "from": "b", "to": "c", "port": "issues" }],
    });
    asking(
        s,
        vec![
            tool(
                "a1",
                "update_project",
                json!({ "project": project, "reason": "The checks are slow", "changes": [
                { "field": "permission_mode", "from": null, "to": "auto", "needs_approval": true }, { "field": "setup_script", "from": "", "to": "pnpm install\npnpm build" },
            ] }),
                Some("project"),
            ),
            tool(
                "a2",
                "delete_task",
                json!({ "project": project, "delete": { "id": "x", "key": "HE-12", "title": "An old idea", "status": "backlog", "branch": "ia/he-12", "running": false }, "delete_branch": true }),
                Some("delete_task"),
            ),
            tool(
                "a3",
                "create_workflow",
                json!({ "op": "create", "project": project, "workflow": { "name": "Security", "enabled": true, "graph": graph, "configs": [{ "node": "b", "name": "Work", "agent": "codex" }] } }),
                Some("workflow"),
            ),
            tool(
                "a4",
                "create_project",
                json!({ "op": "create", "project": { "key": "NEW", "name": "New site" }, "board": "Work", "repo_path": "/home/sam/new-site", "exists": false, "git": false, "permission_mode": "default" }),
                Some("project"),
            ),
            settled(
                tool("a5", "create_automation", json!({ "op": "create", "reason": "To look at the mail each morning" }), Some("automation")),
                "allowed",
                "allow",
            ),
        ],
    );
}

/// The person's own services: a mail, an event, their sign-ins, a connection.
pub(super) fn services(s: &mut State) {
    let connection = |id: &str| {
        json!({ "id": id, "type": "question", "created_at": ago(4), "questions": [{ "id": "q", "question": "Connect" }],
                "metadata": { "connection": "google", "reason": "To read your calendar", "problem": "No account is signed in." } })
    };
    asking(
        s,
        vec![
            tool(
                "m1",
                "mcp__google__send_gmail_message",
                json!({ "to": "sam@example.com", "subject": "Lunch", "body": "Shall we?\n\nSee you.", "attachments": ["menu.pdf"] }),
                None,
            ),
            tool(
                "e1",
                "mcp__google__create_event",
                json!({ "summary": "Lunch", "start_time": "2026-12-24T12:00:00", "end_time": "2026-12-24T13:00:00", "timezone": "Pacific/Auckland", "attendees": ["sam@example.com"], "add_google_meet": true }),
                None,
            ),
            tool(
                "s1",
                "mcp__spaces__space_request_sign_ins",
                json!({ "space_name": "Shopping", "browser_label": "Chrome", "profile_label": "Home", "sites": ["shop.example.com"], "not_found": ["old.example.com"],
                "offered": [{ "site": "shop.example.com", "cookie_count": 12, "storage_count": 2 }, { "site": "id.example.com", "cookie_count": 1, "identity_provider": true }] }),
                None,
            ),
            connection("legacy:44"),
        ],
    );
    Arc::make_mut(&mut s.board).hosts[0].settings.experiments = vec!["draft_cards".into()];
}

/// A learning subject's questions: one marked, one with a hint, one in code.
pub(super) fn quizzes(s: &mut State) {
    let ask = |id: &str, number: i64, kind: &str, said: &str, more: Value| {
        let mut card = json!({ "subject_id": "sub", "question_id": format!("q{number}"), "number": number, "kind": kind, "objectives": ["Ownership"], "final": false, "options": null, "starter": null, "language": "rust" });
        card.as_object_mut().expect("an object").extend(more.as_object().expect("an object").clone());
        json!({ "id": id, "type": "question", "created_at": ago(4), "questions": [{ "id": "q", "question": said }], "metadata": { "quiz": card } })
    };
    let mut first = ask("legacy:40", 1, "explain", "Why does this **move**?", json!({}));
    first["resolution"] = json!({ "outcome": "answer", "answers": { "q": ["Because `String` isn't Copy"] } });
    asking(
        s,
        vec![
            first,
            ask(
                "legacy:41",
                2,
                "pick",
                "Which one borrows?\n\n**Hint:** Look for `&`",
                json!({ "options": ["`f(s)`", "`f(&s)`", "Neither of them"], "hint": "Look for `&`" }),
            ),
            ask(
                "legacy:42",
                3,
                "fix",
                "Make it compile",
                json!({ "starter": "fn main() {\n    let s = String::new();\n    drop(s);\n    print(s);\n}", "final": true }),
            ),
        ],
    );
    let marks = json!({ "questions": [{ "id": "q1", "mark": "correct", "hinted": true, "feedback": "Right: it **moves**.", "expected": "It isn't Copy." }] });
    s.reads.put(STUDIO, "learning.subject", json!({ "id": "sub" }), marks);
}

pub(super) fn suggested(s: &mut State) {
    let one = |id: &str, key: &str, title: &str, reason: &str, more: Value| {
        let mut one = json!({ "task_id": id, "key": key, "title": title, "reason": reason, "actions": ["done", "delete"], "remind_at": null, "message": null, "outcome": null });
        one.as_object_mut().expect("an object").extend(more.as_object().expect("an object").clone());
        one
    };
    let all = json!({ "title": "What is left of last week", "suggestions": [
        one("t-165", "HE-165", "Show diffs", "Its pull request was closed.", json!({})),
        one("t-178", "HE-178", "Widget", "Nothing has happened for a while.", json!({ "actions": ["remind", "message"], "remind_at": "3d", "message": "Is this still wanted?" })),
        one("t-160", "HE-160", "Model picks", "It is ready.", json!({ "outcome": { "choice": "merge" } })),
    ] });
    put(
        s,
        json!([{ "id": "legacy:9", "type": "notice", "level": "info", "code": "task_suggestions", "created_at": ago(9), "text": "Suggestions", "metadata": all }]),
        json!([]),
    );
}

/// Answers that can still be sent once the run has ended, and what was said to settled ones.
pub(super) fn late(s: &mut State) {
    let question = |id: &str, status: &str| {
        json!({ "id": id, "type": "question", "created_at": ago(5), "questions": [{ "id": "q", "question": "Which look?", "options": [{ "label": "Cards" }, { "label": "Rows" }] }],
                "resolution": { "outcome": "cancel" },
                "metadata": { "tool_name": "AskUserQuestion", "request_id": format!("p-{id}"), "status": status, "message_id": 40, "agent": "claude",
                              "input": { "questions": [{ "question": "Which look?", "options": [{ "label": "Cards", "preview": "+----+\n| a  |\n+----+" }, { "label": "Rows" }] }] } } })
    };
    let mut told = question("l1", "allowed");
    (told["metadata"]["answers"], told["metadata"]["late"]) = (json!([["Rows", "with lines"]]), json!(true));
    let mut plan = json!({ "id": "l3", "type": "plan", "created_at": ago(4), "name": "ExitPlanMode", "plan": "# Plan: Rows\n\n1. Draw them", "resolution": { "outcome": "deny" } });
    plan["metadata"] = json!({ "tool_name": "ExitPlanMode", "status": "denied", "feedback": "Fewer lines, please", "message_id": 42 });
    let mut rule = tool("l4", "Bash", json!({ "command": "rm -r target" }), None);
    (rule["metadata"]["rule"], rule["metadata"]["expires_at"]) = (json!({ "tool": "Bash(rm *)", "decision": "ask" }), json!(ago(-30)));
    asking(s, vec![told, question("l2", "expired"), plan, rule]);
}

/// A picture and a file: what the host holds of them.
fn holds(s: &mut State) -> Vec<Attached> {
    let picture = r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200"><rect width="320" height="200" fill="#1d4ed8"/><circle cx="160" cy="100" r="60" fill="#fbbf24"/></svg>"##;
    let data = json!({ "name": "board.svg", "mime": "image/svg+xml", "data": base64::encode(picture.as_bytes()) });
    s.reads.put(STUDIO, "attachments.get", json!({ "id": "0af1", "name": "board.svg" }), data);
    let file = |id: &str, name: &str| Attached { id: id.into(), name: name.into(), path: format!("/data/attachments/{id}/{name}") };
    vec![file("0af1", "board.svg"), file("0af2", "server.log")]
}

fn skills(s: &mut State) {
    let one = |name: &str, about: &str| json!({ "name": name, "description": about });
    let all = json!({ "agent": "claude", "output_style": "default",
        "skills": [one("deploy", "Deploy and manage web apps on the home lab"), one("dataviz", "Charts, graphs and dashboards"), one("review", "")],
        "output_styles": [one("default", "Claude's own"), one("Terse", "Short sentences, no preamble")] });
    s.reads.put(STUDIO, "tasks.skills", json!({ "id": TASK }), all);
}

fn writing(s: &mut State, said: &str) {
    opened(s, |_| {});
    skills(s);
    s.composer.draft(&task_ref(TASK)).edit = TextEdit::new(said);
}

pub(super) fn commands(s: &mut State) {
    writing(s, "/");
}

pub(super) fn command(s: &mut State) {
    writing(s, "/plan the thread");
}

pub(super) fn named(s: &mut State) {
    writing(s, "Look at HE-165 and LAP, then @he");
}

/// Files with a message that is written, one that waits and one that was sent; and dictation to be had.
pub(super) fn files(s: &mut State) {
    let files = holds(s);
    let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    put(s, json!([{ "id": "legacy:1", "type": "user_message", "created_at": ago(30), "text": with_attachments("Make it look like this", &paths) }]), json!([]));
    change(s, TASK, |t| t.queued_message = Some(with_attachments("And read the log", &paths[1..])));
    s.reads.put(STUDIO, "speech.status", Value::Null, json!({ "unsupported": null, "models": [], "active": "base", "downloading": null, "failed": null }));
    let draft = s.composer.draft(&task_ref(TASK));
    draft.files.ready = files;
    draft.files.error = Some("video.mp4 is larger than 10 MB".into());
}

pub(super) fn picture(s: &mut State) {
    files(s);
    let shown = holds(s).remove(0);
    s.over = Some(Over::Picture(STUDIO.into(), shown));
}

pub(super) fn models(s: &mut State) {
    opened(s, |_| {});
    s.over = Some(Over::Model(task_ref(TASK)));
}

/// What an agent made, and what its words lead to, while it waits for a pull request.
pub(super) fn made(s: &mut State) {
    let kept = |id: u32, name: &str| format!("Kept at /data/attachments/{id:032x}/{name}. The user sees it.");
    let call = |id: &str, server: &str, name: &str, title: &str, answer: Value| {
        json!({ "id": id, "type": "tool_call", "kind": "mcp", "server": server, "name": name, "created_at": ago(5), "input": { "title": title, "prompt": "A sheepdog" },
                "status": if answer.is_null() { "running" } else { "completed" }, "result": if answer.is_null() { Value::Null } else { json!({ "content": answer }) } })
    };
    let words = "HE-165 has the diffs and `HE-160` the picks: see Work:RN-9, home:HE-178 and HE-999.\n\nThe plan is in [the document](http://127.0.0.1:7879/docs/work/d/plan), and <https://example.com/rune> has more.";
    put(
        s,
        json!([
            { "id": "legacy:1", "type": "user_message", "created_at": ago(30), "text": "Draw it" },
            call("i1", "images", "generate_image", "A sheepdog", kept(1, "dog.png").into()),
            call("p1", "huntaway", "html_render", "The board, drawn", kept(2, "board.html").into()),
            call("i2", "images", "edit_image", "A sheepdog at night", Value::Null),
            { "id": "legacy:9", "type": "assistant_message", "created_at": ago(3), "text": words },
        ]),
        json!([]),
    );
    let picture = holds(s);
    let answer = s.read(STUDIO, "attachments.get", json!({ "id": picture[0].id, "name": picture[0].name }), None);
    if let Some(data) = answer.value() {
        s.reads.put(STUDIO, "attachments.get", json!({ "id": format!("{:032x}", 1), "name": "dog.png" }), data.clone());
    }
    change(s, TASK, |t| {
        t.agent_wait = Some(model::AgentWait {
            reason: Some("CI on the pull request".into()),
            until: ago(-20),
            pull_request: Some(model::WaitPr { url: "https://github.com/dire-kiwi/huntaway/pull/156".into(), number: 156, ..model::WaitPr::default() }),
            ..model::AgentWait::default()
        });
    });
}

/// What is left to do before an assistant has a Google account; with it, once `connected`.
fn google(s: &mut State, connected: bool) {
    services(s);
    let status = json!({
        "connected": connected, "account": connected.then_some("sam@example.com"), "problem": (!connected).then_some("No account is signed in."), "warnings": [],
        "server": connected.then(|| json!({ "id": "google", "enabled": true, "on": true, "command": "uvx", "command_found": true })),
        "client_secret": { "path": "~/.google_workspace_mcp/client_secret.json", "exists": false, "private": false }, "credentials_dir": "", "accounts": [],
        "consent_command": "huntaway google-consent", "host": "studio", "consent_port": 8000, "verified": connected.then_some(true),
    });
    s.reads.put(STUDIO, "assistant.google", json!({ "profile_id": "work" }), status);
    s.over = Some(Over::Google(crate::google::Of { host: STUDIO.into(), profile: "work".into(), asked: Some((task_ref(TASK), "legacy:44".into())) }));
}

pub(super) fn google_missing(s: &mut State) {
    google(s, false);
}

pub(super) fn google_connected(s: &mut State) {
    google(s, true);
}

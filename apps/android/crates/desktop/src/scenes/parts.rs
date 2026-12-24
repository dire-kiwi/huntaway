//! The parts of a task beside its thread: its review, its workflows, what an assistant remembers, going back.

use serde_json::{Value, json};

use super::{STUDIO, State, ago, assistant, board, change, detailed, task_ref};
use crate::state::Over;
use crate::task::Tab;

const PATCH: &str = "diff --git a/src/route.rs b/src/route.rs\nindex 1..2 100644\n--- a/src/route.rs\n+++ b/src/route.rs\n@@ -1,3 +1,4 @@ fn main()\n fn main() {\n-    \
                     route(\"/\");\n+    let to = \"/\";\n+    route(to);\n }\ndiff --git a/notes.md b/notes.md\nnew file mode 100644\n--- /dev/null\n+++ b/notes.md\n@@ -0,0 \
                     +1 @@\n+# Notes\n";

pub(crate) fn turns() -> Value {
    let turn = |turn: i64, said: &str, more: Value| {
        let mut one = json!({
            "turn": turn, "n": turn * 2, "before_n": turn * 2 - 1, "message_id": turn * 10, "text": said, "at": ago(200 - turn * 20), "diff": true,
            "stats": { "files": 2, "additions": 14, "deletions": 3 }, "head": "aaaa1111bbbb", "before_head": "cccc2222dddd",
            "rewind": { "ok": true, "conversation": { "ok": true } },
        });
        one.as_object_mut().expect("an object").extend(more.as_object().expect("an object").clone());
        one
    };
    json!({ "available": true, "reason": "", "head": "eeee3333ffff", "turns": [
        turn(1, "Move the routes into a file of their own", json!({ "rewind": { "ok": true, "conversation": { "ok": true, "fresh": true } } })),
        turn(2, "Say why in the notes", json!({ "rewind": { "ok": true, "conversation": { "ok": false, "reason": "Codex can't go back to before a message" } } })),
        turn(3, "The review found issues", json!({ "auto": true, "review_round": 1 })),
        turn(4, "The review found issues again", json!({ "auto": true, "review_round": 2, "rewind": { "ok": false, "reason": "The checkpoint was cleaned up" } })),
    ] })
}

fn thread(s: &mut State, id: &str, title: &str, more: Value) {
    let mut one = super::task([STUDIO, id, "HE-6", "p-he"], "in_progress", 1, title, json!({ "kind": "review", "parent_id": "b-6" }));
    let mut all = serde_json::to_value(&one).expect("a task");
    all.as_object_mut().expect("an object").extend(more.as_object().expect("an object").clone());
    one = read!(all);
    std::sync::Arc::make_mut(&mut s.board).tasks.insert((STUDIO.to_owned(), id.to_owned()), std::sync::Arc::new(one));
}

/// Gives a task a thread with something in it.
fn said(s: &mut State, id: &str) {
    s.threads.insert(task_ref(id), std::sync::Arc::new(super::talk()));
}

/// A task that two reviewers read, one of whom found something, after two rounds of fixes.
pub(super) fn reviewed(s: &mut State) {
    detailed(s);
    change(s, "b-6", |t| {
        t.use_worktree = true;
        t.attention_reason = None;
        t.review = Some(read!(json!({
            "thread_id": "r-1", "state": "issues", "head": "eeee3333ffff", "fixes": 2, "updated_at": ago(4), "issues": ["`/old` isn't sent on any more, so **links in mail** break.", "The test for the root is gone."],
            "reviewers": [
                { "thread_id": "r-1", "label": "Claude", "state": "issues", "summary": "The routes are right, but one is lost.",
                  "issues": ["`/old` isn't sent on any more, so **links in mail** break.", "The test for the root is gone."] },
                { "thread_id": "r-2", "label": "Codex", "state": "passed", "summary": "It does what was asked." },
            ],
        })));
        t.summaries = vec![read!(json!({
            "thread_id": "s-1", "label": "Claude", "state": "done", "head": "aaaa1111bbbb", "updated_at": ago(9), "skills": ["explain-changes"],
            "text": "The routes are in a file of their own.\n\n- `route.rs` has them\n- `notes.md` says why",
        }))];
    });
    thread(s, "r-1", "Review", json!({ "session_id": "0f1e2d3c", "cost_usd": 0.42 }));
    thread(s, "r-2", "Review", json!({}));
    thread(s, "s-1", "Summary", json!({ "task_type": "summary", "session_id": "9a8b7c6d" }));
    s.reads.put(STUDIO, "checkpoints.turns", json!({ "task_id": "b-6" }), turns());
    s.reads.put(
        STUDIO,
        "checkpoints.turnDiff",
        json!({ "task_id": "b-6", "from": 5, "to": 6 }),
        json!({
            "patch": PATCH, "too_large": false, "stats": { "files": 2, "additions": 3, "deletions": 1 }, "excluded": ["pnpm-lock.yaml"],
        }),
    );
    s.task.tab = Some(Tab::Review);
}

pub(super) fn round(s: &mut State) {
    reviewed(s);
    s.task.toggle("round/6");
}

pub(super) fn summed(s: &mut State) {
    reviewed(s);
    s.task.tab = Some(Tab::Thread);
    s.task.toggle("summary/bar");
    said(s, "b-6");
}

pub(super) fn reviewer(s: &mut State) {
    reviewed(s);
    s.open_task(task_ref("r-1"));
    said(s, "r-1");
}

pub(super) fn summarizer(s: &mut State) {
    reviewed(s);
    s.open_task(task_ref("s-1"));
    said(s, "s-1");
}

/// The answer of `workflows.runsOfTask`.
pub(crate) fn runs() -> Value {
    let step = |id: &str, name: &str| json!({ "id": id, "kind": "agent", "name": name, "tab": "Security" });
    let graph = json!({ "nodes": [step("n-1", "Look for holes"), step("n-2", "Look for secrets")] });
    let nodes = json!({
        "n-1": { "state": "done", "port": "issues", "label": "Claude", "thread_id": "w-1", "text": "Two things to fix.",
                 "issues": ["The token is logged.", "The path isn't checked, so `..` gets out."] },
        "n-2": { "state": "running", "thread_id": "w-2" },
    });
    json!({
        "runs": [
            { "id": "run-2", "workflow_id": "f-1", "workflow_name": "Security", "source": "status", "state": "running", "graph": graph, "nodes": nodes, "created_at": ago(3) },
            { "id": "run-1", "workflow_id": "f-1", "workflow_name": "Security", "source": "manual", "state": "stopped", "detail": "Stopped by hand", "graph": graph,
              "nodes": { "n-1": { "state": "done", "port": "pass", "text": "Nothing found." } }, "created_at": ago(300) },
        ],
        "workflows": [{ "id": "f-1", "name": "Security", "enabled": true }, { "id": "f-2", "name": "Release notes", "enabled": false }],
    })
}

/// What the project's workflows did with a task.
pub(super) fn flows(s: &mut State) {
    detailed(s);
    s.reads.put(STUDIO, "workflows.runsOfTask", json!({ "task_id": "b-6" }), runs());
    s.task.tab = Some(Tab::Flow("Security".into()));
}

pub(super) fn context(s: &mut State) {
    board(s);
    change(s, "t-177", |t| {
        t.context = Some(read!(json!({ "tokens": 158_000, "max_tokens": 200_000, "compact_at": 180_000, "model": "claude-opus-5-6", "updated_at": ago(1) })));
    });
    s.open = Some(task_ref("t-177"));
    said(s, "t-177");
}

pub(super) fn context_open(s: &mut State) {
    context(s);
    s.over = Some(Over::Context(task_ref("t-177")));
}

pub(super) fn rewinds(s: &mut State) {
    reviewed(s);
    change(s, "b-6", |t| t.rewind = Some(read!(json!({ "turn": 2, "message_id": 20 }))));
    s.task.tab = Some(Tab::Thread);
    said(s, "b-6");
}

pub(super) fn rewind_which(s: &mut State) {
    rewinds(s);
    crate::rewind::open(s, &task_ref("b-6"), None);
    s.reads.put(STUDIO, "checkpoints.turns", json!({ "task_id": "b-6" }), turns());
}

pub(super) fn rewind_ask(s: &mut State) {
    rewinds(s);
    crate::rewind::open(s, &task_ref("b-6"), Some(10));
    s.reads.put(STUDIO, "checkpoints.turns", json!({ "task_id": "b-6" }), turns());
}

/// The answer of `assistant.memory`.
pub(crate) fn memories() -> Value {
    let file = |path: &str, kind: &str, chars: u64| json!({ "path": path, "kind": kind, "size": chars, "chars": chars, "modified": ago(60) });
    json!({
        "cap": 4000, "cap_bytes": 16_384, "today": "memory/2026-12-24.md", "history": true, "import_prompt": "Write down what you know about me, as Markdown.",
        "files": [file("USER.md", "user", 61), file("MEMORY.md", "memory", 5200), file("memory/2026-12-23.md", "log", 900),
                  file("memory/2026-12-01.md", "log", 1200), file("topics/printer.md", "other", 300)],
    })
}

/// What the assistant remembers.
pub(super) fn memory(s: &mut State) {
    assistant(s);
    let own = |more: Value| {
        let mut all = json!({ "profile_id": "work" });
        all.as_object_mut().expect("an object").extend(more.as_object().expect("an object").clone());
        all
    };
    s.reads.put(STUDIO, "assistant.memory", own(json!({})), memories());
    s.reads.put(
        STUDIO,
        "assistant.memoryFile",
        own(json!({ "path": "USER.md" })),
        json!({ "content": "# Who I work for\n\nThey like short answers and quiet mornings.\n" }),
    );
    s.reads.put(
        STUDIO,
        "assistant.memoryHistory",
        own(json!({ "path": "USER.md" })),
        json!({ "commits": [
        { "sha": "1234567890", "author": "You", "date": ago(60), "message": "Edit USER.md" },
        { "sha": "abcdef1234", "author": "Assistant", "date": ago(3000), "message": "Note what they like in the morning" },
    ] }),
    );
    let diff = "diff --git a/USER.md b/USER.md\n--- a/USER.md\n+++ b/USER.md\n@@ -1,3 +1,3 @@\n # Who I work for\n \n-They like short answers.\n+They like short answers and quiet mornings.\n";
    s.reads.put(STUDIO, "assistant.memoryDiff", own(json!({ "rev": "abcdef1234", "path": "USER.md" })), json!({ "diff": diff }));
    s.task.tab = Some(Tab::Memory);
    crate::memory::follow(s);
}

/// What the approval rules asked about.
pub(super) fn actions(s: &mut State) {
    assistant(s);
    let call = |id: &str, tool: &str, outcome: &str, by: Value| {
        json!({
            "id": id, "task_id": "t-a", "profile_id": "work", "tool_name": tool, "summary": "To: sam@example.com, Subject: The printer", "rule": "mcp__google__*",
            "decision": "ask", "outcome": outcome, "answered_by": by, "created_at": ago(5),
        })
    };
    s.reads.put(
        STUDIO,
        "approvalRules.log",
        json!({ "profile_id": "work" }),
        json!([
            call("1", "mcp__google__send_gmail_message", "pending", Value::Null),
            call("2", "mcp__google__create_event", "allowed", json!("user")),
            call("3", "mcp__google__bulk_delete", "blocked", Value::Null),
            call("4", "mcp__google__draft", "expired", Value::Null),
        ]),
    );
    s.task.tab = Some(Tab::Actions);
}

/// The New task dialog on Huntaway's board, with `text` written: of a set with Payments API when it has a title.
pub(super) fn new_task(s: &mut State, text: &str, set: Option<&str>) {
    board(s);
    let board = std::sync::Arc::make_mut(&mut s.board);
    for p in &mut board.projects {
        (p.is_git, p.has_commits, p.use_worktrees) = (true, true, true);
    }
    for p in &mut board.profiles {
        p.claude_config_ids = vec!["c-claude".into(), "c-codex".into()];
    }
    s.reads.put(STUDIO, "configs.models", json!({ "id": "c-codex" }), json!([{ "id": "gpt-6.2-sol", "label": "GPT-6.2 Sol", "efforts": ["low", "high"] }]));
    s.reads.put(STUDIO, "speech.status", json!(null), json!({ "active": "base" }));
    s.picked = Some(huntaway_client::logic::kanban::Scope::Project { host: STUDIO.into(), id: "p-he".into() });
    crate::new_task::begin(s, huntaway_client::model::Status::Todo);
    crate::new_task::fill(s, text, set.map(|title| ("p-api", title)));
}

//! What is learnt: the subjects, one of them, its guide and its editors; and a project's images.

use std::sync::Arc;

use huntaway_client::logic::learning::editors::File;
use rune::TextEdit;
use serde_json::{Value, json};

use super::{STUDIO, ago, board, task};
use crate::learn::{self, Whose, editor};
use crate::page::Page;
use crate::state::State;

const HE: &str = "p-he";
pub const SUBJECT: &str = "s-rune";
pub const THREAD: &str = "t-learn";
const DAY: i64 = 24 * 60;

pub fn gallery(s: &mut State) {
    board(s);
    let one = |id: &str, title: &str, task: Option<&str>, minutes: i64, attached: bool| {
        json!({
            "id": id, "name": format!("{id}.png"), "title": title, "prompt": format!("{title}, in flat colours on a plain ground"), "task_id": task,
            "attached": attached, "created_at": ago(minutes),
        })
    };
    let all = json!([
        one("i-dog", "A sheepdog", Some("t-177"), 4, true),
        one("i-night", "A sheepdog at night, with the whole of its flock behind it", Some("t-177"), 90, false),
        one("i-old", "The old mark", None, 3 * DAY, false),
    ]);
    s.reads.put(STUDIO, "images.list", json!({ "project_id": HE }), all);
    s.visit(Page::Gallery { host: STUDIO.into(), id: HE.into() });
}

fn subject(id: &str, project: Option<&str>, name: &str, status: &str, levels: [u8; 3], more: Value) -> Value {
    let [new, shaky, solid] = levels;
    let mut made = json!({
        "id": id, "profile_id": "work", "project_id": project, "name": name, "scope": "", "guide": null, "guide_at": null, "task_id": null, "status": status,
        "summary": null, "build_model": null, "levels": { "new": new, "shaky": shaky, "solid": solid }, "last_asked_at": null, "created_at": ago(9 * DAY),
    });
    for (name, value) in more.as_object().into_iter().flatten() {
        made[name] = value.clone();
    }
    made
}

/// The one whose thread is on the board.
fn rune() -> Value {
    let more = json!({
        "scope": "I want to read and write views, and to know why one is drawn again. Not how the renderer works.",
        "guide": "rune-notes", "guide_at": ago(DAY), "task_id": THREAD, "last_asked_at": ago(20), "build_model": "opus",
        "summary": "You can say when a view runs again. **Next**: what `cx.layout` costs.",
    });
    subject(SUBJECT, Some(HE), "Rune: how a view is drawn", "learning", [2, 1, 3], more)
}

/// The board of someone who learns.
pub fn learns(s: &mut State) {
    board(s);
    let own = Arc::make_mut(&mut s.board);
    for host in own.hosts.iter_mut().filter(|h| h.id == STUDIO) {
        host.settings.experiments = vec!["learning".into()];
    }
    let t = task(
        [STUDIO, THREAD, "HE-190", HE],
        "needs_attention",
        20,
        "Rune: how a view is drawn",
        json!({ "task_type": "learning", "learning_subject_id": SUBJECT, "use_worktree": false }),
    );
    own.tasks.insert((t.host_id.clone(), t.id.clone()), Arc::new(t));
    let language = json!({
        "scope": "Charts, ports and what a step does. Not the viewer.", "last_asked_at": ago(12 * DAY), "guide_at": ago(12 * DAY),
    });
    let all = json!([
        rune(),
        subject("s-lang", Some(HE), "Roadbook: the language", "known", [0, 0, 8], language),
        subject("s-pump", None, "Rocket engines: the turbopump", "paused", [4, 0, 0], json!({ "scope": "Why engines use different cycles" })),
    ]);
    s.reads.put(STUDIO, "learning.subjects", json!({ "profile_id": "work" }), all.clone());
    s.reads.put(STUDIO, "learning.subjects", json!({ "project_id": HE }), json!([all[0], all[1]]));
    s.reads.put(STUDIO, "learning.subject", json!({ "id": SUBJECT }), detail(&rune()));
}

fn detail(of: &Value) -> Value {
    let objective = |id: &str, number: u8, said: &str, level: &str, more: Value| {
        let mut made = json!({
            "id": id, "subject_id": SUBJECT, "number": number, "text": said, "core": true, "refs": [], "retired": false, "level": level, "counting": [],
            "needs": { "answers": 1, "other_than": ["read"], "applied": true },
        });
        for (name, value) in more.as_object().into_iter().flatten() {
            made[name] = value.clone();
        }
        made
    };
    let question = |id: &str, number: u8, kind: &str, objectives: Value, prompt: &str, more: Value| {
        let mut made = json!({
            "id": id, "subject_id": SUBJECT, "number": number, "kind": kind, "objectives": objectives, "final": false, "prompt": prompt, "options": null,
            "starter": null, "language": null, "expected": null, "asked_at": ago(40), "answer": null, "mark": null, "hinted": false, "feedback": null,
        });
        for (name, value) in more.as_object().into_iter().flatten() {
            made[name] = value.clone();
        }
        made
    };
    json!({
        "subject": of,
        "objectives": [
            objective("o-1", 1, "Say when a view runs again", "solid", json!({ "needs": null, "counting": ["q-1"], "refs": ["apps/android/crates/desktop/src/shell.rs", "https://rune.dev/views"] })),
            objective("o-2", 2, "Say what a key is for, and what goes wrong without one", "shaky", json!({ "counting": ["q-2"] })),
            objective("o-3", 3, "Choose between a memo and a scoped read", "new", json!({ "core": false })),
            objective("o-4", 4, "Say how text is shaped", "new", json!({ "retired": true })),
        ],
        "questions": [
            question("q-1", 1, "explain", json!(["o-1"]), "When does `shell::view` run again?", json!({
                "answer": "When something changed the state.", "mark": "correct", "hinted": true, "feedback": "Right: a handler that changed nothing doesn't have it run.",
                "expected": "After a handler or a poll that changed the state.",
            })),
            question("q-2", 2, "write", json!(["o-2"]), "Give each line a key of its own.", json!({
                "answer": "col().children(all.iter().map(line))", "mark": "wrong", "language": "rust", "expected": "col().children(all.iter().map(|l| line(l).key(l.id)))",
            })),
            question("q-3", 3, "read", json!(["o-1", "o-2"]), "Find where the sidebar's key is given.", json!({ "answer": "I don't know", "mark": "unanswered" })),
            question("q-4", 4, "fix", json!([]), "Fix the list so that it keeps its place.", json!({ "final": true, "starter": "col()" })),
        ],
    })
}

pub fn list(s: &mut State) {
    learns(s);
    s.visit(Page::Learn(Whose::Profile("Work".into())));
}

/// Of a profile that has no Learning on one of its hosts, and none on the other.
pub fn none(s: &mut State) {
    learns(s);
    s.reads.put(STUDIO, "learning.subjects", json!({ "profile_id": "work" }), json!([]));
    s.visit(Page::Learn(Whose::Profile("Work".into())));
}

pub fn new(s: &mut State) {
    list(s);
    learn::new_written(s, "Rune: how a list is drawn", "Virtual rows, and what makes one jump. Not grids.");
}

fn whose() -> Whose {
    Whose::Project { host: STUDIO.into(), id: HE.into() }
}

/// A subject's own page, over its thread, with some of its objectives open.
pub fn thread(s: &mut State) {
    learns(s);
    s.visit(Page::Subject { whose: whose(), host: STUDIO.into(), id: SUBJECT.into(), guide: None });
    crate::page::follow(s);
    for id in ["o-1", "o-2"] {
        s.learn.unfold(&format!("objective/{id}"));
    }
}

/// What is kept of one whose thread was deleted.
pub fn gone(s: &mut State) {
    thread(s);
    s.shut_task();
    Arc::make_mut(&mut s.board).tasks.retain(|(_, id), _| id != THREAD);
    let mut of = rune();
    of["task_id"] = Value::Null;
    s.reads.put(STUDIO, "learning.subject", json!({ "id": SUBJECT }), detail(&of));
}

const PAGE: &str = "# When a view runs

A view is a function of the state. It runs again **after a handler that changed it**, and not before; see [the notes][notes].

- a handler that changed nothing leaves it alone
- a poll that says so runs it too

```editor repo:src/shell.rs lines=3-4 title=\"The window's view\"
```

Then try it yourself:

```editor work:keys.rs height=5
```

```editor nowhere.rs
```

```mermaid
graph LR
  handler --> state --> view
```

> What would run twice?

```answer
Nothing: a frame draws **one** state.
```

[notes]: https://rune.dev/views
";

const SHELL: &str = "use rune::El;\n\npub fn view(s: &State, cx: &mut Cx<State>) -> El {\n    let (width, height) = cx.window_size();\n    row().child(sidebar(s)).child(board(s, width))\n}\n";
const KEYS: &str = "fn lines(all: &[Line]) -> El {\n    // Give each a key.\n    col().children(all.iter().map(line))\n}\n";

pub fn guide(s: &mut State) {
    learns(s);
    let page = |path: &str, title: &str, content: &str| json!({ "path": path, "title": title, "content": content, "updated_at": ago(DAY) });
    let said = |by: &str, said: &str, minutes: i64| json!({ "by": by, "text": said, "at": ago(minutes) });
    let comment = |id: &str, number: u8, page: &str, quote: &str, anchor: Value, messages: Value, resolved: bool| json!({ "id": id, "number": number, "page": page, "quote": quote, "anchor": anchor, "messages": messages, "resolved": resolved });
    let file = json!({ "file": { "root": "repo", "path": "src/shell.rs" }, "start": 4, "end": 4 });
    s.reads.put(
        STUDIO,
        "learning.guide",
        json!({ "id": SUBJECT }),
        json!({
            "pages": [page("views", "When a view runs", PAGE), page("keys", "What a key is for", "# Keys\n\nOf their own."), page("memo", "Memos, and reads that are scoped to what a part of a view needs", "# Memos")],
            "comments": [
                comment("c-1", 1, "views", "a handler that changed it", json!({ "before": "It runs again after " }), json!([said("user", "Does a poll count?", 60), said("agent", "It does, when it answers `true`.", 58)]), false),
                comment("c-2", 2, "views", "cx.window_size()", file, json!([said("user", "Why isn't this read from the state?", 2)]), false),
                comment("c-3", 3, "views", "A view is a function", json!({}), json!([said("user", "What is a view?", 90), said("agent", "A function.", 88)]), true),
                comment("c-4", 4, "views", "Something that was rewritten", json!({}), json!([said("user", "Where did this go?", 90), said("agent", "To the next page.", 88)]), false),
                comment("c-5", 5, "keys", "", json!({}), json!([said("user", "Must they be unique?", 1)]), false),
            ],
        }),
    );
    s.visit(Page::Subject { whose: whose(), host: STUDIO.into(), id: SUBJECT.into(), guide: Some("views".into()) });
    crate::page::follow(s);
    let mut file = |root: &str, path: &str, content: &str, edited: bool| {
        let uri = format!("file:///{root}/{path}");
        let of = File { root: root.into(), path: path.into(), content: content.into(), edited, language: Some("rust".into()), uri };
        editor::put(s, (STUDIO, SUBJECT), "views", of);
    };
    file("repo", "src/shell.rs", SHELL, false);
    file("work", "keys.rs", KEYS, true);
}

/// Something of it is asked about.
pub fn asks(s: &mut State) {
    guide(s);
    s.learn.guide.written(Some(2), "a poll that says so", TextEdit::new("Which one, with several?"));
}

pub fn no_guide(s: &mut State) {
    learns(s);
    s.reads.put(STUDIO, "learning.guide", json!({ "id": SUBJECT }), json!({ "pages": [], "comments": [] }));
    s.visit(Page::Subject { whose: whose(), host: STUDIO.into(), id: SUBJECT.into(), guide: Some(String::new()) });
    crate::page::follow(s);
}

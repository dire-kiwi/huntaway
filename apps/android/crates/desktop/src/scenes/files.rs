//! A task's changes, with comments on them, and the files of its worktree.

use std::fmt::Write;

use huntaway_client::logic::files::Looked;
use rune_kit::diff::{LineRange, LineRef, Side};
use serde_json::{Value, json};

use super::{NOW, STUDIO, TASK, badges, change, opened, task_ref};
use crate::state::State;
use crate::task::Tab;
use crate::{changes, code, compare};

pub(crate) const PATCH: &str = r#"diff --git a/apps/desktop/src/board.rs b/apps/desktop/src/board.rs
index 1f2e3d4..5a6b7c8 100644
--- a/apps/desktop/src/board.rs
+++ b/apps/desktop/src/board.rs
@@ -10,9 +10,10 @@ use crate::state::State;
 /// The columns of the board, in the order they are shown.
 pub fn columns(s: &State, width: f32) -> Vec<Column> {
     let shown = Status::ALL.iter().filter(|c| s.prefs.shows(**c));
-    let each = 240.0;
+    let each = (width / shown.clone().count() as f32).max(COLUMN);
     shown
-        .map(|status| Column { status: *status, width: each })
+        .map(|status| Column { status: *status, width: each, folded: false })
         .collect()
 }
 
+const COLUMN: f32 = 240.0;
@@ -88,4 +89,3 @@ fn card(s: &State, task: &Task) -> El {
     let shape = col().w_full().padding(10.0).radius(8.0);
-    let shape = shape.fill(theme::panel2()).border(1.0, theme::line());
     shape.child(title(task))
 }
diff --git a/apps/desktop/src/cards/title.rs b/apps/desktop/src/cards/title.rs
new file mode 100644
index 0000000..7a8b9c0
--- /dev/null
+++ b/apps/desktop/src/cards/title.rs
@@ -0,0 +1,3 @@
+pub fn title(task: &Task) -> El {
+    text(task.title.clone()).wrap()
+}
diff --git a/docs/board.md b/docs/board.md
deleted file mode 100644
index 3a4b5c6..0000000
--- a/docs/board.md
+++ /dev/null
@@ -1,2 +0,0 @@
-# The board
-It has columns.
"#;

pub(crate) const BOARD: &str = r#"//! The board: a column for each status.

use rune::{El, col, text};

use crate::state::State;

const COLUMN: f32 = 240.0;

/// One of them, and how wide it is.
pub struct Column {
    pub status: Status,
    pub width: f32,
    pub folded: bool,
}

/// The columns of the board, in the order they are shown.
pub fn columns(s: &State, width: f32) -> Vec<Column> {
    let shown = Status::ALL.iter().filter(|c| s.prefs.shows(**c));
    let each = (width / shown.clone().count() as f32).max(COLUMN);
    shown
        .map(|status| Column { status: *status, width: each, folded: false })
        .collect()
}

pub fn view(s: &State, width: f32) -> El {
    let all = columns(s, width).into_iter().map(|c| column(s, &c));
    row().children(all)
}
"#;

const README: &str = "# Huntaway on a desktop\n\nThe board as **one native app**.\n\n- `src/board.rs` has the columns\n- `src/thread.rs` a task's thread\n\n```sh\ncargo run -p huntaway-desktop\n```\n";
pub(crate) const FILE: &str = "apps/desktop/src/board.rs";

fn put(s: &State, method: &'static str, more: Value, answer: Value) {
    let mut payload = json!({ "id": TASK });
    if let (Some(to), Value::Object(more)) = (payload.as_object_mut(), more) {
        to.extend(more);
    }
    s.reads.put(STUDIO, method, payload, answer);
}

/// What the host says of the task's branch and files.
fn there(s: &State) {
    let answer = json!({
        "available": true, "base": "main", "merge_base": "64a7712f0e9d8c7b", "patch": PATCH, "untracked": ["apps/desktop/src/cards/huge.json"],
        "commits": "5a6b7c8 Columns as wide as the window\n1f2e3d4 A card's title in a file of its own\n",
    });
    put(s, "git.taskDiff", json!({}), answer);
    let marks = json!([
        { "path": FILE, "x": "M", "y": " " }, { "path": "apps/desktop/src/cards/title.rs", "x": "A", "y": " " }, { "path": "apps/desktop/src/cards/huge.json", "x": "?", "y": "?" },
    ]);
    put(s, "git.status", json!({}), json!({ "files": marks }));
    let files =
        ["Cargo.toml", "README.md", FILE, "apps/desktop/src/cards/huge.json", "apps/desktop/src/cards/title.rs", "apps/desktop/src/state.rs", "docs/plan.md"];
    put(s, "git.files", json!({}), json!({ "available": true, "folder": null, "files": files, "truncated": false }));
    let read = |path: &str, text: &str| put(s, "git.readFile", json!({ "path": path }), json!({ "path": path, "size": text.len(), "text": text }));
    read("README.md", README);
    read(FILE, BOARD);
    let mut long = String::new();
    for i in 0..5000 {
        let _written = writeln!(long, "line {i}{}", if i % 100 == 0 { " and on".repeat(40) } else { String::new() });
    }
    read("docs/plan.md", &long);
    put(s, "git.readFile", json!({ "path": "apps/desktop/src/cards/huge.json" }), json!({ "path": "huge.json", "size": 9_437_184, "too_large": true }));
    let hit =
        |path: &str, line: usize, text: &str, definition: bool| json!({ "path": path, "line": line, "column": 1, "text": text, "definition": definition });
    let hits = json!([
        hit(FILE, 17, "pub fn columns(s: &State, width: f32) -> Vec<Column> {", true),
        hit(FILE, 26, "    let all = columns(s, width).into_iter().map(|c| column(s, &c));", false),
        hit("apps/desktop/src/state.rs", 88, "        self.widths = crate::board::columns(self, room).len();", false),
    ]);
    put(s, "git.symbol", json!({ "name": "columns", "path": FILE }), json!({ "name": "columns", "hits": hits, "truncated": false }));
}

fn at(s: &mut State, tab: Tab) {
    opened(s, |_| {});
    there(s);
    s.task.tab = Some(tab);
    follow(s);
}

/// What the app does while it runs: a scene has no board that it syncs with.
fn follow(s: &mut State) {
    changes::follow(s, NOW);
    code::follow(s);
    compare::follow(s, NOW);
}

pub(super) fn changed(s: &mut State) {
    at(s, Tab::Changes);
}

pub(super) fn split(s: &mut State) {
    s.prefs.split = true;
    at(s, Tab::Changes);
}

/// A comment on two lines and another that is being written.
pub(super) fn commented(s: &mut State) {
    at(s, Tab::Changes);
    let t = task_ref(TASK);
    let range = |side: Side, from: u32, to: u32| LineRange { file: 0, start: LineRef::new(side, from), end: LineRef::new(side, to) };
    for (range, note, added) in [
        (range(Side::New, 13, 13), "Does this hold when no column is shown? The count is 0 then.", true),
        (range(Side::Old, 89, 89), "Why without a border now?", false),
    ] {
        let Some(on) = changes::lines(s, range) else { continue };
        changes::comment(s, &t, |r| {
            let id = r.open(on);
            r.write(&id, note);
            if added {
                r.add(&id);
            }
        });
    }
}

pub(super) fn listed(s: &mut State) {
    commented(s);
    s.changes.reviewed = true;
}

pub(super) fn sends_comments(s: &mut State) {
    commented(s);
    s.task.tab = Some(Tab::Thread);
}

pub(super) fn readme(s: &mut State) {
    at(s, Tab::Code);
}

/// `FILE` at a line, read through what `change` makes of the reader.
fn reads(s: &mut State, line: Option<usize>, change: impl FnOnce(&mut huntaway_client::logic::files::Reader)) {
    at(s, Tab::Code);
    code::read_at(s, FILE, line, change);
    follow(s);
}

pub(super) fn file(s: &mut State) {
    reads(s, Some(17), |r| r.outline = true);
}

pub(super) fn symbol(s: &mut State) {
    reads(s, Some(17), |r| r.symbol = Some(Looked { name: "columns".into(), from: FILE.into() }));
}

/// Two tasks from one prompt, one of them with work to lose.
pub(crate) fn compared(s: &mut State) {
    badges(s);
    let review = json!({
        "state": "issues", "summary": "Close, but one case is missed.", "issues": ["With no column shown the width is infinite: `count()` is 0."],
        "thread_ids": ["r-1"], "thread_id": "r-1", "started_at": super::ago(9),
    });
    change(s, "b-11", |t| (t.status, t.cost_usd) = (huntaway_client::model::Status::InReview, 1.42));
    change(s, "b-12", |t| {
        (t.status, t.cost_usd, t.running) = (huntaway_client::model::Status::InProgress, 0.31, true);
        t.pr_url = Some("https://github.com/someone/huntaway/pull/12".into());
        t.worktree_path = Some("/work/12".into());
    });
    let mut review = Some(review);
    change(s, "b-11", |t| t.review = review.take().map(|r| serde_json::from_value(r).expect("a review")));
    let small = PATCH.split("diff --git a/apps/desktop/src/cards").next().unwrap_or_default();
    let diff = |id: &str, patch: &str, commits: &str| {
        let answer = json!({ "available": true, "base": "main", "merge_base": "64a7712f0e9d8c7b", "patch": patch, "commits": commits, "untracked": [] });
        s.reads.put(STUDIO, "git.taskDiff", json!({ "id": id }), answer);
    };
    diff("b-11", PATCH, "5a6b7c8 Columns as wide as the window\n1f2e3d4 A card's title in a file of its own\n");
    diff("b-12", small, "9c8b7a6 Columns that fit\n");
    let facts = json!([
        { "id": "b-11", "run_secs": 754.0, "runs": 2, "branch": "ia/he-11" },
        { "id": "b-12", "run_secs": 95.5, "runs": 1, "working": true, "uncommitted": [" M src/board.rs", "?? notes.md"], "uncommitted_count": 2, "branch": "ia/he-12", "pushed": "origin" },
    ]);
    s.reads.put(STUDIO, "tasks.fanout", json!({ "id": "b-11" }), facts);
    compare::open(s, task_ref("b-11"));
    follow(s);
}

pub(super) fn compared_alone(s: &mut State) {
    s.prefs.alone = true;
    compared(s);
}

pub(super) fn picking(s: &mut State) {
    compared(s);
    compare::ask(s, "b-11", None);
}

pub(super) fn picked(s: &mut State) {
    compared(s);
    let done = json!({
        "id": "b-12", "key": "HE-12", "completed": true, "worktree": "kept", "branch": "kept", "pushed_branch": "none", "pr": "kept",
        "notes": ["Its worktree has uncommitted changes, so it is kept."],
    });
    compare::ask(s, "b-11", Some(vec![serde_json::from_value(done).expect("an outcome")]));
}

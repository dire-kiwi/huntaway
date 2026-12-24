//! A task's changes and the comments on them, and the files of its worktree.

use rune::TextEdit;

use super::*;
use crate::scenes::files::{BOARD, FILE, PATCH};
use crate::task::Tab;
use crate::tree;

fn t() -> TaskRef {
    task_ref(TASK)
}

fn there(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| !e.exiting && e.key.as_deref() == Some(key))
}

fn comments(rt: &Runtime<State>) -> Vec<(String, String)> {
    let all = rt.state.comments.get(&t()).map(|r| r.comments.clone()).unwrap_or_default();
    all.into_iter().map(|c| (c.on.range(), c.note)).collect()
}

fn line_of(rt: &Runtime<State>) -> Option<usize> {
    rt.state.code.reader(&t())?.at.as_ref()?.line
}

fn press_at(rt: &mut Runtime<State>, x: f32, y: f32) {
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn focused(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| e.focused && e.key.as_deref() == Some(key))
}

#[test]
fn the_changes_are_read_one_file_at_a_time_or_all_of_them() {
    let mut rt = app("changes");
    assert!(shows(&rt, "4 files changed against main") && shows(&rt, "Columns as wide as the window"));
    typed(&mut rt, "j");
    assert!(shows(&rt, "A new file. Its contents aren't in the diff"), "the first of the tree is one the diff hasn't");
    typed(&mut rt, "j");
    assert!(shows(&rt, "apps/desktop/src/cards/title.rs") && !shows(&rt, "It has columns."));
    typed(&mut rt, "k");
    assert!(shows(&rt, "Its contents aren't in the diff"));
    escape(&mut rt);
    assert!(shows(&rt, "4 files changed") && shows(&rt, "It has columns."), "all of them again");
    click(&mut rt, "changes/docs/board.md");
    assert!(shows(&rt, "It has columns.") && !shows(&rt, "4 files changed"));
    typed(&mut rt, "|");
    assert!(rt.state.prefs.split);
    click(&mut rt, "layout/unified");
    assert!(!rt.state.prefs.split);
    escape(&mut rt);
    escape(&mut rt);
    assert_eq!(rt.state.open, None, "Escape is then the task's again");
}

#[test]
fn a_file_is_found_by_the_letters_of_its_name() {
    let mut rt = app("changes");
    typed(&mut rt, "t");
    assert!(focused(&rt, &tree::Of::Changes.field()));
    write(&mut rt, "title");
    assert!(there(&rt, "changes/found/0") && !there(&rt, "changes/docs/board.md"));
    press(&mut rt, Key::Enter, Mods::NONE);
    assert!(shows(&rt, "All changes") && shows(&rt, "Added") && !there(&rt, "changes/found/0"));
    typed(&mut rt, "t");
    write(&mut rt, "nothing like it");
    assert!(shows(&rt, "No file matches."));
    escape(&mut rt);
    assert!(there(&rt, "changes/docs/board.md") && rt.state.open.is_some());
}

#[test]
fn folders_fold_and_say_that_something_in_them_changed() {
    let mut rt = app("changes");
    click(&mut rt, "changes/apps/desktop/src/cards");
    assert!(!there(&rt, "changes/apps/desktop/src/cards/title.rs") && there(&rt, "changes/apps/desktop/src/board.rs"));
    let says = shown(&rt).into_iter().any(|e| e.accessible_name.as_deref() == Some("apps/desktop/src/cards (has changes)"));
    assert!(says);
    click(&mut rt, "changes/apps/desktop/src/cards");
    assert!(there(&rt, "changes/apps/desktop/src/cards/title.rs"));
}

#[test]
fn a_comment_is_written_changed_and_sent() {
    let mut rt = app("changes-comments");
    let calls = answering(&mut rt, |method| {
        Ok(match method {
            "git.taskDiff" => json!({ "available": true, "base": "main", "patch": PATCH, "untracked": [] }),
            _ => Value::Null,
        })
    });
    settle(&mut rt);
    assert_eq!(comments(&rt).len(), 1, "one is still being written");
    let draft = |rt: &Runtime<State>| rt.state.comments[&t()].drafts[0].id.clone();
    let id = draft(&rt);
    click(&mut rt, &format!("comment/{id}/note"));
    let end = Mods { cmd: true, ctrl: true, ..Mods::NONE };
    press(&mut rt, Key::End, end);
    write(&mut rt, " It had one.");
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(comments(&rt)[1], ("removed line 89".into(), "Why without a border now? It had one.".into()));
    assert!(shows(&rt, "2 comments for the agent") && shows(&rt, "2 comments on the diff, sent with this message"));

    let first = rt.state.comments[&t()].comments[0].id.clone();
    click(&mut rt, &format!("comment/{first}/edit"));
    let id = draft(&rt);
    click(&mut rt, &format!("comment/{id}/cancel"));
    assert!(rt.state.comments[&t()].drafts.is_empty() && comments(&rt).len() == 2, "leaving it changes nothing");

    click(&mut rt, "review/send");
    let sent = called(&calls, "tasks.send");
    let text = sent[0]["text"].as_str().unwrap();
    assert!(text.contains("Does this hold when no column is shown?") && text.contains("It had one.") && text.contains(FILE), "{text}");
    assert!(comments(&rt).is_empty() && !there(&rt, "review/send"));
}

#[test]
fn comments_that_could_not_be_sent_stay() {
    let mut rt = app("changes-comments");
    let _calls = answering(&mut rt, |method| if method == "tasks.send" { Err(refused("The host is away")) } else { Ok(Value::Null) });
    settle(&mut rt);
    click(&mut rt, "review/send");
    assert!(shows(&rt, "Couldn't send the comments: The host is away") && comments(&rt).len() == 1);
}

#[test]
fn comments_go_with_the_message_and_a_draft_waits() {
    let mut rt = app("changes-composer");
    let calls = agreeing(&mut rt);
    click(&mut rt, &composer::owner(&t()));
    write(&mut rt, "Two things:");
    press(&mut rt, Key::Enter, Mods::NONE);
    let sent = called(&calls, "tasks.send");
    let text = sent[0]["text"].as_str().unwrap();
    assert!(text.starts_with("Two things:\n\n") && text.contains("Does this hold") && !text.contains("Why without"), "{text}");
    assert!(comments(&rt).is_empty() && rt.state.comments[&t()].drafts.len() == 1, "the one being written stays");
}

#[test]
fn all_the_comments_are_thrown_away_only_when_asked() {
    let mut rt = app("changes-comments");
    click(&mut rt, "review/discard");
    escape(&mut rt);
    assert_eq!(comments(&rt).len(), 1);
    click(&mut rt, "review/discard");
    click(&mut rt, "ask/go");
    assert!(!rt.state.comments.contains_key(&t()) && !there(&rt, "review/send"));
}

#[test]
fn the_comments_that_are_listed_lead_to_their_lines() {
    let mut rt = app("changes-review");
    let id = rt.state.comments[&t()].comments[0].id.clone();
    click(&mut rt, &format!("review/{id}"));
    assert!(shows(&rt, "All changes") && !shows(&rt, "It has columns."), "the comment's file");
    click(&mut rt, &format!("review/{id}/delete"));
    assert!(comments(&rt).is_empty() && shows(&rt, "No comments added yet"));
}

#[test]
fn a_comment_begins_on_the_picked_lines() {
    let mut rt = app("changes");
    typed(&mut rt, "n");
    assert!(shows(&rt, "Pick lines by their numbers first"));
    let line = shown(&rt).into_iter().find(|e| e.text.as_deref().is_some_and(|t| t.contains("let each = 240.0"))).unwrap().rect;
    press_at(&mut rt, line[0] + 4.0, line[1] + 4.0);
    press(&mut rt, Key::Down, Mods::NONE);
    press(&mut rt, Key::Enter, Mods::NONE);
    let drafts = rt.state.comments.get(&t()).map(|r| r.drafts.clone()).unwrap_or_default();
    assert_eq!(drafts.len(), 1);
    assert!(focused(&rt, &format!("comment/{}/note", drafts[0].id)));
    escape(&mut rt);
    assert!(!rt.state.comments.contains_key(&t()), "an empty one isn't kept");
}

#[test]
fn a_changed_file_opens_in_the_code_tab_at_its_first_change() {
    let mut rt = app("changes");
    click(&mut rt, "changes/code/0");
    assert_eq!(rt.state.task.tab, Some(Tab::Code));
    assert!(shows(&rt, "//! The board: a column for each status.") && there(&rt, "code/line/13"));
}

#[test]
fn a_folder_opens_with_its_own_words() {
    let mut rt = app("code");
    assert!(shows(&rt, "Huntaway on a desktop") && !there(&rt, "code/line/1"), "it is drawn");
    click(&mut rt, "code/as/Code");
    assert!(shows(&rt, "# Huntaway on a desktop") && there(&rt, "code/line/1"));
    click(&mut rt, "code/as/Preview");
    assert!(!there(&rt, "code/line/1"));
}

#[test]
fn files_are_read_and_left_again() {
    let mut rt = app("code");
    click(&mut rt, "code/apps/desktop/src");
    click(&mut rt, &format!("code/{FILE}"));
    let count = BOARD.lines().count();
    assert!(shows(&rt, &format!("{count} lines · ")) && shows(&rt, "const COLUMN: f32 = 240.0;"));
    click(&mut rt, "code/number/7");
    assert!(shown(&rt).iter().any(|e| e.key.as_deref() == Some("code/line/7")));
    press(&mut rt, Key::Left, Mods { alt: true, ..Mods::NONE });
    assert!(shows(&rt, "10 lines · "), "the README again");
    click(&mut rt, "code/docs");
    click(&mut rt, "code/docs/plan.md");
    click(&mut rt, "code/as/Code");
    assert!(shows(&rt, "5,000 lines · ") && !there(&rt, "code/line/4000"), "only the lines in sight are made");
    click(&mut rt, "code/crumb/docs");
    assert!(there(&rt, "code/docs/plan.md"));
}

#[test]
fn a_file_that_cannot_be_shown_says_why() {
    let mut rt = app("code");
    click(&mut rt, "code/apps/desktop/src");
    click(&mut rt, "code/apps/desktop/src/cards");
    click(&mut rt, "code/apps/desktop/src/cards/huge.json");
    assert!(shows(&rt, "Too large to show here (9.0 MB)."));
}

#[test]
fn the_names_of_a_file_lead_to_their_lines() {
    let mut rt = app("code-file");
    click(&mut rt, "code/filter");
    write(&mut rt, "vie");
    assert!(there(&rt, "code/symbol/25") && !there(&rt, "code/symbol/17"));
    click(&mut rt, "code/symbol/25");
    assert_eq!(line_of(&rt), Some(25));
    escape(&mut rt);
    assert!(!there(&rt, "code/symbol/25") && rt.state.open.is_some(), "Escape closes the panel first");
}

#[test]
fn a_name_is_looked_up_where_it_is_clicked() {
    let mut rt = app("code-file");
    let line = shown(&rt).into_iter().find(|e| e.key.as_deref() == Some("code/text/17")).unwrap().rect;
    let one = rune::text::measure("0", &[], crate::changes::CODE, None).0;
    // `columns` is what follows "pub fn ".
    let (x, y) = (line[0] + 9.5 * one, line[1] + line[3] / 2.0);
    press_at(&mut rt, x, y);
    assert!(shows(&rt, "Definitions") && shows(&rt, "Found by searching for the name as a word"), "{:?}", rt.state.code.reader(&t()).map(|r| &r.symbol));
    click(&mut rt, "code/hit/apps/desktop/src/board.rs/26");
    assert_eq!(line_of(&rt), Some(26));
    assert!(shows(&rt, "Definitions"), "the list stays to go on from");
    escape(&mut rt);
    assert!(!shows(&rt, "Definitions"));
}

#[test]
fn the_files_git_ignores_are_asked_for_with_the_open_folders() {
    let mut rt = app("code");
    click(&mut rt, "code/apps/desktop/src");
    let calls = agreeing(&mut rt);
    click(&mut rt, "code/ignored");
    let asked = called(&calls, "git.files");
    assert_eq!(asked.last(), Some(&json!({ "id": TASK, "ignored": true, "open": ["apps/desktop/src"] })));
    assert!(there(&rt, "code/README.md"), "the tree that was there stays meanwhile");
}

#[test]
fn what_was_written_outlives_the_board_it_was_written_for() {
    let mut rt = app("changes-comments");
    rt.state.composer.draft(&t()).edit = TextEdit::new("half a thought");
    rt.state.leave_board();
    settle(&mut rt);
    assert_eq!((rt.state.composer.text(&t()), comments(&rt).len()), ("half a thought", 1));
}

#[test]
fn a_thread_without_a_repository_has_neither_tab() {
    let mut rt = app("assistant");
    assert!(!there(&rt, "task/tab/changes") && !there(&rt, "task/tab/code"));
    rt.state.open_task(t());
    settle(&mut rt);
    assert!(there(&rt, "task/tab/changes") && there(&rt, "task/tab/code"));
}

/// What the scene's hosts say of the compared tasks, but for `method`, which `with` answers.
fn comparing(scene: &str, method: &'static str, with: impl Fn() -> Result<Value, CallError> + Send + Sync + 'static) -> (Runtime<State>, Calls) {
    let mut rt = app(scene);
    let calls = answering(&mut rt, move |called| match called {
        _ if called == method => with(),
        "git.taskDiff" => Ok(json!({ "available": true, "base": "main", "patch": PATCH, "untracked": [] })),
        "tasks.fanout" => {
            Ok(json!([{ "id": "b-11", "runs": 1 }, { "id": "b-12", "runs": 1, "branch": "ia/he-12", "uncommitted": [" M a.rs"], "uncommitted_count": 1 }]))
        }
        _ => Ok(Value::Null),
    });
    settle(&mut rt);
    (rt, calls)
}

#[test]
fn tasks_from_one_prompt_are_compared_side_by_side_or_one_at_a_time() {
    let mut rt = app("board-badges");
    rt.state.open_task(task_ref("b-12"));
    rt.state.task.tab = Some(Tab::Details);
    settle(&mut rt);
    click(&mut rt, "details/compare");
    assert!(shows(&rt, "Compare 2 tasks from one prompt"));

    let mut rt = app("compare");
    assert!(shows(&rt, "3 files changed between them") && shows(&rt, "12m 34s · 2 runs") && shows(&rt, "Found 1 serious issue"));
    assert!(there(&rt, "compare/pick/b-11") && there(&rt, "compare/pick/b-12"));
    click(&mut rt, "compare/One at a time");
    assert!(there(&rt, "compare/pick/b-11") && !there(&rt, "compare/pick/b-12"));
    press(&mut rt, Key::Right, Mods::NONE);
    assert!(there(&rt, "compare/pick/b-12") && !there(&rt, "compare/pick/b-11"));
    typed(&mut rt, "2");
    assert!(there(&rt, "compare/pick/b-11"));
    click(&mut rt, "compare/file/b-12/apps/desktop/src/board.rs");
    assert!(there(&rt, "compare/pick/b-12"), "a file leads to the diff it is of");
    typed(&mut rt, "|");
    assert!(rt.state.prefs.split);
    escape(&mut rt);
    assert!(rt.state.over.is_none() && !shows(&rt, "Compare 2 tasks"));
}

#[test]
fn one_of_them_is_picked_and_what_happens_to_the_others_is_chosen() {
    let kept = || Ok(json!({ "results": [{ "id": "b-12", "key": "HE-12", "completed": true, "worktree": "kept", "notes": ["It has uncommitted changes."] }] }));
    let (mut rt, calls) = comparing("compare", "tasks.pickFanout", kept);
    click(&mut rt, "compare/pick/b-11");
    assert!(shows(&rt, "Pick HE-11 (opus)?") && shows(&rt, "1 uncommitted change in its worktree: a.rs"));
    click(&mut rt, "compare/branches");
    click(&mut rt, "compare/go");
    let how = json!({ "delete_branches": true, "close_prs": false, "discard_uncommitted": false });
    assert_eq!(called(&calls, "tasks.pickFanout"), [json!({ "id": "b-11", "pick": how })]);
    assert!(shows(&rt, "completed as Not done · worktree kept") && shows(&rt, "It has uncommitted changes."));
    click(&mut rt, "compare/done");
    assert!(!shows(&rt, "Picked HE-11") && shows(&rt, "Compare 2 tasks"));
}

#[test]
fn a_pick_that_is_refused_says_why_and_escape_only_leaves_it() {
    let (mut rt, _) = comparing("compare", "tasks.pickFanout", || Err(refused("A worktree is in use")));
    click(&mut rt, "compare/pick/b-11");
    click(&mut rt, "compare/go");
    assert!(shows(&rt, "A worktree is in use"));
    escape(&mut rt);
    assert!(!shows(&rt, "A worktree is in use") && shows(&rt, "Compare 2 tasks"));
}

#[test]
fn a_thread_that_the_board_leaves_out_is_asked_of_its_host() {
    let mut rt = app("board");
    let calls = answering(&mut rt, |method| {
        Ok(match method {
            "tasks.get" => json!({ "id": "r-9", "key": "HE-177-R", "title": "The review of HE-177", "kind": "review", "status": "done" }),
            _ => Value::Null,
        })
    });
    rt.state.open_task(task_ref("r-9"));
    settle(&mut rt);
    assert_eq!(called(&calls, "tasks.get"), [json!({ "id": "r-9" })]);
    assert!(rt.state.task(&task_ref("r-9")).is_some() && !shows(&rt, "isn't on the board any more"));
    escape(&mut rt);
    assert!(rt.state.task(&task_ref("r-9")).is_none());

    let _calls = answering(&mut rt, |_| Err(CallError { tag: "NotFound".into(), text: "No such task".into() }));
    rt.state.open_task(task_ref("gone"));
    settle(&mut rt);
    assert!(shows(&rt, "This task isn't on the board any more."));
}

#[test]
fn a_done_tasks_review_is_asked_for_when_it_is_opened() {
    let mut rt = app("task-review");
    let t = rt.state.open.clone().unwrap();
    crate::scenes::change(&mut rt.state, &t.id, |t| (t.review, t.detail_omitted) = (None, true));
    let _calls = answering(&mut rt, |method| {
        Ok(match method {
            "tasks.get" => json!({ "id": "x", "review": { "state": "passed", "summary": "All of it holds.", "thread_ids": ["r"], "thread_id": "r" } }),
            _ => Value::Null,
        })
    });
    settle(&mut rt);
    assert!(shows(&rt, "All of it holds."));
}

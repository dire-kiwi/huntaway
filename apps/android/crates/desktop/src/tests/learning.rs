//! A project's images, and what is learnt: the subjects, their pages, the guide, its editors and their language servers.

use huntaway_client::{Heard, Peer, Said};
use rune::{PhysicalInput, PhysicalKeyCode};
use serde_json::json;

use super::profiles::{pick, reach, rewrite, save, tap};
use super::*;
use crate::page::Page;
use crate::scenes::learning::{SUBJECT, THREAD};

const HE: &str = "p-he";
const CTRL: Mods = Mods { ctrl: true, cmd: true, ..Mods::NONE };

fn there(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| e.key.as_deref() == Some(key))
}

/// What the scene knows is what the host says when it is asked again.
fn known(rt: &mut Runtime<State>, more: impl Fn(&str, &Value) -> Option<Result<Value, CallError>> + Send + Sync + 'static) -> Calls {
    let reads = ["images.list", "learning.subjects", "learning.subject", "learning.guide"];
    let had: Vec<(&str, Value, Value)> = reads.iter().flat_map(|m| rt.state.reads.known(m).into_iter().map(move |(p, v)| (*m, p, v))).collect();
    let calls = answering_payload(rt, move |method, payload| {
        more(method, payload)
            .unwrap_or_else(|| Ok(had.iter().find(|(m, p, _)| *m == method && p == payload).map_or(Value::Null, |(_, _, answer)| answer.clone())))
    });
    settle(rt);
    calls
}

/// Waits, as a hand that rests does, until `done`.
fn until(rt: &mut Runtime<State>, what: &str, mut done: impl FnMut(&Runtime<State>) -> bool) {
    let from = Instant::now();
    while !done(rt) {
        assert!(from.elapsed() < Duration::from_secs(20), "{what}");
        settle(rt);
    }
}

#[test]
fn an_image_is_attached_to_its_task_and_removed_once_that_is_confirmed() {
    let mut rt = app("gallery");
    let calls = known(&mut rt, |_, _| None);
    assert!(!there(&rt, "image/i-old/attach"), "it has no task to be attached to");
    click(&mut rt, "image/i-dog/attach");
    click(&mut rt, "image/i-night/attach");
    assert_eq!(called(&calls, "images.attach"), [json!({ "id": "i-dog", "attached": false }), json!({ "id": "i-night", "attached": true })]);
    assert!(called(&calls, "images.list").len() >= 2, "the list is asked for again");
    click(&mut rt, "image/i-old/remove");
    assert!(called(&calls, "images.remove").is_empty());
    click(&mut rt, "confirm/go");
    assert_eq!(called(&calls, "images.remove"), [json!({ "id": "i-old" })]);
    click(&mut rt, "image/i-dog/task");
    assert_eq!(rt.state.open.as_ref().map(|t| t.id.as_str()), Some("t-177"));
}

#[test]
fn a_gallery_shows_more_when_asked_and_says_why_one_isnt_attached() {
    let mut rt = app("board");
    let many: Vec<Value> = (0..70)
        .map(|i| json!({ "id": format!("i-{i}"), "name": "a.png", "title": format!("Image {i}"), "prompt": "", "task_id": "t-177", "attached": false, "created_at": "" }))
        .collect();
    answering(&mut rt, move |method| match method {
        "images.list" => Ok(json!(many)),
        "images.attach" => Err(refused("Its task has ended.")),
        _ => Ok(Value::Null),
    });
    rt.state.visit(Page::Gallery { host: STUDIO.into(), id: HE.into() });
    settle(&mut rt);
    let count =
        |rt: &Runtime<State>| rt.elements().iter().filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("image/") && k.ends_with("/remove"))).count();
    let first = count(&rt);
    assert!(first < 70, "{first}");
    click(&mut rt, "image/i-0/attach");
    assert!(shows(&rt, "Its task has ended."));
    let (x, y) = (SIZE.0 * 0.6, SIZE.1 / 2.0);
    for _ in 0..40 {
        rt.wheel(x, y, -900.0);
        rt.frame(1.0 / 60.0);
    }
    settle(&mut rt);
    click(&mut rt, "gallery/more");
    assert!(count(&rt) > first);
}

#[test]
fn images_and_learning_are_where_the_host_has_them() {
    let mut rt = app("board");
    agreeing(&mut rt);
    let project = |rt: &mut Runtime<State>, has: &[&str]| {
        for host in Arc::make_mut(&mut rt.state.board).hosts.iter_mut().filter(|h| h.id == LAPTOP) {
            host.capabilities = has.iter().map(|c| (*c).to_owned()).collect();
        }
        let board = rt.state.board.clone();
        agreeing(rt);
        rt.state.board = board;
        rt.state.show(Scope::Project { host: LAPTOP.into(), id: "p-notes".into() });
        settle(rt);
        there(rt, "project/images")
    };
    assert!(!there(&rt, "learn"), "it is an experiment that is off");
    assert_eq!([project(&mut rt, &[]), project(&mut rt, &["images"])], [false, true]);
    let mut rt = app("learn");
    assert!(there(&rt, "learn"));
    click(&mut rt, "subject/s-lang/open");
    assert!(matches!(&rt.state.page, Page::Subject { id, .. } if id == "s-lang"));
}

#[test]
fn a_subject_is_begun_and_a_name_that_is_taken_says_so() {
    let mut rt = app("learn");
    let calls = known(&mut rt, |method, payload| {
        (method == "learning.create").then(|| match payload["subject"]["name"].as_str() {
            Some("Rune") => Err(CallError { tag: "Conflict".into(), text: "exists".into() }),
            _ => Ok(json!({ "id": "s-new", "task_id": null })),
        })
    });
    click(&mut rt, "learn/new");
    let there_is = shown(&rt).into_iter().find(|e| e.focused).and_then(|e| e.key);
    assert_eq!(there_is.as_deref(), Some("subject/name"));
    write(&mut rt, " Rune ");
    save(&mut rt);
    assert!(shows(&rt, "You have a subject called that already."));
    pick(&mut rt, "subject/place", &format!("{STUDIO}:{HE}"));
    rewrite(&mut rt, "subject/name", "Rune");
    save(&mut rt);
    assert!(shows(&rt, "has a subject called that already."));
    rewrite(&mut rt, "subject/name", "Rune: lists");
    rewrite(&mut rt, "subject/scope", "Virtual rows");
    tap(&mut rt, "subject/docs/doc");
    rewrite(&mut rt, "subject/doc", "http://localhost/p/docs/work/d/rune-notes#top");
    save(&mut rt);
    let made = called(&calls, "learning.create").pop().unwrap();
    let of = &made["subject"];
    assert_eq!((&of["name"], &of["scope"], &of["project_id"], &of["guide"]), (&json!("Rune: lists"), &json!("Virtual rows"), &json!(HE), &json!("rune-notes")));
    assert_eq!((&of["model"], &of["build_model"], &of["effort"], &of["projects"]), (&Value::Null, &Value::Null, &Value::Null, &json!([])));
    assert!(of.get("profile_id").is_none());
    assert!(rt.state.top.is_empty(), "the dialog is done");
    assert!(matches!(&rt.state.page, Page::Subject { id, guide: None, .. } if id == "s-new"));
}

#[test]
fn a_subjects_thread_opens_on_its_page_with_its_objectives_beside_it() {
    let mut rt = app("learn");
    let page = json!({ "path": "views", "title": "Views", "content": "A view is a function.", "updated_at": "" });
    known(&mut rt, move |method, _| (method == "learning.guide").then(|| Ok(json!({ "pages": [page], "comments": [] }))));
    click(&mut rt, &format!("subject/{SUBJECT}/open"));
    assert_eq!(rt.state.open.as_ref().map(|t| t.id.as_str()), Some(THREAD));
    assert!(there(&rt, "objective/o-1/turn"), "its objectives are beside it");
    assert!(!shows(&rt, "When does"), "its questions are folded");
    tap(&mut rt, "objective/o-1/turn");
    assert!(shows(&rt, "Your answer"));
    click(&mut rt, "task/tab/guide");
    assert!(matches!(&rt.state.page, Page::Subject { guide: Some(_), .. }));
    assert!(shows(&rt, "A view is a function"));
    click(&mut rt, "task/tab/thread");
    assert!(!shows(&rt, "A view is a function"));
}

#[test]
fn the_model_that_builds_is_saved_and_a_subject_is_removed() {
    let mut rt = app("learn-thread");
    let calls = known(&mut rt, |_, _| None);
    pick(&mut rt, "subject/build-model", "sonnet");
    let saved = called(&calls, "learning.update");
    assert_eq!(saved, [json!({ "id": SUBJECT, "patch": { "build_model": "sonnet" } })]);
    let (x, y) = middle(&rt, "subject/build-model");
    for _ in 0..40 {
        rt.wheel(x, y.min(SIZE.1 - 200.0), -900.0);
        rt.frame(1.0 / 60.0);
    }
    settle(&mut rt);
    click(&mut rt, "subject/remove");
    click(&mut rt, "confirm/go");
    assert_eq!(called(&calls, "learning.remove"), [json!({ "id": SUBJECT })]);
    assert!(matches!(rt.state.page, Page::Learn(_)), "back to what there is to learn: {:?}", rt.state.page);
}

/// Selects the text between two points, as a hand does.
fn select(rt: &mut Runtime<State>, (x, y): (f32, f32), (x2, y2): (f32, f32)) {
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    for step in 1..=8 {
        let gone = step as f32 / 8.0;
        rt.pointer_move(x + (x2 - x) * gone, y + (y2 - y) * gone);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x2, y2);
    settle(rt);
}

fn said_at(rt: &Runtime<State>, said: &str) -> [f32; 4] {
    shown(rt).into_iter().rfind(|e| e.text.as_deref().is_some_and(|t| t.contains(said))).map(|e| e.rect).unwrap_or_else(|| panic!("no {said}"))
}

#[test]
fn a_passage_is_asked_about_with_what_stands_before_it() {
    let mut rt = app("learn-guide");
    let calls = known(&mut rt, |_, _| None);
    let [x, y, _, h] = said_at(&rt, "a poll that says so runs it too");
    select(&mut rt, (x + 60.0, y + h / 2.0), (x + 120.0, y + h / 2.0));
    click(&mut rt, "lesson/ask-this");
    assert!(shown(&rt).iter().any(|e| e.focused && e.key.as_deref() == Some("lesson/ask/said")));
    write(&mut rt, "Too?");
    press(&mut rt, Key::Enter, CTRL);
    let asked = called(&calls, "learning.ask").pop().expect("a question");
    let question = &asked["question"];
    assert_eq!((&asked["id"], &question["page"], &question["text"]), (&json!(SUBJECT), &json!("views"), &json!("Too?")));
    let quote = question["quote"].as_str().unwrap();
    let before = question["anchor"]["before"].as_str().unwrap();
    assert!(!quote.trim().is_empty() && !before.trim().is_empty());
    let whole = format!("{}{quote}", before.trim_start());
    assert!("a poll that says so runs it too".starts_with(whole.trim_end()) || format!("{before} {quote}") == whole, "{before:?} {quote:?}");
    assert!(!there(&rt, "lesson/ask/said"), "it was asked");
    assert!(!called(&calls, "learning.guide").is_empty(), "and it is read again");
}

#[test]
fn a_question_is_answered_back_resolved_and_removed() {
    let mut rt = app("learn-guide");
    let calls = known(&mut rt, |method, _| (method == "learning.removeComment").then(|| Err(refused("It is being answered."))));
    click(&mut rt, "lesson/asked/c-1/more");
    write(&mut rt, "Always?");
    click(&mut rt, "lesson/asked/c-1/reply/go");
    assert_eq!(called(&calls, "learning.reply"), [json!({ "id": "c-1", "text": "Always?" })]);
    assert!(!there(&rt, "lesson/asked/c-1/reply/said"));
    click(&mut rt, "lesson/asked/c-1/remove");
    assert!(shows(&rt, "It is being answered."));
    click(&mut rt, "lesson/asked/c-1/resolve");
    click(&mut rt, "lesson/asked/c-3/unfold");
    click(&mut rt, "lesson/asked/c-3/resolve");
    assert_eq!(called(&calls, "learning.resolve"), [json!({ "id": "c-1", "resolved": true }), json!({ "id": "c-3", "resolved": false })]);
}

#[test]
fn a_guide_is_read_page_by_page() {
    let mut rt = app("learn-guide");
    known(&mut rt, |_, _| None);
    click(&mut rt, "lesson/to/keys");
    assert!(shows(&rt, "Of their own."));
    assert!(shows(&rt, "Must they be unique?"), "a question of no passage is at its end");
    click(&mut rt, "lesson/next");
    assert!(matches!(&rt.state.page, Page::Subject { guide: Some(p), .. } if p == "memo"));
    click(&mut rt, "lesson/previous");
    assert!(shows(&rt, "Of their own."));
    click(&mut rt, "lesson/ask-page");
    write(&mut rt, "Why?");
    escape(&mut rt);
    assert!(!there(&rt, "lesson/ask/said"));
}

const REPO: &str = "file:///repo";

/// The guide on a board whose files and language servers are there.
fn coding(more: impl Fn(&str, &Value) -> Option<Result<Value, CallError>> + Send + Sync + 'static) -> (Runtime<State>, Calls) {
    let mut rt = app("learn-guide");
    let file = |payload: &Value, content: &str, edited: bool| {
        let (root, path) = (payload["file"]["root"].as_str().unwrap(), payload["file"]["path"].as_str().unwrap());
        json!({ "root": root, "path": path, "content": content, "edited": edited, "language": "rust", "uri": format!("file:///{root}/{path}") })
    };
    rt.state.learn.editors = crate::learn::editor::Ui::default();
    let calls = known(&mut rt, move |method, payload| {
        more(method, payload).or_else(|| match method {
            "learning.file" => {
                let lines = if payload["file"]["path"] == "src/shell.rs" {
                    (1..60).map(|i| format!("fn line_{i}() {{}}\n")).collect()
                } else {
                    "let a = 1;\n".to_owned()
                };
                Some(Ok(file(payload, &lines, false)))
            }
            "learning.resetFile" => Some(Ok(json!({ "content": "let a = 1;\n" }))),
            "learning.languageServer" => {
                Some(Ok(json!({ "ticket": "tk", "name": "rust-analyzer", "languages": ["rust"], "repo_uri": REPO, "work_uri": "file:///work" })))
            }
            _ => None,
        })
    });
    settle(&mut rt);
    (rt, calls)
}

const SHELL: &str = "lesson/editor/views/3";
const KEYS: &str = "lesson/editor/views/5";

#[test]
fn an_editor_shows_the_lines_that_its_page_is_about() {
    let (rt, calls) = coding(|_, _| None);
    let read = called(&calls, "learning.file");
    assert_eq!(
        read,
        [json!({ "id": SUBJECT, "file": { "root": "repo", "path": "src/shell.rs" } }), json!({ "id": SUBJECT, "file": { "root": "work", "path": "keys.rs" } })]
    );
    assert!(there(&rt, &format!("{SHELL}/code")) && there(&rt, &format!("{SHELL}/ask")));
    assert!(!there(&rt, &format!("{SHELL}/reset")), "nothing was changed in it");
}

#[test]
fn what_is_typed_in_an_editor_is_kept_until_it_is_reset() {
    let (mut rt, calls) = coding(|_, _| None);
    let code = format!("{KEYS}/code");
    reach(&mut rt, &code);
    click(&mut rt, &code);
    press(&mut rt, Key::Home, CTRL);
    write(&mut rt, "// mine\n");
    assert!(called(&calls, "learning.saveFile").is_empty(), "not while it is typed");
    until(&mut rt, "it is saved", |_| !called(&calls, "learning.saveFile").is_empty());
    assert_eq!(
        called(&calls, "learning.saveFile"),
        [json!({ "id": SUBJECT, "file": { "root": "work", "path": "keys.rs" }, "content": "// mine\nlet a = 1;\n" })]
    );
    settle(&mut rt);
    click(&mut rt, &format!("{KEYS}/check"));
    assert!(shown(&rt).iter().any(|e| e.key.as_deref() == Some("lesson/ask/said")), "its agent can be asked to look");
    escape(&mut rt);
    click(&mut rt, &format!("{KEYS}/reset"));
    assert_eq!(called(&calls, "learning.resetFile").len(), 1);
    assert!(!there(&rt, &format!("{KEYS}/reset")));
}

#[test]
fn a_file_that_isnt_saved_says_why_and_the_rest_of_the_page_stays() {
    let (mut rt, calls) = coding(|method, payload| match method {
        "learning.saveFile" => Some(Err(refused("The disk is full."))),
        "learning.file" if payload["file"]["root"] == "repo" => Some(Err(refused("It was moved."))),
        _ => None,
    });
    assert!(shows(&rt, "It was moved."));
    let code = format!("{KEYS}/code");
    reach(&mut rt, &code);
    click(&mut rt, &code);
    write(&mut rt, "x");
    until(&mut rt, "it is saved", |_| !called(&calls, "learning.saveFile").is_empty());
    settle(&mut rt);
    assert!(shows(&rt, "The disk is full."));
}

/// The language server that was connected to last.
fn server(rt: &Runtime<State>) -> Peer {
    let mut all = rt.state.client.as_ref().unwrap().peers();
    assert_eq!(all.len(), 1, "one for both files");
    all.remove(0)
}

fn heard(peer: &Peer) -> Vec<Value> {
    peer.said().into_iter().filter_map(|said| if let Said::Text(t) = said { serde_json::from_str(&t).ok() } else { None }).collect()
}

fn tells(rt: &mut Runtime<State>, peer: &Peer, what: Value) {
    peer.tell(Heard::Text(what.to_string()));
    settle(rt);
}

/// The last thing that was asked of it with `method`.
fn asked_of(peer: &Peer, method: &str) -> Value {
    heard(peer).into_iter().rfind(|m| m["method"] == method).unwrap_or_else(|| panic!("no {method}"))
}

/// The guide with its language server ready.
fn served() -> (Runtime<State>, Calls, Peer) {
    let (mut rt, calls) = coding(|_, _| None);
    let peer = server(&rt);
    peer.tell(Heard::Open);
    settle(&mut rt);
    let first = asked_of(&peer, "initialize");
    tells(&mut rt, &peer, json!({ "jsonrpc": "2.0", "id": first["id"], "result": { "capabilities": {} } }));
    (rt, calls, peer)
}

#[test]
fn a_language_server_has_the_files_that_are_shown() {
    let (rt, calls, peer) = served();
    assert_eq!(called(&calls, "learning.languageServer"), [json!({ "id": SUBJECT, "language": "rust" })]);
    assert_eq!((peer.door.path, &peer.door.payload), ("/api/lsp/", &json!("tk")));
    assert!(shows(&rt, "rust-analyzer"));
    let now = opened(&peer);
    assert_eq!(now, ["file:///repo/src/shell.rs", "file:///work/keys.rs"]);
}

/// The files that it was told of.
fn opened(peer: &Peer) -> Vec<String> {
    let mut all: Vec<String> =
        heard(peer).iter().filter(|m| m["method"] == "textDocument/didOpen").map(|m| m["params"]["textDocument"]["uri"].as_str().unwrap().to_owned()).collect();
    all.sort();
    all
}

#[test]
fn a_name_that_is_rested_on_is_told_of() {
    let (mut rt, _calls, peer) = served();
    opened(&peer);
    let code = format!("{SHELL}/code");
    let [x, y, _, _] = element(&rt, &code).rect;
    rt.pointer_move(x + 90.0, y + 20.0);
    let mut asked = None;
    until(&mut rt, "it is asked", |_| {
        asked = asked.take().or_else(|| heard(&peer).into_iter().find(|m| m["method"] == "textDocument/hover"));
        asked.is_some()
    });
    let asked = asked.unwrap();
    assert_eq!(asked["params"]["textDocument"]["uri"], "file:///repo/src/shell.rs");
    tells(&mut rt, &peer, json!({ "id": asked["id"], "result": { "contents": "A **line** of it" } }));
    assert!(shows(&rt, "A line of it"));
    rt.pointer_move(x + 90.0, y - 200.0);
    settle(&mut rt);
    assert!(!shows(&rt, "A line of it"));
}

/// Holds Ctrl down, or lets go of it.
fn control(rt: &mut Runtime<State>, on: bool) {
    let mods = if on { CTRL } else { Mods::NONE };
    let event = PhysicalInput::Key { key: PhysicalKeyCode::ControlLeft, mods, pressed: on, repeat: false, text: None, consumed_mods: Mods::NONE };
    rt.physical_key_input_with_modifier(event, None, None, None);
    settle(rt);
}

#[test]
fn a_definition_in_another_file_is_shown_there_until_it_is_left() {
    let (mut rt, calls, peer) = served();
    opened(&peer);
    let code = format!("{SHELL}/code");
    let [x, y, _, _] = element(&rt, &code).rect;
    rt.pointer_move(x + 90.0, y + 20.0);
    control(&mut rt, true);
    rt.pointer_down(x + 90.0, y + 20.0);
    rt.pointer_up(x + 90.0, y + 20.0);
    control(&mut rt, false);
    settle(&mut rt);
    let asked = asked_of(&peer, "textDocument/definition");
    let at = json!({ "start": { "line": 0, "character": 4 }, "end": { "line": 0, "character": 5 } });
    tells(&mut rt, &peer, json!({ "id": asked["id"], "result": { "uri": "file:///work/other.rs", "range": at } }));
    assert_eq!(called(&calls, "learning.file").pop().unwrap()["file"], json!({ "root": "work", "path": "other.rs" }));
    let back = format!("{SHELL}/back");
    assert!(there(&rt, &back) && !there(&rt, &format!("{SHELL}/ask")));
    click(&mut rt, &back);
    assert!(!there(&rt, &back) && there(&rt, &format!("{SHELL}/ask")));
}

#[test]
fn what_can_be_written_is_offered_and_picked_with_the_keys() {
    let (mut rt, _calls, peer) = served();
    let code = format!("{KEYS}/code");
    reach(&mut rt, &code);
    click(&mut rt, &code);
    press(&mut rt, Key::Home, CTRL);
    opened(&peer);
    write(&mut rt, "pr");
    let asked = asked_of(&peer, "textDocument/completion");
    assert_eq!(asked["params"]["position"], json!({ "line": 0, "character": 2 }));
    let offers = json!([{ "label": "print" }, { "label": "println", "insertText": "println!()", "detail": "macro" }, { "label": "other" }]);
    tells(&mut rt, &peer, json!({ "id": asked["id"], "result": offers }));
    let offered = |rt: &Runtime<State>, n: usize| there(rt, &format!("{KEYS}/offer/{n}"));
    assert!(offered(&rt, 1) && !offered(&rt, 2), "only what begins so");
    press(&mut rt, Key::Down, Mods::NONE);
    press(&mut rt, Key::Enter, Mods::NONE);
    assert!(!offered(&rt, 0));
    assert!(shown(&rt).iter().any(|e| e.text.as_deref().is_some_and(|t| t.starts_with("println!()let a"))), "it is written over what was typed");
    write(&mut rt, "pr");
    let asked = asked_of(&peer, "textDocument/completion");
    tells(&mut rt, &peer, json!({ "id": asked["id"], "result": [{ "label": "print" }] }));
    click(&mut rt, &format!("{KEYS}/offer/0"));
    write(&mut rt, "?");
    assert!(shown(&rt).iter().any(|e| e.text.as_deref().is_some_and(|t| t.starts_with("println!()print?let a"))), "and what is typed next goes after it");
}

#[test]
fn problems_are_marked_and_told_of() {
    let (mut rt, _calls, peer) = served();
    let at = json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 60 } });
    let wrong = json!({ "uri": "file:///repo/src/shell.rs", "diagnostics": [{ "range": at, "severity": 1, "message": "No such line" }] });
    tells(&mut rt, &peer, json!({ "method": "textDocument/publishDiagnostics", "params": wrong }));
    let code = format!("{SHELL}/code");
    // The editor stands a line above what it is about.
    let [x, y, _, _] = element(&rt, &code).rect;
    rt.wheel(x + 90.0, y + 20.0, 400.0);
    settle(&mut rt);
    let [x, y, _, _] = element(&rt, &code).rect;
    rt.pointer_move(x + 90.0, y + 14.0);
    until(&mut rt, "it is told of", |rt| shows(rt, "No such line"));
}

#[test]
fn a_language_server_that_is_lost_is_gone_back_to_and_then_waits() {
    let (mut rt, calls, peer) = served();
    peer.tell(Heard::Closed { code: Some(1006), why: String::new() });
    settle(&mut rt);
    for _ in 0..4 {
        until(&mut rt, "it connects again", |rt| {
            let mut all = rt.state.client.as_ref().unwrap().peers();
            all.pop().is_some_and(|peer| {
                peer.tell(Heard::Closed { code: None, why: "It crashed".into() });
                true
            })
        });
    }
    until(&mut rt, "it says so", |rt| there(rt, &format!("{SHELL}/server")));
    let had = called(&calls, "learning.languageServer").len();
    click(&mut rt, &format!("{SHELL}/server"));
    assert_eq!(called(&calls, "learning.languageServer").len(), had + 1);
}

#[test]
fn a_host_without_a_language_server_says_so_once() {
    let (rt, calls) = coding(|method, _| {
        (method == "learning.languageServer").then(|| Err(CallError { tag: "Unavailable".into(), text: "rust-analyzer isn't there".into() }))
    });
    assert!(shows(&rt, "no language server"));
    assert_eq!(called(&calls, "learning.languageServer").len(), 1);
}

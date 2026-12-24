//! The app without a window: every scene draws, and what a person does with the mouse and the keys, and gets from it.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use huntaway_client::logic::kanban::{QUEUE, Scope};
use huntaway_client::model::{Session, Status};
use huntaway_client::{CallError, Client, Pending, ThreadView};
use rune::{ElementInfo, Env, Ime, Key, KeyEvent, Mods, Runtime, Tx};
use serde_json::{Value, json};

use crate::board::Move;
use crate::scenes::{self, LAPTOP, SCENES, STUDIO, TASK, change, task_ref};
use crate::state::{Look, Over, Phase, State, TaskRef};
use crate::{SIZE, composer, details, thread};

mod analytics;
mod documents;
mod files;
mod hosts;
mod lasso;
mod learning;
mod new_task;
mod pages;
mod panes;
mod parts;
mod profiles;
mod project;
mod replies;
mod routines;
mod settings;
mod talk;
mod windows;
mod workflow;
mod write;

type Calls = Arc<Mutex<Vec<(String, String, Value)>>>;

/// What the sidebar asks for by itself, whatever is done: it isn't logged with the calls.
const ASIDE: &str = "admin.status";

/// The app as `scene` leaves it, everything at rest.
fn app(scene: &str) -> Runtime<State> {
    let mut rt = crate::app().headless_runtime(SIZE, Env::new(true, 1.0));
    rt.set_strict_keys(true);
    rt.enable_key_warnings();
    rt.state.passing = true;
    rt.window_focus(true);
    scene_of(scene)(&mut rt.state);
    settle(&mut rt);
    rt
}

fn scene_of(name: &str) -> fn(&mut State) {
    SCENES.iter().find(|(n, _)| *n == name).expect("a scene").1
}

/// Gives the app a board that takes every call and answers it with `answer`.
fn answering(rt: &mut Runtime<State>, answer: impl Fn(&str) -> Result<Value, CallError> + Send + Sync + 'static) -> Calls {
    answering_payload(rt, move |method, _| answer(method))
}

/// [`answering`], by what each is called with too.
fn answering_payload(rt: &mut Runtime<State>, answer: impl Fn(&str, &Value) -> Result<Value, CallError> + Send + Sync + 'static) -> Calls {
    let calls = Calls::default();
    let log = calls.clone();
    let on_call = move |host: &str, method: &str, payload: &Value| {
        if method != ASIDE {
            log.lock().unwrap().push((host.into(), method.into(), payload.clone()));
        }
        Pending::ready(answer(method, payload))
    };
    let client = Client::fake((*rt.state.board).clone(), on_call);
    for (t, view) in &rt.state.threads {
        client.set_thread(&t.host, &t.id, (**view).clone());
    }
    rt.state.client = Some(client);
    calls
}

/// Changes the open thread, as news of it would.
fn news(rt: &mut Runtime<State>, change: impl FnOnce(&mut ThreadView)) {
    let mut view = (*rt.state.threads[&task_ref(TASK)]).clone();
    change(&mut view);
    view.revision += 1;
    if let Some(client) = &rt.state.client {
        client.set_thread(STUDIO, TASK, view.clone());
    }
    rt.state.threads.insert(task_ref(TASK), Arc::new(view));
    settle(rt);
}

fn agreeing(rt: &mut Runtime<State>) -> Calls {
    answering(rt, |_| Ok(Value::Null))
}

/// Gives the app a board that agrees to every call, but answers the first of `method` only through what this returns.
fn answering_late(rt: &mut Runtime<State>, method: &'static str) -> (Calls, Sender<Result<Value, CallError>>) {
    let (calls, [answer]) = answering_each_late(rt, method);
    (calls, answer)
}

/// [`answering_late`] for the first `N` calls of `method`, each with an answer of its own.
fn answering_each_late<const N: usize>(rt: &mut Runtime<State>, method: &'static str) -> (Calls, [Sender<Result<Value, CallError>>; N]) {
    let mut held = VecDeque::new();
    let answers = std::array::from_fn(|_| {
        let (answer, pending) = Pending::channel();
        held.push_back(pending);
        answer
    });
    let (calls, held) = (Calls::default(), Mutex::new(held));
    let log = calls.clone();
    rt.state.client = Some(Client::fake((*rt.state.board).clone(), move |host, called, payload| {
        if called != ASIDE {
            log.lock().unwrap().push((host.into(), called.into(), payload.clone()));
        }
        let held = if called == method { held.lock().unwrap().pop_front() } else { None };
        held.unwrap_or_else(|| Pending::ready(Ok(Value::Null)))
    }));
    (calls, answers)
}

/// Takes the answers that have come, and draws until all is at rest.
fn settle(rt: &mut Runtime<State>) {
    rt.invalidate();
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
        let shifted = rt.key_warnings().unwrap_or_default();
        assert!(shifted.is_empty(), "children that come and go need keys: {shifted:?}");
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    if let Err(why) = rt.try_click(key) {
        panic!("{key} can't be clicked: {why:?}");
    }
    settle(rt);
}

/// The secondary button, where a menu opens.
fn menu_at(rt: &mut Runtime<State>, x: f32, y: f32) {
    rt.pointer_move(x, y);
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(rt);
}

/// Clicks a line of the open menu's submenu.
fn choose(rt: &mut Runtime<State>, sub: &str, line: &str) {
    click(rt, sub);
    click(rt, line);
}

fn write(rt: &mut Runtime<State>, text: &str) {
    rt.ime(Ime::Commit(text.into()));
    settle(rt);
}

fn press(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    settle(rt);
}

/// A key as it is typed: into the field that has the focus, else to the app.
fn typed(rt: &mut Runtime<State>, key: &str) {
    press(rt, Key::Text(key.into()), Mods { shift: key.chars().any(char::is_uppercase), ..Mods::NONE });
}

/// Opens the New task dialog with its shortcut, on the place that it offers first.
fn begin_task(rt: &mut Runtime<State>) {
    typed(rt, "c");
    if !rt.state.top.is_empty() {
        press(rt, Key::Enter, Mods::NONE);
        settle(rt);
    }
}

fn escape(rt: &mut Runtime<State>) {
    press(rt, Key::Escape, Mods::NONE);
}

fn shown(rt: &Runtime<State>) -> Vec<ElementInfo> {
    rt.elements().into_iter().filter(|e| !e.exiting).collect()
}

fn shows(rt: &Runtime<State>, text: &str) -> bool {
    shown(rt).iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains(text)))
}

fn element(rt: &Runtime<State>, key: &str) -> ElementInfo {
    shown(rt).into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("no {key}"))
}

fn middle(rt: &Runtime<State>, key: &str) -> (f32, f32) {
    let [x, y, w, h] = element(rt, key).rect;
    (x + w / 2.0, y + h / 2.0)
}

fn card(id: &str) -> String {
    format!("card/{STUDIO}/{id}")
}

fn called(calls: &Calls, method: &str) -> Vec<Value> {
    calls.lock().unwrap().iter().filter(|(_, m, _)| m == method).map(|(_, _, payload)| payload.clone()).collect()
}

/// What was called, but for what is only read as it is drawn.
fn methods(calls: &Calls) -> Vec<String> {
    let read = |m: &String| matches!(m.as_str(), "git.mergeWork" | "board.previewStatus" | "workflows.runsOfTask" | "checkpoints.turns" | "plugins.list");
    calls.lock().unwrap().iter().map(|(_, m, _)| m.clone()).filter(|m| !read(m)).collect()
}

fn refused(text: &str) -> CallError {
    CallError { tag: "Refused".into(), text: text.into() }
}

/// Drags the card `from` to a point, in steps as a hand does, and lets it go there.
fn drag(rt: &mut Runtime<State>, from: &str, to: (f32, f32)) {
    let at = middle(rt, from);
    drag_from(rt, from, at, to);
}

fn drag_from(rt: &mut Runtime<State>, from: &str, (from_x, from_y): (f32, f32), (x, y): (f32, f32)) {
    rt.pointer_move(from_x, from_y);
    rt.pointer_down(from_x, from_y);
    for step in 1..=10 {
        let gone = step as f32 / 10.0;
        rt.pointer_move(from_x + (x - from_x) * gone, from_y + (y - from_y) * gone);
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.is_app_dragging(), "{from} is dragged");
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x, y);
    settle(rt);
}

/// Checks each of `all`, a few at a time.
fn each<T: Sync>(all: &[T], check: impl Fn(&T) + Sync) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(one) = all.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    check(one);
                }
            });
        }
    });
}

#[test]
fn every_scene_draws_with_keys_of_its_own_and_names_for_its_controls() {
    each(SCENES, |(name, _)| {
        let rt = app(name);
        assert!(rt.duplicate_keys().is_empty(), "{name}: {:?}", rt.duplicate_keys());
        for e in rt.elements() {
            let control = matches!(e.role, "button" | "link" | "tab" | "switch" | "radio" | "checkbox" | "textbox" | "textinput");
            // What a secret field is called isn't told to a test either, and Rune hides a diff's + from assistive
            // technology until its line is pointed at.
            let known =
                matches!(e.key.as_deref(), Some("asana/token" | "telemetry/password" | "config/key" | "config/management" | "sign-in/password" | "plus"));
            assert!(!control || known || e.accessible_name.is_some() || e.label.is_some(), "{name}: {} ({}, {:?}) has no name", e.path, e.role, e.key);
        }
    });
}

#[test]
fn every_scene_draws_in_a_small_window() {
    each(SCENES, |(name, start)| {
        let mut rt = crate::app().headless_runtime((760.0, 480.0), Env::new(false, 1.0));
        start(&mut rt.state);
        settle(&mut rt);
        assert!(!shown(&rt).is_empty(), "{name}");
    });
}

#[test]
fn what_comes_and_goes_moves_nothing_else() {
    // Each pair is one window before and after something came; `settle` fails on a child without a key that it moved.
    let pairs = [
        ("connect-looking", "connect"),
        ("connect", "connect-pin"),
        ("connect", "connect-address"),
        ("board-empty", "board"),
        ("board", "board-error"),
        ("board", "board-badges"),
        ("board", "reconnecting"),
        ("board", "server-away"),
        ("board", "search"),
        ("board", "new-task"),
        ("board", "board-project"),
        ("board", "board-query"),
        ("board", "pens"),
        ("pens", "pens-lanes"),
        ("pens", "board-picked"),
        ("board", "list"),
        ("list", "graph"),
        ("stacks", "board-badges"),
        ("board", "task"),
        ("board", "task-beside"),
        ("task", "task-beside"),
        ("task", "task-settled"),
        ("task-streaming", "task-queued"),
        ("task-loading", "task-older"),
        ("task-older", "task-tools"),
        ("task-permission", "task-question"),
    ];
    let ways: Vec<_> = pairs.into_iter().flat_map(|(a, b)| [(a, b), (b, a)]).collect();
    each(&ways, |(before, after)| {
        let mut rt = app(before);
        rt.state = State::default();
        rt.state.passing = true;
        scene_of(after)(&mut rt.state);
        settle(&mut rt);
    });
}

#[test]
fn a_profile_or_a_project_is_what_the_board_shows() {
    let mut rt = app("board");
    assert!(shows(&rt, "Notes on virtual rows") && shows(&rt, "Show diffs with word-level highlights"));
    click(&mut rt, &format!("project/{LAPTOP}/p-notes"));
    assert!(shows(&rt, "Notes on virtual rows") && !shows(&rt, "Show diffs with word-level highlights"));
    click(&mut rt, "profile/Personal");
    assert!(shows(&rt, "New photos on the front page") && !shows(&rt, "Notes on virtual rows"));
    click(&mut rt, "profile/Work");
    assert!(shows(&rt, "Payments API"));
    click(&mut rt, &format!("fold/{STUDIO}/Services"));
    assert!(!shows(&rt, "Payments API"), "its group is folded");
}

#[test]
fn a_badge_opens_the_task_it_names() {
    let mut rt = app("board-badges");
    let on = format!("{}/StackedOn", card("b-7"));
    assert!(element(&rt, &on).accessible_name.is_some_and(|n| n.contains("stacked on HE-6")));
    click(&mut rt, &on);
    assert_eq!(rt.state.open, Some(task_ref("b-6")), "not the card's own");
}

#[test]
fn a_cards_marks_open_the_pull_request_and_copy_the_branch() {
    let mut rt = app("board-badges");
    click(&mut rt, &format!("{}/pr", card("b-7")));
    assert_eq!(rt.take_url_requests(), ["https://github.com/dire-kiwi/huntaway/pull/7"]);
    click(&mut rt, &format!("{}/branch", card("b-7")));
    assert_eq!(rt.state.copied.as_ref().map(|(t, _)| t.clone()), Some(task_ref("b-7")));
    assert!(rt.state.open.is_none(), "neither opens the task");
    rt.state.copied.as_mut().unwrap().1 = 0;
    settle(&mut rt);
    assert!(rt.state.copied.is_none(), "it is said for a moment");
}

#[test]
fn a_task_in_review_says_what_is_left_to_merge() {
    let mut rt = app("board-badges");
    rt.state.focused = true;
    let calls = answering(&mut rt, |method| match method {
        "git.mergeWork" => Ok(json!({ "base": "main", "branch": "ok", "worktree": "ok", "commits": 3, "uncommitted": 1 })),
        "board.previewStatus" => Ok(json!({ "up": true, "status": 200 })),
        _ => Ok(Value::Null),
    });
    settle(&mut rt);
    let said = element(&rt, &format!("{}/work", card("b-6"))).accessible_name.unwrap();
    assert_eq!(said, "To merge: 3 commits not on main, 1 file with uncommitted changes");
    let asked = |calls: &Calls| called(calls, "git.mergeWork").len();
    assert_eq!(asked(&calls), 2, "once for each task in review: {:?}", called(&calls, "git.mergeWork"));
    settle(&mut rt);
    assert_eq!(asked(&calls), 2, "and not again at each drawing");
    rt.state.reread(&["git.mergeWork"]);
    settle(&mut rt);
    assert_eq!(asked(&calls), 4);
}

#[test]
fn a_read_that_is_refused_keeps_what_was_known() {
    let mut rt = app("board-badges");
    let refuse = Arc::new(Mutex::new(false));
    let refusing = refuse.clone();
    answering(&mut rt, move |method| match method {
        "git.mergeWork" if *refusing.lock().unwrap() => Err(refused("The host is away.")),
        "git.mergeWork" => Ok(json!({ "base": "main", "branch": "gone", "worktree": "gone", "commits": null, "uncommitted": null })),
        _ => Ok(Value::Null),
    });
    settle(&mut rt);
    assert!(shows(&rt, "branch gone"));
    *refuse.lock().unwrap() = true;
    rt.state.reread(&["git.mergeWork"]);
    settle(&mut rt);
    assert!(shows(&rt, "branch gone"));
}

#[test]
fn news_of_a_task_moves_its_card() {
    let mut rt = app("board");
    agreeing(&mut rt);
    let was = middle(&rt, &card("t-178"));
    // As the client brings it: a newer board, taken at the next poll.
    let mut there = State::default();
    there.board = rt.state.board.clone();
    change(&mut there, "t-178", |t| t.status = Status::Done);
    rt.state.client = Some(Client::fake((*there.board).clone(), |_, _, _| Pending::ready(Ok(Value::Null))));
    assert!(rt.state.sync(scenes::NOW, &mut Tx::at(0.0)));
    settle(&mut rt);
    assert!(middle(&rt, &card("t-178")).0 > was.0 + 500.0, "it is in Done now");
}

#[test]
fn a_card_is_dragged_to_a_column_and_to_a_place_in_it() {
    let mut rt = app("board");
    let calls = agreeing(&mut rt);
    let [x, y, w, _] = element(&rt, &card("t-165")).rect;
    // On the lower half of the first card of In review: after it, and before the next.
    let h = element(&rt, &card("t-165")).rect[3];
    drag(&mut rt, &card("t-170"), (x + w / 2.0, y + h - 6.0));
    let moved = called(&calls, "tasks.update");
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert_eq!((&moved[0]["id"], &moved[0]["patch"]["status"]), (&json!("t-170"), &json!("in_review")));
    let at = moved[0]["patch"]["position"].as_f64().unwrap();
    assert!(at > 22.0 && at < 150.0, "between the two that are there, at {at}");
    assert!(rt.state.open.is_none(), "a drag opens nothing");
}

#[test]
fn a_card_let_go_where_it_was_stays() {
    let mut rt = app("board");
    let calls = agreeing(&mut rt);
    let (x, y) = middle(&rt, &card("t-178"));
    drag(&mut rt, &card("t-178"), (x + 20.0, y + 4.0));
    assert!(methods(&calls).is_empty(), "{:?}", methods(&calls));
}

#[test]
fn a_task_dropped_on_in_progress_starts_its_agent() {
    let mut rt = app("board");
    let calls = agreeing(&mut rt);
    let (x, _) = middle(&rt, &card("t-177"));
    drag(&mut rt, &card("t-178"), (x, SIZE.1 - 80.0));
    settle(&mut rt);
    assert_eq!(called(&calls, "tasks.update")[0]["patch"]["status"], "in_progress");
    assert_eq!(called(&calls, "tasks.send"), [json!({ "id": "t-178", "text": "" })]);
}

#[test]
fn a_task_dropped_on_the_queue_is_ready_for_merge() {
    let mut rt = app("board");
    let calls = agreeing(&mut rt);
    let to = middle(&rt, "board/queue");
    drag(&mut rt, &card("t-165"), to);
    assert_eq!(called(&calls, "tasks.update")[0]["patch"]["status"], json!(QUEUE));
    click(&mut rt, "board/queue");
    assert!(shows(&rt, "Keep model picks when a config is reset"));
}

#[test]
fn a_refused_move_says_why() {
    let mut rt = app("board");
    answering(&mut rt, |_| Err(refused("The host is away.")));
    let to = middle(&rt, "board/queue");
    drag(&mut rt, &card("t-165"), to);
    settle(&mut rt);
    assert!(shows(&rt, "The host is away."));
    click(&mut rt, "board/error/close");
    assert!(!shows(&rt, "The host is away."));
}

#[test]
fn a_move_with_open_todos_asks_first() {
    let mut rt = app("board");
    let calls = agreeing(&mut rt);
    let (x, _) = middle(&rt, &card("t-165"));
    drag(&mut rt, &card(TASK), (x, SIZE.1 - 80.0));
    assert!(shows(&rt, "The todo list isn't complete") && methods(&calls).is_empty());
    click(&mut rt, "held/cancel");
    assert!(rt.state.over.is_none() && methods(&calls).is_empty());
    drag(&mut rt, &card(TASK), (x, SIZE.1 - 80.0));
    click(&mut rt, "held/go");
    let patch = &called(&calls, "tasks.update")[0]["patch"];
    assert_eq!((&patch["status"], &patch["todos_override"]), (&json!("in_review"), &json!(true)));
}

#[test]
fn done_asks_about_work_that_isnt_merged() {
    for (unmerged, asks) in [(true, true), (false, false)] {
        let mut rt = app("board");
        let calls = answering(&mut rt, move |method| Ok(if method == "tasks.unmerged" { json!({ "unmerged": unmerged }) } else { Value::Null }));
        let (x, y) = middle(&rt, &card("t-165"));
        menu_at(&mut rt, x, y);
        assert!(shows(&rt, "Move to"));
        choose(&mut rt, "move", "end/done");
        settle(&mut rt);
        assert_eq!(matches!(rt.state.over, Some(Over::Unmerged(_))), asks);
        if asks {
            assert!(called(&calls, "tasks.update").is_empty());
            click(&mut rt, "unmerged/go");
        }
        let patch = &called(&calls, "tasks.update")[0]["patch"];
        assert_eq!((&patch["status"], &patch["resolution"]), (&json!("done"), &json!("done")));
    }
}

#[test]
fn a_cards_menu_moves_it_and_stars_it() {
    let mut rt = app("card-menu");
    let calls = agreeing(&mut rt);
    choose(&mut rt, "move", "move/Needs attention");
    assert_eq!(called(&calls, "tasks.update")[0]["patch"]["status"], "needs_attention");
    rt.state.over = Some(Over::CardMenu(task_ref("t-170"), [700.0, 300.0]));
    settle(&mut rt);
    click(&mut rt, "star");
    assert_eq!(called(&calls, "tasks.update")[1], json!({ "id": "t-170", "patch": { "starred": true } }));
}

#[test]
fn the_keys_are_the_web_boards() {
    let mut rt = app("board");
    let scope = |rt: &Runtime<State>| rt.state.scope();
    let first = scope(&rt);
    typed(&mut rt, "p");
    let second = scope(&rt);
    assert_ne!(first, second);
    typed(&mut rt, "P");
    assert_eq!(scope(&rt), first);

    typed(&mut rt, "g");
    assert_eq!(rt.state.over, Some(Over::Projects));
    write(&mut rt, "notes");
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(scope(&rt), Some(Scope::Project { host: LAPTOP.into(), id: "p-notes".into() }));
    assert!(rt.state.over.is_none());

    press(&mut rt, Key::Command('k'), Mods { cmd: true, ctrl: true, ..Mods::NONE });
    assert_eq!(rt.state.over, Some(Over::Projects));
    escape(&mut rt);
    assert!(rt.state.over.is_none());

    begin_task(&mut rt);
    assert_eq!(rt.state.over, Some(Over::NewTask));
    assert!(rt.has_focus(), "ready to type");
    typed(&mut rt, "g");
    assert_eq!((rt.state.new_task.description.text.as_str(), &rt.state.over), ("g", &Some(Over::NewTask)), "typed, not a shortcut");
    escape(&mut rt);
    assert!(rt.state.over.is_none());
}

#[test]
fn a_search_is_gone_through_with_the_arrows() {
    let mut rt = app("board");
    typed(&mut rt, "/");
    write(&mut rt, "rune");
    assert!(shows(&rt, "Notes on virtual rows"));
    press(&mut rt, Key::Down, Mods::NONE);
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(rt.state.open, Some(TaskRef { host: LAPTOP.into(), id: "t-12".into() }));
    typed(&mut rt, "z");
    assert!(rt.state.kanban.search.text.is_empty(), "the field has let go of the keys");
    escape(&mut rt);
    typed(&mut rt, "/");
    write(&mut rt, "rune");
    escape(&mut rt);
    assert!(rt.state.kanban.search.text.is_empty() && !rt.has_focus());
}

#[test]
fn a_task_opens_over_the_board_or_beside_it_and_escape_closes_it() {
    let mut rt = app("board");
    click(&mut rt, &card("t-170"));
    assert_eq!(rt.state.open, Some(task_ref("t-170")));
    typed(&mut rt, "c");
    assert!(rt.state.over.is_none(), "the board's keys wait while a task is over it");
    click(&mut rt, "task/size");
    assert!(rt.state.beside);
    click(&mut rt, &card("t-178"));
    assert_eq!(rt.state.open, Some(task_ref("t-178")));
    escape(&mut rt);
    assert!(rt.state.open.is_none());
}

#[test]
fn a_task_in_review_is_seen_once_it_is_open() {
    let mut rt = app("board");
    let calls = agreeing(&mut rt);
    click(&mut rt, &card("t-165"));
    settle(&mut rt);
    assert_eq!(called(&calls, "tasks.update"), [json!({ "id": "t-165", "patch": { "review_unread": false } })]);
}

#[test]
fn a_permission_is_answered_once() {
    for (what, decision) in [("allow", "allow"), ("always", "allow_always"), ("deny", "deny")] {
        let mut rt = app("task-permission");
        let calls = agreeing(&mut rt);
        click(&mut rt, &format!("q-1/{what}"));
        for again in ["q-1/allow", "q-1/deny"] {
            let _busy = rt.try_click(again);
        }
        assert_eq!(called(&calls, "permissions.answer"), [json!({ "id": "q-1", "answer": { "decision": decision } })]);
    }
    let mut rt = app("task-permission");
    answering(&mut rt, |_| Err(refused("It was answered already.")));
    click(&mut rt, "q-1/allow");
    settle(&mut rt);
    assert!(shows(&rt, "It was answered already."));
}

#[test]
fn a_card_says_how_long_its_agent_has_run_and_that_it_is_starred() {
    let mut rt = app("board");
    // It needs attention, and its agent runs on.
    assert!(shows(&rt, "8m 00s"));
    assert!(!shown(&rt).iter().any(|e| e.label.as_deref() == Some("Starred")));
    change(&mut rt.state, "t-170", |t| t.starred = true);
    settle(&mut rt);
    // Its card, and the section of the sidebar with its line.
    assert_eq!(shown(&rt).iter().filter(|e| e.label.as_deref() == Some("Starred")).count(), 3);
}

#[test]
fn questions_are_answered_with_the_digits_or_the_mouse() {
    let mut rt = app("task-question");
    let calls = agreeing(&mut rt);
    assert!(element(&rt, "q-2/send").disabled);
    typed(&mut rt, "2");
    typed(&mut rt, "1");
    click(&mut rt, "q-2/abi/x86_64");
    click(&mut rt, "q-2/spring/own");
    write(&mut rt, "A bounce");
    typed(&mut rt, "1");
    click(&mut rt, "q-2/send");
    assert_eq!(called(&calls, "permissions.answer")[0]["answer"], json!({ "decision": "allow", "answers": [["A bounce1"], ["arm64", "x86_64"]] }));

    let mut rt = app("task-question");
    let calls = agreeing(&mut rt);
    click(&mut rt, "q-2/dismiss");
    assert_eq!(called(&calls, "permissions.answer")[0]["answer"]["decision"], "deny");
}

#[test]
fn a_single_choice_is_the_answer_itself() {
    let mut rt = app("task-question");
    let calls = agreeing(&mut rt);
    news(&mut rt, |v| Arc::make_mut(&mut v.requests[0]).questions.truncate(1));
    typed(&mut rt, "2");
    assert_eq!(called(&calls, "permissions.answer")[0]["answer"], json!({ "decision": "allow", "answers": [["Fade"]] }));
}

#[test]
fn a_digit_answers_only_a_question_that_is_seen() {
    let mut rt = app("task-question");
    let calls = agreeing(&mut rt);
    news(&mut rt, |v| Arc::make_mut(&mut v.requests[0]).questions.truncate(1));
    let nothing = |rt: &mut Runtime<State>, why: &str| {
        settle(rt);
        typed(rt, "2");
        assert!(called(&calls, "permissions.answer").is_empty(), "{why}");
    };
    rt.state.task.tab = Some(crate::task::Tab::Details);
    nothing(&mut rt, "another tab is shown");
    rt.state.task.tab = Some(crate::task::Tab::Thread);
    rt.state.over = Some(Over::Sort);
    nothing(&mut rt, "a menu is over it");
    rt.state.over = None;
    settle(&mut rt);
    let held = rune::PhysicalInput::Key {
        key: rune::PhysicalKeyCode::Digit2,
        mods: Mods::NONE,
        pressed: true,
        repeat: true,
        text: Some("2".into()),
        consumed_mods: Mods::NONE,
    };
    rt.physical_key_input_with_modifier(held, None, None, None);
    settle(&mut rt);
    assert!(called(&calls, "permissions.answer").is_empty(), "the key is held down from something else");
    typed(&mut rt, "2");
    assert_eq!(called(&calls, "permissions.answer").len(), 1);
}

#[test]
fn a_plan_is_approved_in_a_mode_or_sent_back() {
    let mut rt = app("task-plan");
    let calls = agreeing(&mut rt);
    click(&mut rt, "q-3/modes-trigger");
    click(&mut rt, "mode/acceptEdits");
    click(&mut rt, "q-3/approve");
    assert_eq!(called(&calls, "permissions.answer")[0]["answer"], json!({ "decision": "allow", "mode": "acceptEdits" }));

    let mut rt = app("task-plan");
    let calls = agreeing(&mut rt);
    click(&mut rt, "q-3/keep");
    write(&mut rt, "Tests first");
    press(&mut rt, Key::Enter, Mods { cmd: true, ctrl: true, ..Mods::NONE });
    assert_eq!(called(&calls, "permissions.answer")[0]["answer"], json!({ "decision": "deny", "feedback": "Tests first" }));
}

#[test]
fn a_message_is_sent_queued_or_kept_when_it_fails() {
    let mut rt = app("task-streaming");
    let field = composer::owner(&task_ref(TASK));
    let calls = agreeing(&mut rt);
    click(&mut rt, &field);
    write(&mut rt, "Two lines");
    press(&mut rt, Key::Enter, Mods::SHIFT);
    write(&mut rt, "of it");
    assert!(called(&calls, "tasks.send").is_empty());
    press(&mut rt, Key::Enter, Mods::NONE);
    settle(&mut rt);
    assert_eq!(called(&calls, "tasks.send"), [json!({ "id": TASK, "text": "Two lines\nof it" })]);
    assert_eq!(rt.state.composer.text(&task_ref(TASK)), "");
    write(&mut rt, "Later");
    press(&mut rt, Key::Enter, Mods { alt: true, ..Mods::NONE });
    assert_eq!(called(&calls, "tasks.send")[1], json!({ "id": TASK, "text": "Later", "queue": true }));

    let mut rt = app("task-streaming");
    answering(&mut rt, |_| Err(refused("The host is away.")));
    click(&mut rt, &field);
    write(&mut rt, "Hello");
    click(&mut rt, &format!("{field}/send"));
    settle(&mut rt);
    assert!(shows(&rt, "The host is away."));
    assert_eq!(rt.state.composer.text(&task_ref(TASK)), "Hello");
}

#[test]
fn the_agent_is_stopped_and_a_queued_message_comes_back() {
    let mut rt = app("task-queued");
    let field = composer::owner(&task_ref(TASK));
    // What the host dropped has grown since this app heard of it.
    let calls = answering(&mut rt, |_| Ok(json!({ "queued_message": "Check it in light mode too.\n\nAnd in a small window." })));
    click(&mut rt, &format!("{field}/stop"));
    assert_eq!(called(&calls, "tasks.stop"), [json!({ "id": TASK })]);
    click(&mut rt, &format!("{field}/unqueue"));
    assert_eq!(called(&calls, "tasks.dropQueued"), [json!({ "id": TASK })]);
    assert_eq!(rt.state.composer.text(&task_ref(TASK)), "Check it in light mode too.\n\nAnd in a small window.");

    // The agent was given it just before: it doesn't come back to be sent twice.
    let mut rt = app("task-queued");
    answering(&mut rt, |_| Ok(json!({ "queued_message": null })));
    click(&mut rt, &format!("{field}/unqueue"));
    settle(&mut rt);
    assert_eq!(rt.state.composer.text(&task_ref(TASK)), "");
}

#[test]
fn shift_tab_changes_what_the_agent_may_do() {
    let mut rt = app("task-streaming");
    let calls = agreeing(&mut rt);
    click(&mut rt, &composer::owner(&task_ref(TASK)));
    press(&mut rt, Key::Tab, Mods::SHIFT);
    assert_eq!(called(&calls, "tasks.update")[0]["patch"], json!({ "permission_mode": "acceptEdits" }));
}

#[test]
fn a_reply_that_streams_in_keeps_the_threads_foot_in_sight() {
    let mut rt = app("task-streaming");
    let view = |rt: &mut Runtime<State>, said: String| news(rt, |v| v.preview = Some(said));
    let mut said = String::from("It starts");
    for line in 0..40 {
        said += &format!("\n\nand goes on, {line}");
        view(&mut rt, said.clone());
    }
    assert!(shows(&rt, "and goes on, 39") && !shows(&rt, "Start working on this task."));
    // Read further up, it stays where it is read.
    let (x, y) = middle(&rt, &thread::list_key(&task_ref(TASK)));
    for _ in 0..10 {
        rt.wheel(x, y, 200.0);
        rt.frame(1.0 / 60.0);
    }
    settle(&mut rt);
    let read = |rt: &Runtime<State>| {
        shown(rt)
            .into_iter()
            .filter(|e| e.path.contains("thread/"))
            .filter_map(|e| e.text.map(|t| (t, e.rect[1])))
            .find(|(t, y)| *y > 200.0 && !t.contains("goes on"))
    };
    let was = read(&rt);
    assert!(was.is_some() && shown(&rt).iter().any(|e| e.key.as_deref() == Some("thread/latest")), "{was:?}");
    view(&mut rt, said + "\n\nand on");
    assert_eq!(read(&rt), was);
    // Not with `click`, which takes a scroll to its end before it looks for what to click.
    let (x, y) = middle(&rt, "thread/latest");
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(shows(&rt, "and on"));
}

#[test]
fn what_is_said_is_selected_across_messages_and_copied() {
    let mut rt = app("task-streaming");
    let at = |rt: &Runtime<State>, said: &str| {
        shown(rt).into_iter().rfind(|e| e.text.as_deref().is_some_and(|t| t.contains(said))).map(|e| e.rect).unwrap_or_else(|| panic!("no {said}"))
    };
    let [x, y, _, h] = at(&rt, "Try again");
    let [x2, y2, w2, h2] = at(&rt, "Trying again.");
    rt.pointer_move(x + 1.0, y + h / 2.0);
    rt.pointer_down(x + 1.0, y + h / 2.0);
    for step in 1..=8 {
        let gone = step as f32 / 8.0;
        rt.pointer_move(x + 1.0 + (x2 + w2 - 1.0 - x) * gone, y + h / 2.0 + (y2 + h2 / 2.0 - y) * gone);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x2 + w2 - 1.0, y2 + h2 / 2.0);
    press(&mut rt, Key::Command('c'), Mods { cmd: true, ctrl: true, ..Mods::NONE });
    let copied = rt.take_copy_request().expect("something copied");
    assert!(copied.contains("Try again") && copied.contains("Trying again."), "{:?}", &*copied);
}

#[test]
fn only_what_is_on_screen_is_built_of_a_board_with_thousands_and_of_a_long_thread() {
    let mut rt = app("board");
    scenes::many(&mut rt.state, 10_000);
    settle(&mut rt);
    let cards = |rt: &Runtime<State>| rt.elements().iter().filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("card/"))).count();
    assert!((10..150).contains(&cards(&rt)), "{} cards", cards(&rt));
    let (x, y) = middle(&rt, "column/To do");
    for _ in 0..60 {
        rt.wheel(x, y, -900.0);
        rt.frame(1.0 / 60.0);
    }
    settle(&mut rt);
    assert!((10..150).contains(&cards(&rt)), "{} cards after a scroll", cards(&rt));
    assert!(!shows(&rt, "Task 2 of a board"), "the column scrolled");

    let mut rt = app("task-older");
    news(&mut rt, |v| v.items = scenes::messages(0, 4000));
    let said = |rt: &Runtime<State>| rt.elements().iter().filter(|e| e.text.as_deref().is_some_and(|t| t.starts_with("Message number"))).count();
    assert!((5..200).contains(&said(&rt)), "{} messages", said(&rt));
    assert!(shows(&rt, "Message number 3999."));
}

#[test]
fn older_messages_leave_the_ones_that_are_read_where_they_are() {
    let mut rt = app("task-older");
    let set = |rt: &mut Runtime<State>, from: usize, count: usize| news(rt, |v| v.items = scenes::messages(from, count));
    set(&mut rt, 100, 100);
    let (x, y) = middle(&rt, &thread::list_key(&task_ref(TASK)));
    for _ in 0..60 {
        rt.wheel(x, y, 400.0);
        rt.frame(1.0 / 60.0);
    }
    settle(&mut rt);
    let at = |rt: &Runtime<State>| shown(rt).into_iter().find(|e| e.text.as_deref() == Some("Message number 105.")).map(|e| e.rect[1].round());
    let was = at(&rt);
    assert!(was.is_some());
    set(&mut rt, 0, 200);
    assert_eq!(at(&rt), was);
}

#[test]
fn the_look_is_the_computers_or_as_picked() {
    let mut rt = app("board");
    let dark = |rt: &mut Runtime<State>| {
        settle(rt);
        crate::theme::dark()
    };
    assert!(dark(&mut rt));
    rt.set_system_dark(false);
    assert!(!dark(&mut rt));
    click(&mut rt, "app-menu-trigger");
    click(&mut rt, "look/Dark");
    assert_eq!(rt.state.look, Look::Dark);
    assert!(dark(&mut rt));
}

#[test]
fn a_server_that_something_else_started_is_only_replaced_when_that_is_asked() {
    let mut rt = app("server-away");
    assert!(shows(&rt, "Reconnecting…") && shows(&rt, "Start a server"));
    crate::local::pretend(&mut rt.state, None);
    rt.state.phase = Phase::Board;
    settle(&mut rt);
    assert!(shows(&rt, "Reconnecting…") && !shows(&rt, "Start a server"));
}

#[test]
fn a_board_that_is_away_says_so_and_can_be_left() {
    let mut rt = app("reconnecting");
    assert!(shows(&rt, "Reconnecting…"));
    Arc::make_mut(&mut rt.state.board).sessions.insert(STUDIO.into(), Session::Live);
    settle(&mut rt);
    assert!(!shows(&rt, "Reconnecting…"));
    click(&mut rt, "app-menu-trigger");
    click(&mut rt, "disconnect");
    click(&mut rt, "disconnect/go");
    assert_eq!((&rt.state.phase, rt.state.client.is_none()), (&Phase::Connect, true));
    assert!(shows(&rt, "Connect a board"));
}

#[test]
fn cards_that_make_room_are_moved_on_their_own_hosts() {
    let mut rt = app("board");
    // At one place, the laptop's under the studio's.
    for (host, id, made) in [(STUDIO, "t-165", "2026-01-01T00:00:00Z"), (LAPTOP, "t-9", "2026-01-02T00:00:00Z")] {
        let board = Arc::make_mut(&mut rt.state.board);
        board.revision += 1;
        let task = Arc::make_mut(board.tasks.get_mut(&(host.to_owned(), id.to_owned())).unwrap());
        (task.position, task.created_at) = (1.0, made.into());
    }
    settle(&mut rt);
    let calls = agreeing(&mut rt);
    let [x, y, w, h] = element(&rt, &card("t-165")).rect;
    drag(&mut rt, &card("t-170"), (x + w / 2.0, y + h - 6.0));
    let calls = calls.lock().unwrap();
    let hosts: Vec<_> =
        calls.iter().filter(|(_, method, _)| method == "tasks.update").map(|(host, _, payload)| (payload["id"].as_str().unwrap(), host.as_str())).collect();
    assert_eq!(hosts, [("t-9", LAPTOP), ("t-170", STUDIO)]);
}

#[test]
fn a_late_word_on_unmerged_work_leaves_what_was_opened_since() {
    for unmerged in [false, true] {
        let mut rt = app("board");
        let (calls, answer) = answering_late(&mut rt, "tasks.unmerged");
        let (x, y) = middle(&rt, &card("t-165"));
        menu_at(&mut rt, x, y);
        choose(&mut rt, "move", "end/done");
        begin_task(&mut rt);
        write(&mut rt, "Write the notes");
        answer.send(Ok(json!({ "unmerged": unmerged }))).unwrap();
        settle(&mut rt);
        assert_eq!((&rt.state.over, rt.state.new_task.description.text.as_str()), (&Some(Over::NewTask), "Write the notes"));
        assert_eq!(called(&calls, "tasks.update").len(), usize::from(!unmerged));
        // The question comes once the dialog is out of its way.
        click(&mut rt, "new/cancel");
        assert_eq!(shows(&rt, "Move to Done without merging?"), unmerged);
        if unmerged {
            click(&mut rt, "unmerged/go");
            assert_eq!(called(&calls, "tasks.update")[0]["patch"]["status"], "done");
            assert!(!shows(&rt, "Move to Done without merging?"));
        }
    }
}

#[test]
fn a_task_ready_for_merge_can_be_taken_back() {
    let row = format!("queue/{STUDIO}/t-160");
    let mut rt = app("queue");
    let calls = agreeing(&mut rt);
    let (x, y) = middle(&rt, &row);
    menu_at(&mut rt, x, y);
    choose(&mut rt, "move", "move/In review");
    assert_eq!(called(&calls, "tasks.update")[0]["patch"]["status"], "in_review");

    let mut rt = app("queue");
    let calls = agreeing(&mut rt);
    let (x, _) = middle(&rt, &card("t-178"));
    drag(&mut rt, &row, (x, SIZE.1 - 80.0));
    let moved = &called(&calls, "tasks.update")[0];
    assert_eq!((&moved["id"], &moved["patch"]["status"]), (&json!("t-160"), &json!("todo")));
}

#[test]
fn a_task_that_comes_back_to_review_while_it_is_open_is_seen_again() {
    let mut rt = app("board");
    agreeing(&mut rt);
    click(&mut rt, &card("t-165"));
    settle(&mut rt);
    for (status, unread, told) in [(Status::InReview, false, 0), (Status::InProgress, false, 0), (Status::InReview, true, 1)] {
        change(&mut rt.state, "t-165", |t| (t.status, t.review_unread) = (status, unread));
        let calls = agreeing(&mut rt);
        for _ in 0..3 {
            settle(&mut rt);
        }
        assert_eq!(called(&calls, "tasks.update").len(), told, "{status:?}");
    }
    // A host that refuses isn't asked over and over.
    let mut rt = app("board");
    let calls = answering(&mut rt, |_| Err(refused("The host is away.")));
    click(&mut rt, &card("t-165"));
    for _ in 0..5 {
        settle(&mut rt);
    }
    assert_eq!(called(&calls, "tasks.update").len(), 1);
}

#[test]
fn a_computer_that_is_off_doesnt_say_the_board_is() {
    let mut rt = app("board");
    let mut session = |host: &str, is: Session| {
        Arc::make_mut(&mut rt.state.board).sessions.insert(host.into(), is);
        settle(&mut rt);
        (shows(&rt, "Reconnecting…"), element(&rt, "connection").label.unwrap())
    };
    assert_eq!(session(LAPTOP, Session::Offline("It is off.".into())), (false, "Connected".into()));
    assert_eq!(session(STUDIO, Session::Offline("It is off.".into())), (true, "Reconnecting…".into()));
}

#[test]
fn a_refused_start_is_said_of_its_own_task() {
    let mut rt = app("board");
    answering(&mut rt, |_| Err(refused("The host is away.")));
    click(&mut rt, &card("t-178"));
    click(&mut rt, "task/start");
    settle(&mut rt);
    assert!(shows(&rt, "The host is away."));
    rt.state.open_task(task_ref("t-179"));
    settle(&mut rt);
    assert!(!shows(&rt, "The host is away.") && !element(&rt, "task/start").disabled);
}

#[test]
fn a_plan_goes_on_in_the_mode_the_thread_has_now() {
    let mut rt = app("task-plan");
    change(&mut rt.state, TASK, |t| t.permission_mode = Some("bypassPermissions".into()));
    settle(&mut rt);
    assert_eq!(element(&rt, "q-3/modes-trigger").label.as_deref(), Some("Mode to continue in: Bypass"));
    change(&mut rt.state, TASK, |t| t.permission_mode = Some("default".into()));
    settle(&mut rt);
    assert_eq!(element(&rt, "q-3/modes-trigger").label.as_deref(), Some("Mode to continue in: Ask"));
    let calls = agreeing(&mut rt);
    click(&mut rt, "q-3/approve");
    assert_eq!(called(&calls, "permissions.answer")[0]["answer"], json!({ "decision": "allow", "mode": "default" }));
}

#[test]
fn a_thread_that_is_opened_again_shows_what_was_settled_meanwhile() {
    let mut rt = app("task-permission");
    agreeing(&mut rt);
    assert!(shown(&rt).iter().any(|e| e.key.as_deref() == Some("q-1/allow")));
    let mut view = (*rt.state.threads[&task_ref(TASK)]).clone();
    let client = rt.state.client.clone().unwrap();
    client.set_thread(STUDIO, "t-170", ThreadView { loaded: true, items: scenes::messages(0, 2), ..ThreadView::default() });
    rt.state.open_task(task_ref("t-170"));
    settle(&mut rt);
    assert!(shows(&rt, "Message number 1."));
    scenes::settle(&mut view);
    client.set_thread(STUDIO, TASK, view);
    rt.state.open_task(task_ref(TASK));
    settle(&mut rt);
    assert!(shows(&rt, "Permission for"));
    assert!(!shown(&rt).iter().any(|e| e.key.as_deref() == Some("q-1/allow")), "it is settled");
}

#[test]
fn enter_starts_a_line_where_several_are_written() {
    let mut rt = app("board");
    let calls = answering(&mut rt, |_| Ok(json!({ "id": "t-new" })));
    begin_task(&mut rt);
    let lines = |rt: &mut Runtime<State>| {
        write(rt, "one");
        press(rt, Key::Enter, Mods::NONE);
        write(rt, "two");
    };
    lines(&mut rt);
    assert_eq!(rt.state.new_task.description.text, "one\ntwo");
    press(&mut rt, Key::Enter, Mods { cmd: true, ctrl: true, ..Mods::NONE });
    assert_eq!(called(&calls, "tasks.create")[0]["task"]["description"], "one\ntwo");

    let mut rt = app("task-plan");
    let calls = agreeing(&mut rt);
    click(&mut rt, "q-3/keep");
    lines(&mut rt);
    assert!(called(&calls, "permissions.answer").is_empty());
    press(&mut rt, Key::Enter, Mods { cmd: true, ctrl: true, ..Mods::NONE });
    assert_eq!(called(&calls, "permissions.answer")[0]["answer"]["feedback"], "one\ntwo");
}

#[test]
fn a_late_question_doesnt_take_the_keys_of_what_is_written() {
    for beside in [false, true] {
        let mut rt = app("board");
        let (calls, answer) = answering_late(&mut rt, "tasks.unmerged");
        let (x, y) = middle(&rt, &card("t-165"));
        menu_at(&mut rt, x, y);
        choose(&mut rt, "move", "end/done");
        rt.state.beside = beside;
        click(&mut rt, &card("t-178"));
        let field = composer::owner(&task_ref("t-178"));
        click(&mut rt, &field);
        write(&mut rt, "Look");
        answer.send(Ok(json!({ "unmerged": true }))).unwrap();
        settle(&mut rt);
        typed(&mut rt, " ");
        write(&mut rt, "here");
        assert_eq!(rt.state.composer.text(&task_ref("t-178")), "Look here");
        assert!(!shows(&rt, "Move to Done without merging?"));
        // It is asked once nothing is written and no task is over the board, and a key that was meant for something else
        // doesn't say yes.
        click(&mut rt, "task/star");
        assert_eq!(shows(&rt, "Move to Done without merging?"), beside);
        if !beside {
            click(&mut rt, "task/close");
            assert!(shows(&rt, "Move to Done without merging?"));
        }
        typed(&mut rt, " ");
        assert!(!shows(&rt, "Move to Done without merging?"));
        assert_eq!(called(&calls, "tasks.update"), [json!({ "id": "t-178", "patch": { "starred": true } })]);
    }
}

const UNMERGED: &str = "Move to Done without merging?";

/// Marks a card done from its menu.
fn finish(rt: &mut Runtime<State>, id: &str) {
    let (x, y) = middle(rt, &card(id));
    menu_at(rt, x, y);
    choose(rt, "move", "end/done");
}

fn unmerged() -> Result<Value, CallError> {
    Ok(json!({ "unmerged": true }))
}

/// t-165 was marked done, the host has just said that it isn't merged, and "Look" is written to t-178 beside the board.
fn a_question_waits() -> (Runtime<State>, Calls) {
    let mut rt = app("board");
    let (calls, answer) = answering_late(&mut rt, "tasks.unmerged");
    finish(&mut rt, "t-165");
    rt.state.beside = true;
    click(&mut rt, &card("t-178"));
    click(&mut rt, &composer::owner(&task_ref("t-178")));
    write(&mut rt, "Look");
    answer.send(unmerged()).unwrap();
    settle(&mut rt);
    assert!(rt.state.over.is_none());
    (rt, calls)
}

#[test]
fn a_late_question_doesnt_break_off_a_click_or_a_drag() {
    let (mut rt, calls) = a_question_waits();
    let (x, y) = middle(&rt, &format!("{}/send", composer::owner(&task_ref("t-178"))));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    // As long as a hand holds it.
    settle(&mut rt);
    assert!(rt.state.over.is_none(), "the button is held");
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert_eq!(called(&calls, "tasks.send"), [json!({ "id": "t-178", "text": "Look" })]);
    assert!(shows(&rt, UNMERGED), "it comes once the click is done");

    let (mut rt, calls) = a_question_waits();
    let (from_x, from_y) = middle(&rt, &card("t-178"));
    let (x, y) = middle(&rt, &card(TASK));
    rt.pointer_move(from_x, from_y);
    rt.pointer_down(from_x, from_y);
    for step in 1..=10 {
        let gone = step as f32 / 10.0;
        rt.pointer_move(from_x + (x - from_x) * gone, from_y + (y - from_y) * gone);
        settle(&mut rt);
        assert!(rt.state.over.is_none(), "the card is dragged");
    }
    rt.pointer_up(x, y);
    settle(&mut rt);
    let moved = called(&calls, "tasks.update");
    assert_eq!((&moved[0]["id"], &moved[0]["patch"]["status"]), (&json!("t-178"), &json!("in_progress")));
    assert!(shows(&rt, UNMERGED));
}

#[test]
fn a_late_question_doesnt_come_over_a_fields_own_menu() {
    let (mut rt, calls) = a_question_waits();
    let (x, y) = middle(&rt, &composer::owner(&task_ref("t-178")));
    menu_at(&mut rt, x, y);
    assert!(rt.state.popup.is_some() && rt.state.over.is_none());
    let (x, y) = {
        let item = shown(&rt).into_iter().find(|e| e.text.as_deref() == Some("Select All")).expect("the field's menu");
        (item.rect[0] + item.rect[2] / 2.0, item.rect[1] + item.rect[3] / 2.0)
    };
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    settle(&mut rt);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(rt.state.popup.is_none() && rt.state.over.is_none());
    write(&mut rt, "All of it");
    assert_eq!(rt.state.composer.text(&task_ref("t-178")), "All of it", "it was selected, and the field has the focus");
    // The move wasn't lost: it is asked about once the field is left.
    click(&mut rt, "task/close");
    assert!(shows(&rt, UNMERGED));
    click(&mut rt, "unmerged/go");
    assert_eq!(called(&calls, "tasks.update")[0]["patch"]["status"], "done");
}

/// Takes the task off the board, as another client of it would.
fn delete(rt: &mut Runtime<State>, id: &str) {
    let board = Arc::make_mut(&mut rt.state.board);
    board.revision += 1;
    board.tasks.remove(&(STUDIO.to_owned(), id.to_owned())).unwrap();
}

#[test]
fn a_task_that_is_gone_isnt_asked_about() {
    // While its question waits behind another task, and while it is asked.
    for asked in [false, true] {
        let mut rt = app("board");
        let (_, answer) = answering_late(&mut rt, "tasks.unmerged");
        finish(&mut rt, "t-165");
        if !asked {
            click(&mut rt, &card("t-178"));
        }
        answer.send(unmerged()).unwrap();
        settle(&mut rt);
        assert_eq!(shows(&rt, UNMERGED), asked);
        delete(&mut rt, "t-165");
        agreeing(&mut rt);
        settle(&mut rt);
        if !asked {
            click(&mut rt, "task/close");
        }
        assert_eq!(rt.state.over, None);
        typed(&mut rt, "c");
        assert_eq!(rt.state.over, Some(Over::NewTask), "the keys are the board's");
    }
}

#[test]
fn a_task_that_was_moved_since_isnt_asked_about() {
    for to in [Status::Done, QUEUE] {
        let mut rt = app("board");
        let (_, answer) = answering_late(&mut rt, "tasks.unmerged");
        finish(&mut rt, "t-165");
        click(&mut rt, &card("t-178"));
        answer.send(unmerged()).unwrap();
        settle(&mut rt);
        change(&mut rt.state, "t-165", |t| t.status = to);
        let calls = agreeing(&mut rt);
        settle(&mut rt);
        click(&mut rt, "task/close");
        assert!(rt.state.over.is_none() && called(&calls, "tasks.update").is_empty(), "{to:?}");
    }
    // It is moved to Done elsewhere while it is asked about, or while the host is still to answer.
    for (says, asked) in [(true, true), (true, false), (false, false)] {
        let mut rt = app("board");
        let (_, answer) = answering_late(&mut rt, "tasks.unmerged");
        finish(&mut rt, "t-165");
        let answers = || answer.send(Ok(json!({ "unmerged": says }))).unwrap();
        if asked {
            answers();
            settle(&mut rt);
            assert!(shows(&rt, UNMERGED));
        }
        change(&mut rt.state, "t-165", |t| t.status = Status::Done);
        let calls = agreeing(&mut rt);
        settle(&mut rt);
        if !asked {
            answers();
            settle(&mut rt);
        }
        assert!(rt.state.over.is_none() && called(&calls, "tasks.update").is_empty(), "{says} {asked}");
    }
}

#[test]
fn a_task_is_asked_about_once_for_its_last_move() {
    let mut rt = app("board");
    let (calls, [first, second]) = answering_each_late(&mut rt, "tasks.unmerged");
    finish(&mut rt, "t-165");
    finish(&mut rt, "t-165");
    for answer in [first, second] {
        answer.send(unmerged()).unwrap();
        settle(&mut rt);
    }
    click(&mut rt, "unmerged/cancel");
    assert_eq!(rt.state.over, None);
    assert!(called(&calls, "tasks.update").is_empty());

    // Moved somewhere else before the host answers: it stays there, whatever the answer.
    for says in [false, true] {
        let mut rt = app("board");
        let (calls, answer) = answering_late(&mut rt, "tasks.unmerged");
        finish(&mut rt, "t-165");
        let (x, y) = middle(&rt, &card("t-165"));
        menu_at(&mut rt, x, y);
        choose(&mut rt, "move", "move/Needs attention");
        answer.send(Ok(json!({ "unmerged": says }))).unwrap();
        settle(&mut rt);
        assert_eq!(rt.state.over, None);
        let moved = called(&calls, "tasks.update");
        assert_eq!((moved.len(), &moved[0]["patch"]["status"]), (1, &json!("needs_attention")));
    }

    // Two tasks are both asked about.
    let mut rt = app("board");
    let (_, answers) = answering_each_late::<2>(&mut rt, "tasks.unmerged");
    for id in ["t-165", "t-170"] {
        finish(&mut rt, id);
    }
    for answer in answers {
        answer.send(unmerged()).unwrap();
    }
    settle(&mut rt);
    for id in ["t-165", "t-170"] {
        assert!(matches!(&rt.state.over, Some(Over::Unmerged(asked)) if asked.to.task == task_ref(id)), "{id}");
        click(&mut rt, "unmerged/cancel");
    }
    assert_eq!(rt.state.over, None);
}

#[test]
fn a_permission_says_which_server_a_tool_is_on() {
    let rt = app("task-permission-server");
    let whole = "mcp__outside_mail__send";
    assert!(shown(&rt).iter().any(|e| e.text.as_deref() == Some(whole)));
    assert!(shown(&rt).iter().any(|e| e.label.as_deref() == Some(&format!("Permission for {whole}"))));
    assert_eq!(element(&rt, "q-1/always").label, Some(format!("Always allow {whole} for this thread")));

    // However long the name is, its card holds it, and says all of it.
    let mut rt = app("task-permission-server");
    news(&mut rt, |view| Arc::make_mut(&mut view.requests[0]).name = "send_a_message_to_everyone_on_the_list_and_wait_for_their_answers".into());
    rt.state.beside = true;
    settle(&mut rt);
    let end = |e: ElementInfo| e.rect[0] + e.rect[2];
    let edge = end(element(&rt, "composer"));
    let named = shown(&rt).into_iter().find(|e| e.text.as_deref().is_some_and(|t| t.starts_with(whole))).unwrap();
    assert!(named.rect[3] > 30.0, "it goes on on more lines");
    assert!(end(named) <= edge && end(element(&rt, "q-1/always")) <= edge);
}

#[test]
fn a_refused_change_is_said_in_the_task_that_is_open() {
    let mut rt = app("task");
    answering(&mut rt, |_| Err(refused("The host is away.")));
    click(&mut rt, &composer::owner(&task_ref(TASK)));
    press(&mut rt, Key::Tab, Mods { shift: true, ..Mods::NONE });
    assert_eq!(element(&rt, "task/refused").rect[0], element(&rt, "task/header").rect[0]);
    assert!(shows(&rt, "The host is away.") && rt.state.kanban.error.is_none());
    click(&mut rt, "task/refused/close");
    assert!(!shows(&rt, "The host is away."));
    click(&mut rt, "task/star");
    assert!(shows(&rt, "The host is away."));
    agreeing(&mut rt);
    click(&mut rt, "task/star");
    assert!(!shows(&rt, "The host is away."), "it went well this time");
}

#[test]
fn a_review_isnt_read_in_a_window_nobody_looks_at() {
    let mut rt = app("board");
    let calls = agreeing(&mut rt);
    rt.window_focus(false);
    settle(&mut rt);
    rt.state.open_task(task_ref("t-165"));
    settle(&mut rt);
    assert!(called(&calls, "tasks.update").is_empty());
    rt.window_focus(true);
    settle(&mut rt);
    assert_eq!(called(&calls, "tasks.update"), [json!({ "id": "t-165", "patch": { "review_unread": false } })]);
    rt.state.leave_board();
    assert!(rt.state.focused, "it is still this window");
}

#[test]
fn a_task_that_is_opened_isnt_under_what_was_searched_for() {
    let mut rt = app("search");
    agreeing(&mut rt);
    let found = |rt: &Runtime<State>| shown(rt).iter().any(|e| e.key.as_deref() == Some("board/found"));
    assert!(found(&rt));
    click(&mut rt, &card("t-178"));
    assert_eq!((found(&rt), &rt.state.open), (false, &Some(task_ref("t-178"))));
}

#[test]
fn a_handed_board_that_cant_be_used_never_leads_to_the_kept_one() {
    for link in ["", "  ", "/?token=", "ftp://127.0.0.1"] {
        let why = crate::handed(link.as_ref());
        assert!(why.is_err(), "{link:?}");
        let mut rt = crate::app().headless_runtime(SIZE, Env::new(true, 1.0));
        rt.state.begin_with(why);
        settle(&mut rt);
        assert_eq!((rt.state.phase, rt.state.client.is_none(), rt.state.passing), (Phase::Connect, true, true));
        assert!(shows(&rt, "HUNTAWAY_BOARD has no board's link in it."));
    }
    assert_eq!(crate::handed("http://127.0.0.1:4000/?token=abc".as_ref()).unwrap().token, "abc");
}

/// Runs the app's frames, each after a wake of the client's, until `there`.
fn until(rt: &mut Runtime<State>, wakes: &Receiver<()>, what: &str, mut there: impl FnMut(&mut Runtime<State>) -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        settle(rt);
        if there(rt) {
            return;
        }
        let left = end.saturating_duration_since(Instant::now());
        // Now and then also without a wake: what a frame does isn't always the client's news.
        assert!(!left.is_zero(), "no {what} in a minute: {:?}", shown(rt).into_iter().filter_map(|e| e.text).collect::<Vec<_>>());
        let _woken = wakes.recv_timeout(left.min(Duration::from_millis(200)));
    }
}

/// With `HUNTAWAY_DESKTOP_DIR`, `HUNTAWAY_DATA_DIR`, `HUNTAWAY_PORT` and `HUNTAWAY_SERVER_BIN` of its own: the places it
/// has without them are a real board's.
#[test]
#[ignore = "starts a server"]
fn this_computers_server_is_started_and_stopped() {
    let place = crate::local::place::Place::here().expect("a home");
    let scratch = std::env::temp_dir();
    assert!(place.data.starts_with(&scratch) && place.config.starts_with(&scratch) && place.port != crate::local::place::PORT, "that is a real board");
    let mut rt = app("connect");
    let (tx, wakes) = channel();
    rt.state.waker = Some(Arc::new(move || tx.send(()).unwrap_or_default()));
    (rt.state.launched, rt.state.passing) = (true, true);
    rt.state.connect.here = crate::local::offer(&rt.state);
    settle(&mut rt);
    click(&mut rt, "local/use");
    assert!(shows(&rt, "Huntaway"));
    until(&mut rt, &wakes, "board", |rt| rt.state.phase == Phase::Board && rt.state.board.loaded);
    assert!(rt.state.is_here() && std::net::TcpStream::connect(("127.0.0.1", place.port)).is_ok());
    let (tell, told) = channel();
    crate::local::release(&mut rt.state, move || tell.send(()).unwrap_or_default());
    assert!(told.recv_timeout(Duration::from_secs(20)).is_ok());
    assert!(std::net::TcpStream::connect(("127.0.0.1", place.port)).is_err(), "it still listens");
}

/// `eval "$(scripts/test-server.sh --seed --demo --fake-claude)"`, then
/// `HUNTAWAY_TEST_PIN=$(huntaway rpc hub.devices.startPairing | jq -r .pin) cargo test -p huntaway-desktop real_board -- --ignored`.
#[test]
#[ignore = "needs a test server with the fake agent and a PIN from it"]
fn a_real_board_is_used_and_forgotten() {
    let env = |name: &str| std::env::var(format!("HUNTAWAY_TEST_{name}")).expect(name);
    let mut rt = app("connect");
    let (tx, wakes) = channel();
    rt.state.waker = Some(Arc::new(move || tx.send(()).unwrap_or_default()));
    click(&mut rt, "connect/link");
    write(&mut rt, &env("URL"));
    click(&mut rt, "connect/secret");
    write(&mut rt, &env("PIN"));
    click(&mut rt, "connect/go");
    until(&mut rt, &wakes, "board", |rt| rt.state.board.loaded && rt.state.board.projects.iter().any(|p| p.id == env("PROJECT")));
    let host = rt.state.board.projects.iter().find(|p| p.id == env("PROJECT")).unwrap().host_id.clone();
    click(&mut rt, "profile/test");
    click(&mut rt, &format!("project/{host}/{}", env("PROJECT")));

    // Another client of the same board makes the tasks and changes one, as someone at the web board would.
    let other = Client::connect(rt.state.link.clone(), Arc::new(|| {}));
    let ask = |method: &str, payload: Value| -> Value {
        let mut pending = other.call(&host, method, payload);
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(answer) = pending.take() {
                return answer.unwrap_or_else(|why| panic!("{method}: {}", why.text));
            }
            assert!(Instant::now() < end, "{method} isn't answered");
            std::thread::yield_now();
        }
    };
    let make = |title: &str, says: &str| {
        let made =
            ask("tasks.create", json!({ "task": { "project_id": env("PROJECT"), "title": title, "description": says, "status": "todo", "start": true } }));
        TaskRef { host: host.clone(), id: made["id"].as_str().expect("the new task's id").to_owned() }
    };
    let status = |rt: &Runtime<State>, t: &TaskRef| rt.state.task(t).map(|t| t.status);
    let card = |t: &TaskRef| format!("card/{}/{}", t.host, t.id);
    let waiting = |t: &TaskRef, kind: &'static str| {
        let t = t.clone();
        move |rt: &mut Runtime<State>| {
            rt.state.threads.get(&t).is_some_and(|v| v.requests.iter().any(|r| r.kind_of == kind && huntaway_client::logic::thread::is_open(r)))
        }
    };
    let pressable = |rt: &Runtime<State>, end: &str| shown(rt).into_iter().filter_map(|e| e.key).find(|k| k.ends_with(end));

    // A plain reply: its card comes by itself, and its thread takes a message.
    let plain = make("Say hello to the desktop", "Say hello");
    until(&mut rt, &wakes, "the new card", |rt| status(rt, &plain) == Some(Status::InReview) && rt.find(&card(&plain)).is_some());
    ask("tasks.update", json!({ "id": plain.id, "patch": { "title": "Renamed elsewhere" } }));
    until(&mut rt, &wakes, "the new title", |rt| shows(rt, "Renamed elsewhere"));
    click(&mut rt, &card(&plain));
    until(&mut rt, &wakes, "thread", |rt| rt.state.threads.get(&plain).is_some_and(|t| t.items.len() > 1));
    click(&mut rt, &composer::owner(&plain));
    write(&mut rt, "And once more");
    press(&mut rt, Key::Enter, Mods::NONE);
    until(&mut rt, &wakes, "the agent's reply", |rt| shows(rt, "Fake reply to: And once more"));
    escape(&mut rt);
    if rt.state.open.is_some() {
        escape(&mut rt);
    }

    // Moved to Backlog by its menu, and seen there by the other client.
    let (x, y) = middle(&rt, &card(&plain));
    menu_at(&mut rt, x, y);
    choose(&mut rt, "move", "move/To do");
    until(&mut rt, &wakes, "the move", |rt| status(rt, &plain) == Some(Status::Todo));
    // The card is there before the host has said yes.
    until(&mut rt, &wakes, "the move on the board", |_| ask("tasks.get", json!({ "id": plain.id }))["status"] == "todo");

    // A permission, a question and a plan, each answered in its thread.
    let permission = make("Ask me for permission", "fake-ask-permission");
    let question = make("Ask me a question", "fake-ask-question");
    let plan = make("Ask me about a plan", "fake-ask-plan");
    for (task, kind) in [(&permission, "permission"), (&question, "question"), (&plan, "plan")] {
        until(&mut rt, &wakes, kind, |rt| status(rt, task) == Some(Status::NeedsAttention));
        rt.state.open_task(task.clone());
        until(&mut rt, &wakes, kind, waiting(task, kind));
        match kind {
            "permission" => {
                let allow = pressable(&rt, "/allow").expect("Allow");
                click(&mut rt, &allow);
            }
            "question" => typed(&mut rt, "1"),
            _ => {
                let approve = pressable(&rt, "/approve").expect("Approve");
                click(&mut rt, &approve);
            }
        }
        let open = waiting(task, kind);
        until(&mut rt, &wakes, "the end of its turn", |rt| !open(rt) && rt.state.task(task).is_some_and(|t| !t.running));
        if rt.has_focus() {
            escape(&mut rt);
        }
        if rt.state.open.is_some() {
            escape(&mut rt);
        }
    }

    // A form in a reply, whose button the agent answers by drawing it again.
    let form = make("Show me a form", "fake-a2ui");
    until(&mut rt, &wakes, "the form's task", |rt| rt.state.task(&form).is_some());
    rt.state.open_task(form);
    until(&mut rt, &wakes, "the form", |rt| shows(rt, "Name the task"));
    let button = shown(&rt).into_iter().find(|e| e.accessible_name.as_deref() == Some("Save") && e.role == "button");
    click(&mut rt, &button.and_then(|e| e.key).expect("Save"));
    until(&mut rt, &wakes, "what came of it", |rt| shows(rt, "Interactive reply updated below") && shows(rt, r#"Got {"name":"save""#));
    assert!(shows(&rt, "Clicked “Save”"));
    escape(&mut rt);

    click(&mut rt, "app-menu-trigger");
    click(&mut rt, "disconnect");
    click(&mut rt, "disconnect/go");
    assert_eq!((&rt.state.phase, rt.state.client.is_none()), (&Phase::Connect, true));
}

/// Clicks, Escapes, words and keys at random times, most of them before the last thing has come to rest.
#[test]
fn a_hurried_hand_breaks_nothing() {
    let env = |name: &str, or: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
    let seeds: Vec<_> = (env("HURRY_SEED", 1)..env("HURRY_SEED", 1) + env("HURRY_RUNS", 10)).collect();
    each(&seeds, |&seed| {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut random = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 16) as usize % below.max(1)
        };
        let starts = ["board", "task", "task-beside", "card-menu", "new-task", "pens", "pens-lanes", "stacks", "graph", "list-badges"];
        let mut rt = app(starts[random(starts.len())]);
        answering(&mut rt, |_| Ok(json!({ "id": "t-new" })));
        let mut done = Vec::new();
        for _ in 0..60 {
            let what = match random(12) {
                0 | 1 => {
                    rt.key(KeyEvent { key: Key::Escape, mods: Mods::NONE });
                    "escape".into()
                }
                2 | 3 => {
                    let key = ["g", "p", "c", "/", "1", "2"][random(6)];
                    rt.key(KeyEvent { key: Key::Text(key.into()), mods: Mods::NONE });
                    format!("key {key}")
                }
                _ => {
                    let on: Vec<_> = rt.elements().into_iter().filter(clickable).collect();
                    if on.is_empty() {
                        continue;
                    }
                    let e = &on[random(on.len())];
                    let (x, y) = (e.rect[0] + e.rect[2] / 2.0, e.rect[1] + e.rect[3] / 2.0);
                    rt.pointer_move(x, y);
                    rt.pointer_down(x, y);
                    rt.pointer_up(x, y);
                    format!("click {}", e.key.clone().unwrap_or_default())
                }
            };
            let frames = [1, 2, 5, 12, 40, 90][random(6)];
            done.push(format!("{what} +{frames}"));
            if std::env::var_os("HURRY_LOG").is_some() {
                eprintln!("{seed}: {}", done.last().unwrap());
            }
            for _ in 0..frames {
                rt.frame(1.0 / 60.0);
            }
        }
        rt.pointer_move(SIZE.0 - 1.0, SIZE.1 - 1.0);
        let drawn = at_rest(&mut rt);
        let mut fresh = app("starting");
        std::mem::swap(&mut rt.state, &mut fresh.state);
        assert_eq!(drawn, at_rest(&mut fresh), "seed {seed} drew what a new start doesn't, after {done:?}");
    });
}

/// What is in the window once nothing moves: each element's path and text. Not where, which how far it was scrolled says.
fn at_rest(rt: &mut Runtime<State>) -> Vec<String> {
    for _ in 0..4 {
        settle(rt);
    }
    shown(rt).into_iter().filter(|e| !e.path.contains("/rows/")).map(|e| format!("{} {}", e.path, e.text.unwrap_or_default())).collect()
}

/// What a hurried hand may click: not what would open a browser on the computer that runs the test.
fn clickable(e: &ElementInfo) -> bool {
    let says = |t: &Option<String>| t.as_deref().is_some_and(|t| ["http", "PR", "#"].iter().any(|w| t.contains(w)));
    let ours = matches!(e.role, "button" | "tab" | "switch" | "radio" | "checkbox" | "menuitem" | "menuitemradio" | "textbox" | "textinput");
    let [x, y, w, h] = e.rect;
    let inside = x >= 0.0 && y >= 0.0 && x + w <= SIZE.0 && y + h <= SIZE.1;
    ours && inside && !e.exiting && !says(&e.accessible_name) && !says(&e.text) && !says(&e.label) && e.key.as_deref() != Some("task/pr")
}

/// The cards that are shown, by their tasks' ids, in the order they stand in.
fn cards(rt: &Runtime<State>) -> Vec<String> {
    let ids = shown(rt).into_iter().filter_map(|e| e.key?.strip_prefix("card/")?.split_once('/').map(|(_, id)| id.to_owned()));
    ids.filter(|id| !id.contains('/')).collect()
}

fn patches(calls: &Calls) -> Vec<(String, Value)> {
    called(calls, "tasks.update").iter().map(|c| (c["id"].as_str().unwrap().to_owned(), c["patch"].clone())).collect()
}

fn hold(rt: &mut Runtime<State>, key: &str) {
    rt.physical_input(rune::PhysicalInput::Modifiers(Mods { cmd: true, ..Mods::NONE }));
    click(rt, key);
    rt.physical_input(rune::PhysicalInput::Modifiers(Mods::NONE));
}

#[test]
fn a_filter_leaves_the_tasks_it_names_until_it_is_cleared() {
    let mut rt = app("board");
    click(&mut rt, "board/filter");
    click(&mut rt, "filter/In review");
    click(&mut rt, "filter/Has a pull request");
    escape(&mut rt);
    assert_eq!(cards(&rt), ["t-165"]);
    assert!(shows(&rt, "1 of 13 tasks"));
    click(&mut rt, &format!("project/{STUDIO}/p-he"));
    assert!(cards(&rt).len() > 1, "each board has a filter of its own");
    click(&mut rt, "profile/Work");
    assert_eq!(cards(&rt), ["t-165"], "and keeps it");
    click(&mut rt, "chips/clear");
    assert!(cards(&rt).len() > 5);
}

#[test]
fn a_sorted_board_takes_a_card_to_a_column_and_to_no_place_in_it() {
    let mut rt = app("board");
    let calls = agreeing(&mut rt);
    click(&mut rt, "board/sort");
    click(&mut rt, "sort/title");
    assert!(middle(&rt, &card("t-179")).1 < middle(&rt, &card("t-178")).1);
    let [x, y, w, h] = element(&rt, &card("t-165")).rect;
    drag(&mut rt, &card("t-170"), (x + w / 2.0, y + h - 6.0));
    let moved = &patches(&calls)[0];
    assert_eq!((moved.0.as_str(), &moved.1["status"]), ("t-170", &json!("in_review")));
    let last = rt.state.board.tasks.values().filter(|t| t.status == Status::InReview).map(|t| t.position).fold(0.0, f64::max);
    assert!(moved.1["position"].as_f64().unwrap() > last || rt.state.prefs.sort.id() == "title", "at its end");
    drag(&mut rt, &card("t-179"), (x, y + 400.0));
    let to = middle(&rt, &card("t-178"));
    drag(&mut rt, &card("t-178"), (to.0, to.1 + 300.0));
    assert_eq!(patches(&calls).len(), 2, "one that stays in its column isn't moved");
}

#[test]
fn the_list_and_the_graph_show_the_same_tasks() {
    let mut rt = app("board");
    click(&mut rt, "view/List");
    assert!(!cards(&rt).contains(&"t-14".to_owned()), "the backlog is folded");
    click(&mut rt, "list/Backlog");
    assert!(cards(&rt).contains(&"t-14".to_owned()));
    click(&mut rt, &card("t-165"));
    assert_eq!(rt.state.open, Some(task_ref("t-165")));
    let mut rt = app("graph");
    click(&mut rt, &format!("node/{STUDIO}/b-7"));
    assert_eq!(rt.state.open, Some(task_ref("b-7")));
}

#[test]
fn an_archived_task_comes_back_as_it_is_opened_and_moved() {
    let mut rt = app("list-badges");
    change(&mut rt.state, "b-9", |t| t.done_at = Some(huntaway_client::logic::board::iso(scenes::NOW - 9 * 86_400_000)));
    settle(&mut rt);
    let calls = agreeing(&mut rt);
    rt.state.over = Some(Over::CardMenu(task_ref("b-9"), [700.0, 300.0]));
    settle(&mut rt);
    choose(&mut rt, "move", "move/To do");
    assert_eq!(patches(&calls)[0].1["status"], "todo");
}

#[test]
fn a_lasting_thread_stays_in_its_project_and_an_assistants_is_not_deleted() {
    let mut rt = app("board");
    let mut has = |kind: Option<&str>| {
        rt.state.over = None;
        change(&mut rt.state, "t-178", |t| t.task_type = kind.map(str::to_owned));
        settle(&mut rt);
        rt.state.over = Some(Over::CardMenu(task_ref("t-178"), [700.0, 300.0]));
        settle(&mut rt);
        (shows(&rt, "Move to project…"), shows(&rt, "Delete…"))
    };
    assert_eq!([has(None), has(Some("pen")), has(Some("assistant"))], [(true, true), (false, true), (false, false)]);
}

#[test]
fn picked_cards_go_in_a_pen_together() {
    let mut rt = app("pens");
    let calls = agreeing(&mut rt);
    hold(&mut rt, &card("t-178"));
    hold(&mut rt, &card("t-168"));
    hold(&mut rt, &card("t-172"));
    hold(&mut rt, &card("t-172"));
    assert!(rt.state.open.is_none() && shows(&rt, "2 tasks picked"));
    click(&mut rt, "picked-menu-trigger");
    click(&mut rt, "pen/release");
    let release = || json!({ "pen": "Release" });
    assert_eq!(patches(&calls), [("t-178".into(), release()), ("t-168".into(), release())]);
    assert!(!shows(&rt, "picked"));
    hold(&mut rt, &card("t-178"));
    escape(&mut rt);
    assert!(rt.state.kanban.picked.is_empty());
}

#[test]
fn a_card_dropped_on_a_tab_goes_in_its_pen_or_out_of_every_one() {
    let mut rt = app("pens");
    let calls = agreeing(&mut rt);
    let to = middle(&rt, "pens/tab/release-trigger");
    drag(&mut rt, &card("t-178"), to);
    let all = middle(&rt, "pens/all");
    drag(&mut rt, &card("t-165"), all);
    drag(&mut rt, &card("t-168"), all);
    assert_eq!(patches(&calls), [("t-178".into(), json!({ "pen": "Release" })), ("t-165".into(), json!({ "pen": null }))]);
}

#[test]
fn a_pens_tab_shows_its_tasks_and_what_can_be_done_with_it() {
    let mut rt = app("pens");
    let calls = agreeing(&mut rt);
    let tab = "pens/tab/rune port-trigger";
    click(&mut rt, tab);
    assert_eq!(cards(&rt).len(), 2);
    click(&mut rt, tab);
    click(&mut rt, "rename");
    write(&mut rt, " again");
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(called(&calls, "pens.update"), [json!({ "id": "pen-rune", "patch": { "name": "Rune port again" } })]);

    let mut rt = app("pens");
    let calls = agreeing(&mut rt);
    for (sub, line) in [(None, "active"), (Some("color"), "color/teal"), (None, "Move right"), (None, "delete")] {
        rt.state.over = Some(Over::PenMenu("rune port".into(), None));
        settle(&mut rt);
        if let Some(sub) = sub {
            click(&mut rt, sub);
        }
        click(&mut rt, line);
    }
    click(&mut rt, "ask/go");
    let patches: Vec<_> = called(&calls, "pens.update").iter().map(|c| (c["id"].clone(), c["patch"].clone())).collect();
    let of = |id: &str, patch: Value| (json!(id), patch);
    assert_eq!(patches, [of("pen-rune", json!({ "active": false })), of("pen-rune", json!({ "color": "teal" })), of("pen-rune", json!({ "index": 1 }))]);
    assert_eq!(called(&calls, "pens.delete"), [json!({ "id": "pen-rune" })]);
}

#[test]
fn a_new_pen_takes_the_task_it_was_made_for() {
    let mut rt = app("pens");
    let calls = agreeing(&mut rt);
    rt.state.over = Some(Over::CardMenu(task_ref("t-178"), [700.0, 300.0]));
    settle(&mut rt);
    choose(&mut rt, "pen", "pen-new");
    write(&mut rt, "Today");
    click(&mut rt, "ask/go");
    assert_eq!(patches(&calls), [("t-178".into(), json!({ "pen": "Today" }))]);
    assert!(rt.state.over.is_none());
    click(&mut rt, "pens/inactive");
    click(&mut rt, "pens/activate/some day");
    assert_eq!(called(&calls, "pens.update"), [json!({ "id": "pen-later", "patch": { "active": true } })]);
}

#[test]
fn a_card_dropped_in_a_lane_goes_in_its_pen_and_its_column() {
    let mut rt = app("pens-lanes");
    let calls = agreeing(&mut rt);
    let (to_x, to_y) = (middle(&rt, &card("t-177")).0, middle(&rt, &card("t-170")).1);
    drag(&mut rt, &card("t-165"), (to_x, to_y));
    let patches = patches(&calls);
    assert_eq!(patches[0], ("t-165".into(), json!({ "pen": "Release" })));
    assert_eq!((patches[1].0.as_str(), &patches[1].1["status"]), ("t-165", &json!("in_progress")));
    click(&mut rt, "lane/release/fold");
    assert!(!cards(&rt).contains(&"t-170".to_owned()));
}

#[test]
fn a_stack_is_one_card_until_it_is_spread_and_merges_as_one() {
    let mut rt = app("stacks");
    let calls = agreeing(&mut rt);
    let key = crate::board::Seen::of(&rt.state).stacks[0].key();
    assert!(!cards(&rt).contains(&"b-6".to_owned()));
    let stack = format!("stack/{key}");
    let drag_stack = |rt: &mut Runtime<State>| {
        let ([x, y, w, _], to) = (element(rt, &stack).rect, middle(rt, "board/queue"));
        drag_from(rt, &stack, (x + w / 2.0, y + 8.0), to);
    };
    drag_stack(&mut rt);
    assert!(shows(&rt, "The stack can't merge yet") && called(&calls, "tasks.mergeStack").is_empty());
    for id in ["b-6", "b-7"] {
        change(&mut rt.state, id, |t| {
            t.review = None;
            t.pr_checks = None;
        });
    }
    change(&mut rt.state, "b-8", |t| t.merges_into = None);
    let calls = agreeing(&mut rt);
    settle(&mut rt);
    drag_stack(&mut rt);
    assert_eq!(rt.state.kanban.error, None);
    assert_eq!(called(&calls, "tasks.mergeStack"), [json!({ "id": "b-6" })]);
    click(&mut rt, &format!("stack/{key}/spread"));
    assert!(cards(&rt).contains(&"b-6".to_owned()) && cards(&rt).contains(&"b-7".to_owned()));
    assert!(rt.state.open.is_none());
}

#[test]
fn a_card_dropped_on_the_reminders_is_asked_when() {
    let mut rt = app("board");
    let calls = agreeing(&mut rt);
    let to = middle(&rt, "board/reminders");
    drag(&mut rt, &card("t-165"), to);
    click(&mut rt, "remind/In 1 hour");
    let (who, patch) = patches(&calls).remove(0);
    let at = huntaway_client::logic::board::epoch_ms(patch["remind_at"].as_str().unwrap()).unwrap();
    assert!(who == "t-165" && (at - rt.state.now - 3_600_000).abs() < 60_000, "an hour from now");
    drag(&mut rt, &card("t-165"), to);
    click(&mut rt, "remind/At…");
    assert!(matches!(&rt.state.over, Some(Over::Ask(crate::dialogs::Ask::Reminder(_)))));
    rt.state.asked.first = rune::TextEdit::new("soon");
    settle(&mut rt);
    click(&mut rt, "ask/go");
    assert_eq!(patches(&calls).len(), 1, "that is no time");
}

#[test]
fn a_task_is_deleted_with_its_branch_if_asked() {
    let mut rt = app("task-beside");
    let calls = answering(
        &mut rt,
        |method| if method == "tasks.delete" { Err(CallError { tag: "NotFound".into(), text: "No task.".into() }) } else { Ok(Value::Null) },
    );
    let (x, y) = middle(&rt, &card(TASK));
    menu_at(&mut rt, x, y);
    click(&mut rt, "delete");
    click(&mut rt, "ask/branch");
    click(&mut rt, "ask/go");
    assert_eq!(called(&calls, "tasks.delete"), [json!({ "id": TASK, "delete_branch": true })]);
    assert!(rt.state.over.is_none() && rt.state.open.is_none(), "one that is gone already is deleted too");
}

#[test]
fn a_task_moves_to_a_project_of_another_host_with_what_is_attached() {
    let mut rt = app("board");
    change(&mut rt.state, "t-178", |t| t.description = "As here.\n\nAttached files:\n- /data/attachments/a1/shot.png".into());
    let calls = answering(&mut rt, |method| {
        Ok(match method {
            "attachments.get" => json!({ "name": "shot.png", "data": "QQ==" }),
            "attachments.upload" => json!({ "path": "/there/attachments/b2/shot.png" }),
            "tasks.create" => json!({ "id": "new", "key": "RN-20" }),
            _ => Value::Null,
        })
    });
    rt.state.over = Some(Over::CardMenu(task_ref("t-178"), [700.0, 300.0]));
    settle(&mut rt);
    click(&mut rt, "project");
    click(&mut rt, &format!("ask/to/{LAPTOP}/p-notes"));
    click(&mut rt, "ask/go");
    let made = &called(&calls, "tasks.create")[0]["task"];
    assert_eq!((&made["project_id"], &made["status"]), (&json!("p-notes"), &json!("todo")));
    let said = made["description"].as_str().unwrap();
    assert!(said.contains("/there/attachments/b2/shot.png") && !said.contains("/data/"), "{said}");
    assert_eq!(called(&calls, "tasks.delete"), [json!({ "id": "t-178" })]);
    assert_eq!(rt.state.open, Some(TaskRef { host: LAPTOP.into(), id: "new".into() }));
}

#[test]
fn a_copy_that_comes_late_leaves_the_next_dialog_alone() {
    let mut rt = app("board");
    let (calls, made) = answering_late(&mut rt, "tasks.create");
    let ask = |rt: &mut Runtime<State>, id: &str| {
        crate::dialogs::begin(&mut rt.state, crate::dialogs::Ask::Move(task_ref(id)));
        settle(rt);
    };
    ask(&mut rt, "t-178");
    click(&mut rt, "ask/go");
    click(&mut rt, "ask/cancel");
    ask(&mut rt, TASK);
    made.send(Ok(json!({ "id": "new", "key": "RN-20" }))).unwrap();
    settle(&mut rt);
    assert!(rt.state.asked.made.is_none() && rt.state.over.is_some() && rt.state.open.is_none());
    assert!(called(&calls, "tasks.delete").is_empty(), "nobody waited to see that it was copied");
    // The next one has a copy of its own before anything of it goes.
    click(&mut rt, "ask/go");
    assert_eq!(called(&calls, "tasks.create").len(), 2);
    assert!(called(&calls, "tasks.delete").is_empty(), "it wasn't copied");
}

#[test]
fn what_was_chosen_of_the_board_is_kept() {
    let mut rt = app("board");
    click(&mut rt, "view/List");
    click(&mut rt, "board/sort");
    click(&mut rt, "sort/cost");
    let kept = serde_json::to_value(&rt.state.prefs).unwrap();
    assert_eq!((&kept["view"], &kept["sort"]), (&json!("list"), &json!("cost")));
    assert_eq!(serde_json::from_value::<crate::prefs::Prefs>(kept).unwrap(), rt.state.prefs);
}

/// Brings what `key` names into the window and clicks it.
fn reach(rt: &mut Runtime<State>, key: &str) {
    let (_, height) = SIZE;
    for _ in 0..40 {
        let Some(e) = shown(rt).into_iter().find(|e| e.key.as_deref() == Some(key)) else { panic!("no {key}") };
        let [x, y, w, h] = e.rect;
        // Over the message field and under the header.
        if y > 110.0 && y + h < height - 60.0 {
            break;
        }
        let by = if y <= 110.0 { 160.0 } else { -160.0 };
        rt.wheel(x + w / 2.0, 400.0, by);
        settle(rt);
    }
    click(rt, key);
}

fn patch_of(calls: &Calls, id: &str) -> Value {
    patches(calls).into_iter().rev().find(|(of, _)| of == id).expect("a patch").1
}

#[test]
fn a_tasks_details_change_it() {
    let mut rt = app("task-details");
    let calls = agreeing(&mut rt);
    reach(&mut rt, "details/label/diagram");
    assert_eq!(patch_of(&calls, "b-6"), json!({ "labels": ["plan", "diagram"] }));
    reach(&mut rt, "depends/b-2/drop");
    assert_eq!(patch_of(&calls, "b-6"), json!({ "depends_on": ["b-3"] }));
    reach(&mut rt, "pick/depends");
    write(&mut rt, "carry");
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(patch_of(&calls, "b-6"), json!({ "depends_on": ["b-2", "b-3", "b-5"] }));
    assert_eq!(rt.state.over, None);
    reach(&mut rt, "details/reminder/clear");
    assert_eq!(patch_of(&calls, "b-6"), json!({ "remind_at": null, "reminder": null }));
    reach(&mut rt, "asana/link/0/drop");
    assert_eq!(patch_of(&calls, "b-6"), json!({ "external_links": [] }));
    reach(&mut rt, "task/settle");
    assert_eq!(patch_of(&calls, "b-6"), json!({ "settled": true }));
    reach(&mut rt, "details/checks/fix");
    assert_eq!(called(&calls, "tasks.fixChecks"), [json!({ "id": "b-6" })]);
}

#[test]
fn a_field_of_the_details_saves_as_it_is_left() {
    let mut rt = app("task-details");
    let calls = agreeing(&mut rt);
    reach(&mut rt, "details/preview");
    press(&mut rt, Key::Text("a".into()), Mods { cmd: true, ..Mods::NONE });
    write(&mut rt, " http://localhost:4000 ");
    assert!(patches(&calls).is_empty(), "nothing is saved while it is written");
    click(&mut rt, "details/title/edit");
    assert_eq!(patches(&calls), [("b-6".into(), json!({ "preview_url": "http://localhost:4000" }))]);
    // What comes from the board is shown, but not over what is being written.
    let mut rt = app("task-details");
    change(&mut rt.state, "b-6", |t| t.preview_url = Some("http://localhost:1".into()));
    settle(&mut rt);
    let _calls = agreeing(&mut rt);
    settle(&mut rt);
    assert_eq!(rt.state.task.fields[details::Field::Preview as usize].edit.text, "http://localhost:1");
}

#[test]
fn a_title_and_a_description_are_kept_until_they_are_saved() {
    let mut rt = app("task-details");
    let (calls, [title, again, description]) = answering_each_late(&mut rt, "tasks.update");
    click(&mut rt, "details/title/edit");
    press(&mut rt, Key::Text("a".into()), Mods { cmd: true, ..Mods::NONE });
    write(&mut rt, "The new bottom");
    press(&mut rt, Key::Enter, Mods::NONE);
    title.send(Err(refused("The host is away."))).unwrap();
    settle(&mut rt);
    assert!(shows(&rt, "Couldn't rename the task: The host is away.") && rt.state.task.title.text == "The new bottom");
    press(&mut rt, Key::Enter, Mods::NONE);
    again.send(Ok(Value::Null)).unwrap();
    settle(&mut rt);
    assert_eq!(rt.state.task.renames, None);
    assert_eq!(patch_of(&calls, "b-6"), json!({ "title": "The new bottom" }));

    click(&mut rt, "details/description/edit");
    press(&mut rt, Key::Text("a".into()), Mods { cmd: true, ..Mods::NONE });
    write(&mut rt, "Less");
    press(&mut rt, Key::Enter, Mods { cmd: true, ..Mods::NONE });
    assert!(rt.state.task.describing.is_some(), "it is open until it is saved");
    description.send(Ok(Value::Null)).unwrap();
    settle(&mut rt);
    assert!(rt.state.task.describing.is_none());
    assert_eq!(patch_of(&calls, "b-6"), json!({ "description": "Less" }));
}

#[test]
fn a_title_is_renamed_in_the_header_and_escape_leaves_it() {
    let mut rt = app("task-key-items");
    let calls = agreeing(&mut rt);
    let (x, y) = middle(&rt, "task/name");
    for _ in 0..2 {
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }
    settle(&mut rt);
    write(&mut rt, "Nothing of it");
    escape(&mut rt);
    assert!(rt.state.open.is_some() && rt.state.task.renames.is_none() && patches(&calls).is_empty());
    click(&mut rt, "task/unpin");
    assert_eq!(patch_of(&calls, "b-6"), json!({ "title_pinned": false }));
}

#[test]
fn a_status_is_picked_in_the_details_and_asked_about_there() {
    let mut rt = app("task-details");
    let calls = answering(&mut rt, |m| if m == "tasks.unmerged" { unmerged() } else { Ok(Value::Null) });
    click(&mut rt, "details/status/done");
    assert!(shows(&rt, "Move to Done without merging?") && shows(&rt, "HE-8 merges into it: it merges into main instead."), "over the open task");
    click(&mut rt, "unmerged/go");
    let patch = patch_of(&calls, "b-6");
    assert_eq!(patch["status"], "done");

    let mut rt = app("task-details");
    change(&mut rt.state, "b-6", |t| (t.status, t.resolution) = (Status::Done, Some("done".into())));
    let calls = agreeing(&mut rt);
    settle(&mut rt);
    click(&mut rt, "details/resolution/wont_fix");
    assert_eq!(patch_of(&calls, "b-6")["resolution"], "wont_fix");
}

#[test]
fn closing_a_task_that_others_go_to_is_asked_about() {
    let mut rt = app("task-closes");
    let calls = agreeing(&mut rt);
    rt.state.over = None;
    let to = Move { resolution: Some("wont_fix"), ..Move::to(task_ref("b-6"), Status::Done) };
    crate::board::start(&mut rt.state, to);
    settle(&mut rt);
    assert!(shows(&rt, "Complete as won't fix?") && shows(&rt, "HE-7 lands after it: its merge waits"));
    assert!(methods(&calls).is_empty());
    click(&mut rt, "unmerged/go");
    assert_eq!(patch_of(&calls, "b-6")["resolution"], "wont_fix");
}

#[test]
fn what_went_to_a_closed_task_is_sent_on_or_closed() {
    let mut rt = app("task-held");
    let calls = agreeing(&mut rt);
    reach(&mut rt, "held/onward");
    assert_eq!(called(&calls, "tasks.mergeTarget"), [json!({ "id": "b-8", "to": "onward" })]);
    reach(&mut rt, "pick/heir");
    write(&mut rt, "HE-10");
    press(&mut rt, Key::Enter, Mods::NONE);
    reach(&mut rt, "held/heir");
    reach(&mut rt, "held/close");
    let to: Vec<Value> = called(&calls, "tasks.mergeTarget").into_iter().map(|p| p["to"].clone()).collect();
    assert_eq!(to, ["onward", "b-10", "close"]);
    // The thread asks too, where there is no column of details.
    rt.state.beside = true;
    click(&mut rt, "task/tab/thread");
    assert!(shows(&rt, "was closed without being merged"));
}

#[test]
fn a_worktree_is_torn_down_as_it_is_asked() {
    let mut rt = app("task-details");
    let calls = agreeing(&mut rt);
    reach(&mut rt, "details/worktree/down");
    click(&mut rt, "ask/branch");
    click(&mut rt, "ask/go");
    assert_eq!(called(&calls, "git.teardownWorktree"), [json!({ "id": "b-6", "force": false, "delete_branch": true })]);
    assert_eq!(rt.state.over, None);
}

#[test]
fn an_asana_task_is_found_and_linked() {
    let mut rt = app("task-asana");
    let found = json!([{ "gid": "9", "name": "Launch", "url": "u9" }, { "gid": "12", "name": "Print the posters", "url": "u12" }]);
    let calls = answering(&mut rt, move |m| Ok(if m == "profiles.asanaTasks" { found.clone() } else { Value::Null }));
    click(&mut rt, "asana/find");
    write(&mut rt, "posters");
    rt.state.links.waited();
    settle(&mut rt);
    assert_eq!(called(&calls, "profiles.asanaTasks").last().unwrap()["q"], "posters");
    // The first is linked already.
    press(&mut rt, Key::Enter, Mods::NONE);
    assert!(rt.state.over.is_some());
    press(&mut rt, Key::Down, Mods::NONE);
    press(&mut rt, Key::Enter, Mods::NONE);
    let links = patch_of(&calls, "b-6")["external_links"].clone();
    assert_eq!((links.as_array().unwrap().len(), &links[1]), (2, &json!({ "provider": "asana", "id": "12", "url": "u12", "title": "Print the posters" })));

    let mut rt = app("task-asana-connect");
    let calls = agreeing(&mut rt);
    click(&mut rt, "asana/token");
    for c in " 1/abc ".chars() {
        // A secret field takes no composed text.
        press(&mut rt, Key::Text(c.to_string()), Mods::NONE);
    }
    click(&mut rt, "asana/connect");
    assert_eq!(called(&calls, "profiles.update"), [json!({ "id": "work", "patch": { "asana_token": "1/abc" } })]);
}

#[test]
fn an_assistants_rules_are_changed_as_one() {
    let mut rt = app("assistant-rules");
    let calls = agreeing(&mut rt);
    click(&mut rt, "rules/2/never");
    click(&mut rt, "rules/0/drop");
    click(&mut rt, "rules/creates");
    click(&mut rt, "rules/try");
    write(&mut rt, "mcp__google__bulk_delete");
    assert!(shows(&rt, "never (mcp__google__*delete*)"));
    click(&mut rt, "rules/save");
    let rule = |tool: &str, decision: &str| json!({ "tool": tool, "decision": decision });
    let rules = [rule("mcp__google__*delete*", "never"), rule("mcp__google__send_gmail_message", "never"), rule("mcp__huntaway__create_task", "ask")];
    assert_eq!(called(&calls, "approvalRules.set"), [json!({ "profile_id": "work", "update": { "rules": rules, "expiry_minutes": 240 } })]);
    assert_eq!(rt.state.over, None);
}

#[test]
fn what_an_assistant_follows_is_opened_hidden_and_taken_off() {
    let mut rt = app("assistant");
    let calls = agreeing(&mut rt);
    click(&mut rt, "tracked/hide");
    assert!(!shows(&rt, "Tidy the inbox") && rt.state.prefs.hides_tracked);
    click(&mut rt, "tracked/clear");
    let (x, y) = middle(&rt, "tracked/i-2");
    menu_at(&mut rt, x, y);
    click(&mut rt, "tracked/remove");
    let ids: Vec<Value> = called(&calls, "tasks.removeTracked").into_iter().map(|p| p["ids"].clone()).collect();
    assert_eq!(ids, [json!(["i-3"]), json!(["i-2"])]);
    click(&mut rt, "tracked/i-1");
    assert_eq!(rt.state.open, Some(task_ref("t-170")));
}

#[test]
fn a_task_opens_on_its_details_until_it_is_begun() {
    let mut rt = app("stacks");
    rt.state.open_task(task_ref("b-3"));
    settle(&mut rt);
    assert_eq!(rt.state.task(&task_ref("b-3")).map(|t| crate::task::shown(&rt.state, t)), Some(crate::task::Tab::Details));
    change(&mut rt.state, "b-3", |t| t.session_id = None);
    let calls = agreeing(&mut rt);
    settle(&mut rt);
    click(&mut rt, "task/start");
    assert_eq!(called(&calls, "tasks.send"), [json!({ "id": "b-3", "text": "" })]);
    assert_eq!(rt.state.task.tab, Some(crate::task::Tab::Thread), "its thread is what comes next");
    click(&mut rt, "task/remind-trigger");
    click(&mut rt, "remind/In 1 hour");
    assert!(patch_of(&calls, "b-3")["remind_at"].is_string());
}

/// Rune takes the lower of two modal dialogs for the top one once the pointer has been over it.
#[test]
fn what_opens_over_a_task_takes_the_clicks() {
    for name in ["task", "task-details", "assistant"] {
        let mut rt = app(name);
        rt.pointer_move(700.0, 400.0);
        settle(&mut rt);
        rt.state.over = Some(Over::Disconnect);
        settle(&mut rt);
        click(&mut rt, "disconnect/cancel");
        assert!(rt.state.over.is_none() && rt.state.open.is_some(), "{name}");
        escape(&mut rt);
        assert!(rt.state.open.is_none(), "{name}: it is modal again");
    }
}

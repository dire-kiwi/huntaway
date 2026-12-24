//! The app without a window: every scene draws, and what a person does on each screen and gets from it.

use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use huntaway_client::model::Session;
use huntaway_client::{CallError, Client, Pending};
use rune::{App, BackGestureEvent, Env, Ime, Key, KeyEvent, Mods, Runtime, TouchPhase, Tx};
use serde_json::{Value, json};

use crate::scenes::{self, LAPTOP, SCENES, STUDIO, TASK, task_ref};
use crate::state::{Phase, Screen, Sheet, State, Tab};

type Calls = Arc<Mutex<Vec<(String, String, Value)>>>;

const SIZE: (f32, f32) = (360.0, 740.0);

/// The app as `scene` leaves it, everything at rest.
pub fn app(scene: &str) -> Runtime<State> {
    let mut rt = App::new(crate::spec()).headless_runtime(SIZE, Env::new(true, 2.0));
    rt.set_strict_keys(true);
    rt.enable_key_warnings();
    let (_, start) = SCENES.iter().find(|(name, _)| *name == scene).expect("a scene");
    start(&mut rt.state);
    settle(&mut rt);
    rt
}

/// Gives the app a board that takes every call and answers it with `answer`.
pub fn answering(rt: &mut Runtime<State>, answer: impl Fn(&str) -> Result<Value, CallError> + Send + Sync + 'static) -> Calls {
    let calls = Calls::default();
    let log = calls.clone();
    let on_call = move |host: &str, method: &str, payload: &Value| {
        log.lock().unwrap().push((host.into(), method.into(), payload.clone()));
        Pending::ready(answer(method))
    };
    rt.state.client = Some(Client::fake((*rt.state.board).clone(), on_call));
    calls
}

pub fn settle(rt: &mut Runtime<State>) {
    rt.invalidate();
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
        let shifted = rt.key_warnings().unwrap_or_default();
        assert!(shifted.is_empty(), "children that come and go need keys: {shifted:?}");
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    if let Err(why) = rt.try_click(key) {
        panic!("{key} can't be tapped: {why:?}");
    }
    settle(rt);
}

fn write(rt: &mut Runtime<State>, key: &str, text: &str) {
    click(rt, key);
    rt.ime(Ime::Commit(text.into()));
    settle(rt);
}

fn back(rt: &mut Runtime<State>) {
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    settle(rt);
}

fn shows(rt: &Runtime<State>, text: &str) -> bool {
    rt.elements().iter().any(|e| !e.exiting && e.text.as_deref().is_some_and(|t| t.contains(text)))
}

fn called(calls: &Calls, method: &str) -> Vec<(String, Value)> {
    calls.lock().unwrap().iter().filter(|(_, m, _)| m == method).map(|(host, _, payload)| (host.clone(), payload.clone())).collect()
}

fn refused(text: &str) -> CallError {
    CallError { tag: "Refused".into(), text: text.into() }
}

#[test]
fn every_scene_draws_with_keys_of_its_own_and_names_for_its_controls() {
    for (name, _) in SCENES {
        let rt = app(name);
        assert!(rt.duplicate_keys().is_empty(), "{name}: {:?}", rt.duplicate_keys());
        for e in rt.elements() {
            let control = matches!(e.role, "button" | "link" | "tab" | "switch" | "textbox" | "textinput");
            assert!(!control || e.accessible_name.is_some() || e.label.is_some(), "{name}: {} ({}, {:?}) has no name", e.path, e.role, e.key);
        }
    }
}

#[test]
fn the_tabs_change_what_is_shown() {
    let mut rt = app("inbox");
    assert!(shows(&rt, "Waiting on you"));
    click(&mut rt, "tab-bar/Tasks");
    assert_eq!(rt.state.tab, Tab::Tasks);
    assert!(shows(&rt, "Needs attention"));
    click(&mut rt, "tab-bar/Board");
    assert!(shows(&rt, "This board"));
    click(&mut rt, "tab-bar/Inbox");
    click(&mut rt, "inbox/working");
    assert_eq!(rt.state.tab, Tab::Tasks, "the agents at work lead to the tasks");
}

#[test]
fn back_closes_the_sheet_then_the_keyboard_then_the_screen_and_then_is_androids() {
    let mut rt = app("tasks");
    click(&mut rt, &format!("task/{STUDIO}/{TASK}"));
    assert_eq!(rt.state.stack, [Screen::Task(task_ref(TASK))]);
    rt.state.sheet = Some(Sheet::TaskMenu(task_ref(TASK)));
    settle(&mut rt);
    back(&mut rt);
    assert_eq!((rt.state.sheet.as_ref(), rt.state.stack.len()), (None, 1));
    let field = rt.elements().into_iter().find(|e| e.role.starts_with("text") && e.focusable && !e.inert).and_then(|e| e.key);
    click(&mut rt, &field.expect("the thread's composer"));
    assert!(rt.has_focus());
    back(&mut rt);
    assert!(!rt.has_focus());
    assert_eq!(rt.state.stack.len(), 1);
    back(&mut rt);
    assert!(rt.state.stack.is_empty());
    assert!(!rt.state.back(), "nothing left, so Android leaves the app");
}

#[test]
fn a_back_gesture_and_the_back_button_leave_a_screen() {
    let mut rt = app("task");
    click(&mut rt, "back/1");
    assert!(rt.state.stack.is_empty());
    rt.state.open(Screen::Task(task_ref(TASK)));
    settle(&mut rt);
    assert!(rt.back_gesture(BackGestureEvent::Committed));
    settle(&mut rt);
    assert!(rt.state.stack.is_empty());
}

#[test]
fn a_swipe_from_the_edge_leaves_a_screen_and_a_short_one_stays() {
    for (to, left) in [(60.0, 1), (300.0, 0)] {
        let mut rt = app("task");
        rt.touch(1, TouchPhase::Started, 4.0, 300.0, 0.0);
        // Slower and slower, so how far decides and not how fast.
        for step in 1..=40 {
            let gone = (f64::from(step) / 40.0).sqrt();
            rt.touch(1, TouchPhase::Moved, 4.0 + (to - 4.0) * gone as f32, 300.0, f64::from(step) * 0.05);
            rt.frame(0.05);
        }
        rt.touch(1, TouchPhase::Moved, to, 300.0, 3.0);
        rt.touch(1, TouchPhase::Ended, to, 300.0, 3.0);
        settle(&mut rt);
        assert_eq!(rt.state.stack.len(), left, "to {to}");
        assert_eq!(rt.presented("layer/0").map(|(at, _)| at[0]), Some(if left == 1 { -SIZE.0 * 0.25 } else { 0.0 }));
        assert_eq!(rt.elements().iter().find(|e| e.key.as_deref() == Some("layer/0")).map(|e| e.inert), Some(left == 1));
    }
}

#[test]
fn tasks_fold_and_a_search_opens_them() {
    let mut rt = app("tasks");
    assert!(!shows(&rt, "Try the glass bar"), "the backlog is folded");
    click(&mut rt, "fold/Needs attention");
    assert!(!shows(&rt, "Which spring do sheets open with?"));
    click(&mut rt, "tasks/search");
    assert!(rt.has_focus());
    rt.ime(Ime::Commit("glass".into()));
    settle(&mut rt);
    assert!(shows(&rt, "Try the glass bar"));
    click(&mut rt, "tasks/search");
    assert!(!shows(&rt, "Try the glass bar"));
    assert!(!rt.has_focus());
}

#[test]
fn a_profile_and_a_project_narrow_the_tasks() {
    let mut rt = app("tasks");
    click(&mut rt, "tasks/project");
    click(&mut rt, &format!("project/{LAPTOP}/p-notes"));
    assert!(rt.state.sheet.is_none());
    assert!(shows(&rt, "Which spring do sheets open with?") && !shows(&rt, "Merge the desktop build"));
    click(&mut rt, "profile");
    click(&mut rt, "profile/Personal");
    assert!(shows(&rt, "New photos on the front page") && shows(&rt, "All projects"));
}

#[test]
fn a_new_task_is_made_on_its_host_and_opened() {
    let mut rt = app("tasks");
    let calls = answering(&mut rt, |_| Ok(json!({ "id": "t-new" })));
    click(&mut rt, "tasks/new");
    assert!(rt.has_focus(), "ready to type");
    rt.ime(Ime::Commit("Write the notes".into()));
    settle(&mut rt);
    click(&mut rt, "new/create");
    assert!(called(&calls, "tasks.create").is_empty(), "it has no project yet");
    click(&mut rt, &format!("new/project/{LAPTOP}/p-notes"));
    click(&mut rt, "new/start");
    click(&mut rt, "new/create");
    let task = json!({ "project_id": "p-notes", "description": "Write the notes", "status": "todo" });
    assert_eq!(called(&calls, "tasks.create"), [(LAPTOP.to_owned(), json!({ "task": task }))]);
    assert_eq!(rt.state.sheet, None);
    assert!(matches!(rt.state.stack.last(), Some(Screen::Task(t)) if t.id == "t-new" && t.host == LAPTOP));
}

#[test]
fn a_late_answer_leaves_the_next_new_task_alone() {
    for made in [Ok(json!({ "id": "t-new" })), Err(refused("The host is away."))] {
        let mut rt = app("tasks");
        let waiting = Arc::new(Mutex::new(Vec::new()));
        let asked = waiting.clone();
        rt.state.client = Some(Client::fake((*rt.state.board).clone(), move |_, _, _| {
            let (tx, pending) = Pending::channel();
            asked.lock().unwrap().push(tx);
            pending
        }));
        let write_one = |rt: &mut Runtime<State>, what: &str| {
            click(rt, "tasks/new");
            rt.ime(Ime::Commit(what.into()));
            settle(rt);
            click(rt, &format!("new/project/{STUDIO}/p-he"));
        };
        write_one(&mut rt, "The first");
        click(&mut rt, "new/create");
        assert!(rt.state.new_task.busy);
        click(&mut rt, "sheet/close");
        write_one(&mut rt, "The second");
        click(&mut rt, "new/create");

        let first = waiting.lock().unwrap().remove(0);
        first.send(made).unwrap();
        rt.state.sync(scenes::NOW, &mut Tx::at(0.0));
        settle(&mut rt);
        assert_eq!((&rt.state.sheet, rt.state.stack.len()), (&Some(Sheet::NewTask), 0));
        assert_eq!(rt.state.new_task.description.text, "The second");
        assert!(rt.state.new_task.busy && rt.state.new_task.error.is_none(), "it still waits for its own answer");
    }
}

#[test]
fn a_task_that_cant_be_made_stays_in_its_sheet() {
    let mut rt = app("new-task");
    answering(&mut rt, |_| Err(refused("The host is away.")));
    click(&mut rt, &format!("new/project/{STUDIO}/p-he"));
    write(&mut rt, "new/title", "Notes");
    click(&mut rt, "new/create");
    assert_eq!(rt.state.sheet, Some(Sheet::NewTask));
    assert!(shows(&rt, "The host is away."));
}

#[test]
fn the_keyboard_covers_no_field_of_a_sheet() {
    let mut rt = app("new-task");
    rt.set_safe_area([32.0, 0.0, 24.0, 0.0]);
    rt.set_keyboard_inset(300.0);
    settle(&mut rt);
    for key in ["sheet/close", "new/create"] {
        let [_, y, _, h] = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).expect(key).rect;
        assert!(y >= 32.0 && y + h <= SIZE.1 - 300.0, "{key} is at {y}..{}", y + h);
    }
    write(&mut rt, "new/title", "Reached");
    assert_eq!(rt.state.new_task.title.text, "Reached");
}

#[test]
fn a_prompt_is_answered_once_and_says_why_it_couldnt_be() {
    let mut rt = app("inbox");
    let calls = answering(&mut rt, |method| if method == "permissions.answer" { Err(refused("It was answered already.")) } else { Ok(Value::Null) });
    let allow = rt.elements().into_iter().filter_map(|e| e.key).find(|k| k.starts_with("allow/")).expect("a prompt to allow");
    click(&mut rt, &allow);
    assert_eq!(called(&calls, "permissions.answer"), [(STUDIO.to_owned(), json!({ "id": "r-1", "answer": { "decision": "allow" } }))]);
    assert!(shows(&rt, "It was answered already."));
    assert!(rt.state.stack.is_empty(), "the button isn't the card");

    let mut rt = app("inbox");
    let calls = answering(&mut rt, |_| Ok(Value::Null));
    click(&mut rt, &allow);
    let deny = allow.replace("allow", "deny");
    for key in [&allow, &deny] {
        let _busy = rt.try_click(key);
        settle(&mut rt);
    }
    assert_eq!(called(&calls, "permissions.answer").len(), 1);
}

#[test]
fn an_address_without_a_board_link_says_so_and_a_pin_must_be_whole() {
    let mut rt = app("connect");
    write(&mut rt, "connect/link", "not a link");
    click(&mut rt, "connect/go");
    assert!(rt.state.connect.error.is_some());
    click(&mut rt, &format!("connect/found/{STUDIO}"));
    assert!(rt.state.connect.error.is_none());
    write(&mut rt, "connect/pin", "123 4");
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("connect/pair") && e.disabled));
    rt.ime(Ime::Commit("56".into()));
    settle(&mut rt);
    assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("connect/pair") && !e.disabled));
}

#[test]
fn what_comes_and_goes_moves_nothing_else() {
    // Each pair is one screen before and after something came; `settle` fails on a child without a key that it moved.
    let pairs = [
        ("connect-looking", "connect"),
        ("connect", "connect-pin"),
        ("connect", "connect-address"),
        ("inbox-empty", "inbox"),
        ("inbox", "reconnecting"),
        ("board", "refused"),
        ("tasks", "tasks-search"),
        ("tasks", "new-task"),
        ("tasks", "project"),
    ];
    for (before, after) in pairs.into_iter().flat_map(|(a, b)| [(a, b), (b, a)]) {
        let mut rt = app(before);
        rt.state = State::default();
        SCENES.iter().find(|(name, _)| *name == after).expect("a scene").1(&mut rt.state);
        settle(&mut rt);
    }
}

#[test]
fn a_board_that_is_away_says_so_and_leads_to_its_tab() {
    let mut rt = app("reconnecting");
    click(&mut rt, "banner");
    assert_eq!(rt.state.tab, Tab::Board);
    let board = Arc::make_mut(&mut rt.state.board);
    board.sessions.insert(STUDIO.into(), Session::Live);
    settle(&mut rt);
    assert!(rt.find("banner").is_none());
}

#[test]
fn another_boards_screen_goes_back_to_this_one() {
    let mut rt = app("board");
    click(&mut rt, "board/another");
    assert!(shows(&rt, "Connect a board"));
    back(&mut rt);
    assert_eq!((rt.state.stack.len(), &rt.state.phase), (0, &Phase::Board));
}

#[test]
fn only_the_rows_on_screen_are_built_of_a_board_with_thousands() {
    let mut rt = app("inbox");
    scenes::many(&mut rt.state, 10_000);
    Arc::make_mut(&mut rt.state.board).revision += 1;
    rt.state.tab = Tab::Tasks;
    settle(&mut rt);
    let cards = |rt: &Runtime<State>| rt.elements().iter().filter(|e| e.role == "link").count();
    assert!((4..60).contains(&cards(&rt)), "{} cards", cards(&rt));
    for _ in 0..200 {
        rt.wheel(180.0, 400.0, -900.0);
        rt.frame(1.0 / 60.0);
    }
    settle(&mut rt);
    assert!((4..60).contains(&cards(&rt)), "{} cards after a scroll", cards(&rt));
    assert!(!shows(&rt, "Needs attention"), "it scrolled");
}

/// Runs the app's frames, each after a wake of the client's, until `there`.
fn until(rt: &mut Runtime<State>, wakes: &Receiver<()>, what: &str, there: impl Fn(&Runtime<State>) -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        settle(rt);
        if there(rt) {
            return;
        }
        let left = end.saturating_duration_since(Instant::now());
        // Now and then also without a wake: what a frame does isn't always the client's news.
        assert!(!left.is_zero(), "no {what} in a minute: {:?}", rt.elements().into_iter().filter_map(|e| e.text).collect::<Vec<_>>());
        let _woken = wakes.recv_timeout(left.min(Duration::from_millis(200)));
    }
}

/// `eval "$(scripts/test-server.sh --seed --demo --fake-claude)"`, then
/// `HUNTAWAY_TEST_PIN=$(huntaway rpc hub.devices.startPairing | jq -r .pin) cargo test --lib real_board -- --ignored`.
#[test]
#[ignore = "needs a test server and a PIN from it"]
fn a_real_board_is_paired_with_used_and_forgotten() {
    let env = |name: &str| std::env::var(format!("HUNTAWAY_TEST_{name}")).expect(name);
    let mut rt = app("connect");
    let (tx, wakes) = channel();
    rt.state.waker = Some(Arc::new(move || tx.send(()).unwrap_or_default()));
    write(&mut rt, "connect/link", &env("URL"));
    write(&mut rt, "connect/secret", "999 999");
    click(&mut rt, "connect/go");
    until(&mut rt, &wakes, "word of a wrong PIN", |rt| rt.state.connect.error.is_some());
    rt.state.connect.secret = rune::TextEdit::new(env("PIN"));
    settle(&mut rt);
    click(&mut rt, "connect/go");
    until(&mut rt, &wakes, "board", |rt| rt.state.board.loaded && rt.state.board.projects.iter().any(|p| p.id == env("PROJECT")));
    assert!(!rt.state.link.token.is_empty(), "the phone has a token of its own");
    click(&mut rt, "tab-bar/Tasks");
    if rt.state.profile() != Some("test") {
        click(&mut rt, "profile");
        click(&mut rt, "profile/test");
    }
    click(&mut rt, "tasks/new");
    rt.ime(Ime::Commit("Say hello".into()));
    settle(&mut rt);
    click(&mut rt, "new/create");
    until(&mut rt, &wakes, "new task's screen", |rt| matches!(rt.state.stack.last(), Some(Screen::Task(_))));
    until(&mut rt, &wakes, "thread", |rt| rt.state.threads.values().any(|t| t.items.len() > 1));
    click(&mut rt, "back/1");
    assert!(rt.elements().iter().any(|e| e.role == "link"), "the list has it");
    click(&mut rt, "tab-bar/Board");
    click(&mut rt, "board/forget");
    click(&mut rt, "sheet/confirm");
    assert_eq!((&rt.state.phase, rt.state.client.is_none()), (&Phase::Connect, true));
    settle(&mut rt);
}

/// Taps, Backs, words and the keyboard at random times, most of them before the last thing has come to rest.
#[test]
fn a_hurried_hand_breaks_nothing() {
    let env = |name: &str, or: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
    for seed in env("HURRY_SEED", 1)..env("HURRY_SEED", 1) + env("HURRY_RUNS", 6) {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut random = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 16) as usize % below.max(1)
        };
        let mut rt = app(["tasks", "task", "inbox", "task-menu", "new-task"][random(5)]);
        answering(&mut rt, |_| Ok(json!({ "id": "t-new" })));
        let mut done = Vec::new();
        for step in 0..60 {
            let what = match random(10) {
                0 | 1 => {
                    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
                    "back".into()
                }
                2 => {
                    rt.ime(Ime::Commit("w".into()));
                    "type".into()
                }
                _ => {
                    let on: Vec<_> = rt.elements().into_iter().filter(tappable).collect();
                    if on.is_empty() {
                        continue;
                    }
                    let e = &on[random(on.len())];
                    let (x, y) = (e.rect[0] + e.rect[2] / 2.0, e.rect[1] + e.rect[3] / 2.0);
                    let at = f64::from(step) * 2.0;
                    rt.touch(1, TouchPhase::Started, x, y, at);
                    rt.touch(1, TouchPhase::Ended, x, y, at + 0.05);
                    format!("tap {}", e.key.clone().unwrap_or_default())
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
        let drawn = at_rest(&mut rt);
        let mut fresh = app("starting");
        std::mem::swap(&mut rt.state, &mut fresh.state);
        assert_eq!(drawn, at_rest(&mut fresh), "seed {seed} drew what a new start doesn't, after {done:?}");
    }
}

/// What is on the screen once nothing moves: each element's path, place and text. Not how long a list is, which is a
/// guess until its rows have been seen.
fn at_rest(rt: &mut Runtime<State>) -> Vec<String> {
    for _ in 0..4 {
        settle(rt);
    }
    let on = rt.elements().into_iter().filter(|e| !e.exiting && !e.path.ends_with("rows"));
    on.map(|e| format!("{} {:?} {}", e.path, e.rect.map(f32::round), e.text.unwrap_or_default())).collect()
}

/// What a hurried hand may tap: not what would open a browser on the computer that runs the test.
fn tappable(e: &rune::ElementInfo) -> bool {
    let says = |t: &Option<String>| t.as_deref().is_some_and(|t| ["web", "Open", "PR", "#"].iter().any(|w| t.contains(w)));
    matches!(e.role, "button" | "tab" | "switch" | "textbox" | "textinput") && !e.exiting && !says(&e.accessible_name) && !says(&e.text) && !says(&e.label)
}

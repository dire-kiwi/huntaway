//! A task's screen, its thread and the assistant, driven through the whole app with a client that answers from memory.

use std::collections::VecDeque;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use huntaway::scenes::{self, ASSISTANT, STUDIO, TASK, task_ref};
use huntaway::state::{Screen, Sheet, State, Tab};
use huntaway_client::model::{Item, Request, Status};
use huntaway_client::{Board, CallError, Client, Pending, ThreadView};
use rune::memo::MemoVerifyMode;
use rune::{App, Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};

type Answers = Sender<Result<Value, CallError>>;

#[derive(Clone, Default)]
struct Host {
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    /// Holds the next calls' answers back, until the test sends them.
    hold: Arc<Mutex<bool>>,
    held: Arc<Mutex<VecDeque<Answers>>>,
}

impl Host {
    fn client(&self, board: Board) -> Client {
        let host = self.clone();
        Client::fake(board, move |_, method, payload| {
            host.calls.lock().unwrap().push((method.into(), payload.clone()));
            let (answer, pending) = Pending::channel();
            if *host.hold.lock().unwrap() {
                host.held.lock().unwrap().push_back(answer);
            } else {
                answer.send(Ok(if method == "assistant.get" { json!({ "id": ASSISTANT }) } else { Value::Null })).unwrap();
            }
            pending
        })
    }

    fn took(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.calls.lock().unwrap())
    }

    fn hold(&self) {
        *self.hold.lock().unwrap() = true;
    }

    fn answer(&self, answer: Result<Value, CallError>) {
        let held = self.held.lock().unwrap().pop_front().expect("a call waits");
        held.send(answer).unwrap();
    }
}

struct Phone {
    rt: Runtime<State>,
    host: Host,
    client: Client,
}

impl Phone {
    /// The app with `view` as the thread of the fixture's task, after `set` ran on its state.
    fn with(view: ThreadView, change: impl FnOnce(&mut Board), set: impl FnOnce(&mut State)) -> Self {
        let host = Host::default();
        let mut state = State::default();
        scenes::board(&mut state);
        let mut board = (*state.board).clone();
        change(&mut board);
        let client = host.client(board.clone());
        client.set_thread(STUDIO, TASK, view);
        client.set_thread(STUDIO, ASSISTANT, scenes::assistant_thread());
        state.board = Arc::new(board);
        state.threads.clear();
        state.client = Some(client.clone());
        set(&mut state);
        let mut rt = App::new(huntaway::spec()).headless_runtime((412.0, 880.0), Env::new(true, 1.0));
        rt.state = state;
        rt.set_strict_keys(true);
        rt.verify_memos(MemoVerifyMode::STRICT);
        let mut phone = Self { rt, host, client };
        phone.run(60);
        phone
    }

    fn task(view: ThreadView) -> Self {
        Self::with(view, |_| {}, |s| s.open(Screen::Task(task_ref(TASK))))
    }

    fn run(&mut self, frames: usize) {
        for _ in 0..frames {
            self.rt.frame(1.0 / 60.0);
        }
    }

    fn click(&mut self, role: &str, name: &str) {
        self.rt.click_by_role(role, name);
        self.run(40);
    }

    fn press(&mut self, name: &str) {
        self.click("button", name);
    }

    fn write(&mut self, field: &str, words: &str) {
        self.click("textbox", field);
        self.rt.key(KeyEvent::from(Key::Text(words.into())));
        self.run(3);
    }

    fn texts(&self) -> Vec<String> {
        self.rt.elements().iter().filter_map(|e| e.text.as_ref().map(ToString::to_string)).collect()
    }

    fn shows(&self, words: &str) -> bool {
        self.texts().iter().any(|t| t.contains(words))
    }

    /// The top of the element that draws exactly `words`.
    fn top(&self, words: &str) -> Option<f32> {
        self.rt.elements().iter().find(|e| e.text.as_ref().is_some_and(|t| **t == *words)).map(|e| e.rect[1])
    }

    fn took(&self, method: &str) -> Vec<Value> {
        self.host.took().into_iter().filter(|(m, _)| m == method).map(|(_, payload)| payload).collect()
    }
}

fn item(value: Value) -> Arc<Item> {
    Arc::new(serde_json::from_value(value).unwrap())
}

fn asks(value: Value) -> ThreadView {
    let request: Request = serde_json::from_value(value).unwrap();
    ThreadView { loaded: true, requests: vec![Arc::new(request)], ..ThreadView::default() }
}

fn said(from: usize, to: usize) -> Vec<Arc<Item>> {
    (from..to)
        .map(|i| item(json!({ "id": format!("a{i}"), "type": "assistant_message", "text": format!("Message {i}"), "created_at": format!("2026-07-01T10:{:02}:{:02}Z", i / 60, i % 60) })))
        .collect()
}

fn long() -> ThreadView {
    ThreadView { loaded: true, items: said(500, 2500), older: true, ..ThreadView::default() }
}

fn stopped(b: &mut Board) {
    let task = b.tasks.get_mut(&(STUDIO.to_owned(), TASK.to_owned())).unwrap();
    Arc::make_mut(task).running = false;
}

const FIELD: &str = "Message the agent";

#[test]
fn sends_what_is_written_and_does_not_turn_into_stop_just_after() {
    let mut p = Phone::task(scenes::assistant_thread());
    p.host.hold();
    p.write(FIELD, " Look again ");
    p.press("Send");
    assert_eq!(p.took("tasks.send"), [json!({ "id": TASK, "text": "Look again" })]);
    // What is typed while it goes stays.
    p.write(FIELD, "and");
    p.host.answer(Ok(Value::Null));
    p.run(3);
    assert_eq!(p.rt.state.composer.text(&task_ref(TASK)), "and");
    p.rt.key(KeyEvent::from(Key::Backspace));
    p.rt.key(KeyEvent::from(Key::Backspace));
    p.rt.key(KeyEvent::from(Key::Backspace));
    p.run(3);
    assert!(p.rt.find_by_role("button", "Stop the agent").is_err());
    p.run(70);
    p.press("Stop the agent");
    assert_eq!(p.took("tasks.stop"), [json!({ "id": TASK })]);
}

#[test]
fn queues_a_message_for_the_next_turn() {
    let mut p = Phone::task(scenes::assistant_thread());
    assert!(p.rt.find_by_role("button", "Queue for when the agent finishes its turn").is_err());
    p.write(FIELD, "Then the docs");
    p.press("Queue for when the agent finishes its turn");
    assert_eq!(p.took("tasks.send"), [json!({ "id": TASK, "text": "Then the docs", "queue": true })]);
    assert_eq!(p.rt.state.composer.text(&task_ref(TASK)), "");
}

#[test]
fn keeps_a_draft_and_says_why_it_was_not_sent() {
    let mut p = Phone::task(scenes::assistant_thread());
    p.host.hold();
    p.write(FIELD, "Hello");
    p.press("Send");
    p.host.answer(Err(CallError { tag: "Unavailable".into(), text: "The host is away.".into() }));
    p.run(3);
    assert!(p.shows("The host is away."));
    p.press("Back");
    p.rt.update(|s, _| s.open(Screen::Task(task_ref(TASK))));
    p.run(40);
    assert_eq!(p.rt.state.composer.text(&task_ref(TASK)), "Hello");
}

#[test]
fn answers_a_permission_once() {
    for (name, decision) in [("Allow", "allow"), ("Deny", "deny"), ("Always allow in this thread", "allow_always")] {
        let mut p = Phone::task(asks(json!({ "id": "q", "type": "permission", "name": "Bash", "input": { "command": "ls" } })));
        p.host.hold();
        p.press(name);
        // Off while the answer is on its way.
        p.rt.click_by_role("button", name);
        p.run(3);
        assert_eq!(p.took("permissions.answer"), [json!({ "id": "q", "answer": { "decision": decision } })]);
        p.host.answer(Err(CallError { tag: "NotFound".into(), text: "It was answered elsewhere.".into() }));
        p.run(3);
        assert!(p.shows("It was answered elsewhere."));
    }
}

#[test]
fn approves_a_plan_or_sends_it_back() {
    let plan = || asks(json!({ "id": "q", "type": "plan", "plan": "1. Port" }));
    for (name, mode) in [("Approve", "default"), ("Approve, accept edits", "acceptEdits")] {
        let mut p = Phone::task(plan());
        p.press(name);
        assert_eq!(p.took("permissions.answer"), [json!({ "id": "q", "answer": { "decision": "allow", "mode": mode } })]);
    }
    let mut p = Phone::task(plan());
    p.press("Keep planning");
    p.write("What should change?", "Smaller steps");
    p.press("Send back");
    assert_eq!(p.took("permissions.answer"), [json!({ "id": "q", "answer": { "decision": "deny", "feedback": "Smaller steps" } })]);
    p.press("Cancel");
    assert!(p.rt.find_by_role("button", "Approve").is_ok());
}

#[test]
fn answers_questions() {
    // The only choice of the only question is the answer.
    let one =
        json!({ "id": "q", "type": "question", "questions": [{ "id": "a", "question": "Which?", "options": [{ "label": "Red" }, { "label": "Blue" }] }] });
    let mut p = Phone::task(asks(one));
    p.press("Blue");
    assert_eq!(p.took("permissions.answer"), [json!({ "id": "q", "answer": { "decision": "allow", "answers": [["Blue"]] } })]);

    let mut p = Phone::task(asks(json!({ "id": "q", "type": "question", "questions": [
        { "id": "a", "question": "Which?", "allow_other": true, "options": [{ "label": "Red" }, { "label": "Blue" }] },
        { "id": "b", "question": "Where?", "multi_select": true, "options": [{ "label": "Here" }, { "label": "There" }] },
    ] })));
    p.press("Red");
    p.press("Here");
    p.press("There");
    p.press("Here");
    p.write("Which?", "Dark");
    p.press("Send");
    assert_eq!(p.took("permissions.answer"), [json!({ "id": "q", "answer": { "decision": "allow", "answers": [["Red", "Dark"], ["There"]] } })]);
    p.press("Dismiss");
    assert_eq!(p.took("permissions.answer")[0]["answer"]["decision"], "deny");
}

#[test]
fn folds_a_run_of_tools_open_and_shut() {
    let mut view = scenes::thread();
    view.items.truncate(5);
    view.requests.clear();
    let mut p = Phone::task(view);
    assert!(!p.shows("cargo check --workspace"));
    p.press("3 steps, 1 failed");
    assert!(p.shows("cargo check --workspace"));
    p.press("3 steps, 1 failed");
    assert!(!p.shows("cargo check --workspace"));
}

#[test]
fn stays_at_the_foot_while_a_reply_streams_in() {
    let mut p = Phone::task(long());
    let foot = p.top("Message 2499").expect("the newest shows first");
    assert!(p.texts().len() < 200, "only what is on screen is built");
    for lines in 1..40 {
        let preview = Some("A line.\n\n".repeat(lines));
        p.client.set_thread(STUDIO, TASK, ThreadView { preview, ..long() });
        p.run(2);
    }
    p.run(60);
    assert!(p.top("Message 2499").is_none_or(|top| top < foot), "what is written pushes the rest up");
    assert!(p.rt.find_by_role("button", "Jump to the latest").is_err());
    // Written: the preview's place is taken by the message.
    let mut done = long();
    done.items.extend(said(2500, 2501));
    p.client.set_thread(STUDIO, TASK, done);
    p.run(60);
    assert!((p.top("Message 2500").unwrap() - foot).abs() < 2.0);
}

#[test]
fn keeps_the_place_of_a_reader_and_leads_back() {
    let mut p = Phone::task(long());
    for _ in 0..10 {
        p.rt.wheel(200.0, 500.0, 300.0);
        p.run(4);
    }
    p.run(60);
    let read = p.texts().into_iter().find(|t| t.starts_with("Message 2")).unwrap();
    let top = p.top(&read).unwrap();
    let mut more = long();
    more.items.extend(said(2500, 2510));
    p.client.set_thread(STUDIO, TASK, more);
    p.run(60);
    assert!((p.top(&read).unwrap() - top).abs() < 1.0, "a message that comes doesn't move what is read");
    // By its place: Rune's own click lands a list that follows its end there first.
    let [x, y, w, h] = p.rt.find_by_role("button", "Jump to the latest").unwrap().rect;
    p.rt.pointer_down(x + w / 2.0, y + h / 2.0);
    p.rt.pointer_up(x + w / 2.0, y + h / 2.0);
    p.run(120);
    assert!(p.top("Message 2509").is_some());
    assert!(p.rt.find_by_role("button", "Jump to the latest").is_err());
}

#[test]
fn loads_older_messages_near_the_top_and_keeps_the_place() {
    let view = |from| ThreadView { loaded: true, items: said(from, 540), older: true, ..ThreadView::default() };
    let mut p = Phone::task(view(500));
    assert!(p.took("threads.page").is_empty(), "not before someone scrolls up");
    for _ in 0..12 {
        p.rt.wheel(200.0, 500.0, 300.0);
        p.run(4);
    }
    p.run(60);
    assert!(!p.took("threads.page").is_empty());
    let read = p.texts().into_iter().find(|t| t.starts_with("Message 5")).unwrap();
    let top = p.top(&read).unwrap();
    p.client.set_thread(STUDIO, TASK, view(400));
    p.run(60);
    assert!((p.top(&read).unwrap() - top).abs() < 2.0, "{read} was at {top} and is at {:?}", p.top(&read));
}

#[test]
fn moves_a_task_and_asks_first_when_todos_are_open() {
    let mut p = Phone::task(scenes::assistant_thread());
    p.press("Status: In progress. Move");
    p.press("Needs attention");
    assert_eq!(p.took("tasks.update"), [json!({ "id": TASK, "patch": { "status": "needs_attention" } })]);
    p.press("More");
    p.press("Move to…");
    p.press("In review");
    assert_eq!(p.rt.state.sheet, Some(Sheet::TaskHeld(task_ref(TASK), Status::InReview)));
    assert!(p.took("tasks.update").is_empty());
    p.host.hold();
    p.press("Move anyway");
    assert_eq!(p.took("tasks.update"), [json!({ "id": TASK, "patch": { "status": "in_review", "todos_override": true } })]);
    p.host.answer(Err(CallError { tag: "Invalid".into(), text: "It can't move.".into() }));
    p.run(3);
    assert!(p.shows("It can't move."));
}

#[test]
fn starts_and_stops_the_agent_from_the_menu() {
    let mut p = Phone::task(scenes::assistant_thread());
    p.press("More");
    p.press("Stop the agent");
    assert_eq!(p.took("tasks.stop"), [json!({ "id": TASK })]);
    let mut p = Phone::with(scenes::assistant_thread(), stopped, |s| s.open(Screen::Task(task_ref(TASK))));
    p.press("More");
    p.press("Start the agent");
    assert_eq!(p.took("tasks.send"), [json!({ "id": TASK, "text": "" })]);
}

#[test]
fn reads_a_fresh_review_once() {
    let mut p = Phone::with(ThreadView::default(), |_| {}, |s| s.open(Screen::Task(task_ref("t-165"))));
    p.run(60);
    assert_eq!(p.took("tasks.update"), [json!({ "id": "t-165", "patch": { "review_unread": false } })]);
}

#[test]
fn opens_the_profiles_assistant() {
    let mut p = Phone::with(ThreadView::default(), |_| {}, |s| s.tab = Tab::Assistant);
    assert_eq!(p.took("assistant.get"), [json!({ "profile_id": "work", "here": true })]);
    assert!(p.shows("What needs me?"));
    p.write("Ask your assistant", "Merge it");
    p.press("Send");
    assert_eq!(p.took("tasks.send"), [json!({ "id": ASSISTANT, "text": "Merge it" })]);
}

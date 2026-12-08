//! Threads.test.ts's cases: the board's writes (write numbers, items and requests named by them), the agents' writes,
//! the card's todo list, the thread's state from its task, `watch` (snapshot, replay, live, previews, hubs) and
//! `page`, first-answer-wins, pruning on a clock of the test's.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use huntaway_platform::db::{Db, Tx};
use huntaway_protocol::thread::{NoticeLevel, RequestResolution, ThreadMessage};
use huntaway_threads::model::{ItemMeta, ItemMetas};
use huntaway_threads::threads::{Error, Threads, UserMessageMeta, Watch};
use huntaway_threads::{NewEvent, TaskChanged, store};
use serde_json::{Value, json};

/// The clock's start, when every write here happens unless the test moves it.
const EPOCH: &str = "1970-01-01T00:00:00.000Z";

/// The task writes the threads published (`{type: "task"}`), as the todo lists they had.
#[derive(Default)]
struct Recorded(Mutex<Vec<Value>>);

impl TaskChanged for Recorded {
    fn changed(&self, tx: &mut Tx<'_>, task: &str) -> rusqlite::Result<()> {
        let todos: Option<String> =
            tx.query_row("SELECT todos FROM tasks WHERE id = ?1", [task], |r| {
                r.get(0)
            })?;
        self.0.lock().unwrap().push(
            todos
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or(json!([])),
        );
        Ok(())
    }
}

struct Board {
    db: Arc<Db>,
    threads: Arc<Threads>,
    clock: Arc<Mutex<String>>,
    changed: Arc<Recorded>,
}

fn board() -> Board {
    let db = db();
    let clock = Arc::new(Mutex::new(EPOCH.to_owned()));
    let changed = Arc::new(Recorded::default());
    let now = clock.clone();
    let threads = Threads::new(db.clone(), "boot1", changed.clone())
        .with_clock(Arc::new(move || now.lock().unwrap().clone()));
    Board {
        db,
        threads: Arc::new(threads),
        clock,
        changed,
    }
}

/// A message, shortly.
fn brief(m: &ThreadMessage) -> String {
    match m {
        ThreadMessage::ThreadSnapshot(s) => {
            let ids: Vec<&str> = s.items.iter().map(|i| i.id()).collect();
            let preview = s
                .preview
                .as_ref()
                .map(|p| format!(" preview {}", p.text))
                .unwrap_or_default();
            format!("snapshot {} [{}]{preview}", s.seq, ids.join(" "))
        }
        ThreadMessage::ThreadPreview(p) => format!("preview {} {}", p.offset, p.text),
        ThreadMessage::ThreadEvent(e) => match e {
            huntaway_protocol::thread::ThreadEvent::ItemAdded(a) => {
                format!("{} added {}", a.seq, a.item.id())
            }
            e => format!("{} {}", e.seq(), e.kind()),
        },
        ThreadMessage::UnknownEvent(e) => format!("{} {}", e.seq, e.r#type),
    }
}

/// The first `n` messages of a watch: what it sent first, then what came.
async fn take(watch: &mut Watch, n: usize) -> Vec<String> {
    let mut out: Vec<String> = watch.first.drain(..).map(|m| brief(&m)).collect();
    while out.len() < n {
        out.push(brief(&watch.next().await.expect("the watch goes on")));
    }
    out
}

fn user(meta: UserMessageMeta) -> UserMessageMeta {
    meta
}

#[tokio::test]
async fn board_writes_take_the_next_write_number_and_name_items_and_requests_by_it() {
    let b = board();
    let task = new_task(&b.db);
    let other = new_task(&b.db);
    let t = &b.threads;
    let first = t
        .user_message(
            &task,
            "Fix it",
            &user(UserMessageMeta {
                auto: true,
                start: true,
                ..Default::default()
            }),
        )
        .unwrap();
    let second = t
        .notice(
            &other,
            NoticeLevel::Warning,
            "Worktree ready",
            Some("on branch x"),
        )
        .unwrap();
    let third = t
        .user_message(
            &task,
            "And this",
            &UserMessageMeta {
                from_agent: true,
                user_text: Some("this".into()),
                steered: true,
                ..Default::default()
            },
        )
        .unwrap();
    let asked = t
        .open_request(
            &task,
            request(json!({"id": "", "type": "question", "questions": [{"id": "q", "question": "Which?"}]})),
        )
        .unwrap();
    let prompt = t
        .open_request(
            &task,
            request(json!({"id": "perm-1", "type": "permission", "name": "Bash", "kind": "shell", "input": {"command": "ls"}})),
        )
        .unwrap();
    // Board-wide, in order.
    assert_eq!([first, second, third, asked, prompt], [1, 2, 3, 4, 5]);
    let entries = b.db.read(|c| store::entries(c, &task)).unwrap();
    let got: Vec<Value> = entries
        .iter()
        .map(
            |e| json!({"item": to_json(&e.item), "meta": to_json(&e.meta), "write_no": e.write_no}),
        )
        .collect();
    assert_eq!(
        got,
        vec![
            json!({
                "item": {"id": "legacy:1", "created_at": EPOCH, "metadata": {"auto": true}, "type": "user_message", "text": "Fix it"},
                "meta": {"auto": true, "start": true},
                "write_no": 1,
            }),
            json!({
                "item": {"id": "legacy:3", "created_at": EPOCH, "type": "user_message", "text": "And this", "steered": true},
                "meta": {"from_agent": true, "user_text": "this"},
                "write_no": 3,
            }),
        ]
    );
    assert_eq!(
        to_json(
            &b.db
                .read(|c| store::item(c, &other, "legacy:2"))
                .unwrap()
                .unwrap()
                .item
        ),
        json!({"id": "legacy:2", "created_at": EPOCH, "type": "notice", "level": "warning", "text": "Worktree ready", "detail": "on branch x"})
    );
    let requests = b.db.read(|c| store::requests(c, &task)).unwrap();
    assert_eq!(ids(&requests, |r| r.id()), ["legacy:4", "perm-1"]);
    assert_eq!(
        b.db.read(|c| store::request(c, &task, "perm-1"))
            .unwrap()
            .unwrap()
            .write_no,
        Some(5)
    );
}

#[tokio::test]
async fn writes_to_a_task_that_isnt_there_fail_and_write_nothing() {
    let b = board();
    let t = &b.threads;
    let gone = "gone";
    let not_found = |e: Error| matches!(e, Error::TaskNotFound(id) if id == gone);
    assert!(not_found(
        t.user_message(gone, "hi", &UserMessageMeta::default())
            .unwrap_err()
    ));
    assert!(not_found(
        t.notice(gone, NoticeLevel::Info, "x", None).unwrap_err()
    ));
    assert!(not_found(
        t.append_from_agent(gone, vec![], ItemMetas::new())
            .unwrap_err()
    ));
    assert!(not_found(t.page(gone, 0, 10).unwrap_err()));
    assert!(not_found(t.watch(gone, 10, None).err().unwrap()));
    assert_eq!(b.db.read(|c| store::seq(c, gone)).unwrap(), 0);
    assert_eq!(t.watchers(gone), 0);
}

#[tokio::test]
async fn rolled_back_with_the_callers_transaction_they_publish_nothing_and_leave_no_gap() {
    let b = board();
    let task = new_task(&b.db);
    let mut watch = b.threads.watch(&task, 50, None).unwrap();
    let lost: Result<(), Error> = b.db.tx(|tx| {
        b.threads.write_from_run(tx, &task, |n| huntaway_threads::model::AgentWrite {
            events: vec![added(json!({"id": format!("legacy:{n}"), "type": "notice", "level": "info", "text": "lost"}))],
            metas: ItemMetas::new(),
        })?;
        Err(Error::TaskNotFound("the rest failed".into()))
    });
    assert!(lost.is_err());
    b.threads
        .notice(&task, NoticeLevel::Info, "kept", None)
        .unwrap();
    // Its write number went with it too.
    assert_eq!(
        take(&mut watch, 2).await,
        ["snapshot 0 []", "1 added legacy:1"]
    );
}

#[tokio::test]
async fn agent_writes_are_saved_as_given_with_their_metas() {
    let b = board();
    let task = new_task(&b.db);
    let call = json!({"id": "toolu_1", "type": "tool_call", "name": "Bash", "kind": "shell", "input": {"command": "ls"}, "status": "running"});
    let saved = b
        .threads
        .append_from_agent(
            &task,
            vec![added(call)],
            ItemMetas::from([(
                "toolu_1".to_owned(),
                ItemMeta {
                    session: Some("S".into()),
                    ..Default::default()
                },
            )]),
        )
        .unwrap();
    assert_eq!(to_json(&saved)[0]["seq"], 1);
    let entry =
        b.db.read(|c| store::item(c, &task, "toolu_1"))
            .unwrap()
            .unwrap();
    assert_eq!(
        (entry.meta.session.as_deref(), entry.write_no),
        (Some("S"), None)
    );
}

#[tokio::test]
async fn agent_writes_that_need_a_write_number_take_one_in_the_same_transaction() {
    let b = board();
    let task = new_task(&b.db);
    b.threads
        .notice(&task, NoticeLevel::Info, "first", None)
        .unwrap();
    let (write_no, saved) = b
        .threads
        .write_from_agent(&task, |n| huntaway_threads::model::AgentWrite {
            events: (0..2)
                .map(|block| added(json!({"id": format!("legacy:{n}:{block}"), "type": "assistant_message", "text": block.to_string()})))
                .collect(),
            metas: ItemMetas::new(),
        })
        .unwrap();
    assert_eq!(write_no, 2);
    let saved = to_json(&saved);
    assert_eq!(
        (
            saved[0]["item"]["id"].clone(),
            saved[1]["item"]["id"].clone()
        ),
        (json!("legacy:2:0"), json!("legacy:2:1"))
    );
    let stored = b.threads.stored(&task).unwrap();
    let got: Vec<String> = stored
        .entries
        .iter()
        .map(|e| format!("{} {}", e.item.id(), e.write_no.unwrap()))
        .collect();
    assert_eq!(got, ["legacy:1 1", "legacy:2:0 2", "legacy:2:1 2"]);
}

fn todo(id: &str, list: Value, parent: Option<&str>, status: &str) -> NewEvent {
    let mut v = json!({"id": id, "type": "tool_call", "name": "TodoWrite", "kind": "todo", "input": {}, "status": status, "todos": list});
    if let Some(p) = parent {
        v["parent_id"] = json!(p);
    }
    added(v)
}

#[tokio::test]
async fn the_agents_todo_list_goes_on_its_task_once_its_call_is_done_and_not_a_subagents() {
    let b = board();
    let task = new_task(&b.db);
    let t = &b.threads;
    let todos = || -> Value {
        b.db.read(|c| {
            c.query_row("SELECT todos FROM tasks WHERE id = ?1", [&task], |r| {
                r.get::<_, Option<String>>(0)
            })
        })
        .unwrap()
        .map(|t| serde_json::from_str(&t).unwrap())
        .unwrap_or(json!([]))
    };
    let write = |id: &str, list: Value, parent: Option<&str>| {
        t.append_from_agent(
            &task,
            vec![todo(id, list, parent, "running")],
            ItemMetas::new(),
        )
        .unwrap();
    };
    let done = |id: &str| {
        t.append_from_agent(
            &task,
            vec![event(
                json!({"type": "item.updated", "item_id": id, "patch": {"status": "completed"}}),
            )],
            ItemMetas::new(),
        )
        .unwrap();
    };
    let list = json!([
        {"text": "Read it", "status": "completed"},
        {"text": "Fix it", "status": "in_progress"},
        {"text": "Test it", "status": "pending"},
    ]);
    write("todo1", list.clone(), None);
    // Not until it's done.
    assert_eq!(todos(), json!([]));
    done("todo1");
    assert_eq!(todos(), list);
    // A subagent's list is its own.
    write(
        "todo2",
        json!([{"text": "Theirs", "status": "pending"}]),
        Some("agent1"),
    );
    done("todo2");
    assert_eq!(todos(), list);
    // The next replaces it, and the same list again isn't written again.
    let one = json!([{"text": "Fix it", "status": "in_progress"}]);
    write("todo3", one.clone(), None);
    done("todo3");
    assert_eq!(todos(), one);
    write("todo4", one.clone(), None);
    done("todo4");
    // Once all of it is done, there is none, as Claude Code has it.
    t.append_from_agent(
        &task,
        vec![todo(
            "todo5",
            json!([{"text": "Fix it", "status": "completed"}]),
            None,
            "completed",
        )],
        ItemMetas::new(),
    )
    .unwrap();
    assert_eq!(todos(), json!([]));
    // Each change went to the board, and the same list again was not one.
    let lengths: Vec<usize> = b
        .changed
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|t| t.as_array().unwrap().len())
        .collect();
    assert_eq!(lengths, [3, 1, 0]);
}

#[tokio::test]
async fn a_task_with_no_thread_yet_is_an_empty_snapshot_then_its_events_as_they_commit() {
    let b = board();
    let task = new_task(&b.db);
    let mut watch = b.threads.watch(&task, 50, None).unwrap();
    let ThreadMessage::ThreadSnapshot(s) = &watch.first[0] else {
        panic!("a snapshot first")
    };
    assert_eq!(
        to_json(&s.thread),
        json!({"id": task, "harness": "claude", "status": "idle", "title": "A task", "created_at": AT, "updated_at": AT})
    );
    assert_eq!(s.preview, None);
    b.threads
        .notice(&task, NoticeLevel::Info, "one", None)
        .unwrap();
    b.threads
        .user_message(&task, "two", &UserMessageMeta::default())
        .unwrap();
    assert_eq!(
        take(&mut watch, 3).await,
        ["snapshot 0 []", "1 added legacy:1", "2 added legacy:2"]
    );
}

#[tokio::test]
async fn a_write_between_subscribing_and_reading_the_window_is_neither_lost_nor_doubled() {
    let b = board();
    let task = new_task(&b.db);
    let (inside_tx, inside) = std::sync::mpsc::channel();
    let (commit_tx, commit) = std::sync::mpsc::channel::<()>();
    // A write that holds the database (its transaction) until told to commit.
    let writer = {
        let (db, threads, task) = (b.db.clone(), b.threads.clone(), task.clone());
        std::thread::spawn(move || {
            db.tx(|tx| -> Result<(), Error> {
                threads.write_from_run(tx, &task, |n| huntaway_threads::model::AgentWrite {
                    events: vec![added(json!({"id": format!("legacy:{n}"), "type": "notice", "level": "info", "text": "between"}))],
                    metas: ItemMetas::new(),
                })?;
                inside_tx.send(()).unwrap();
                commit.recv().unwrap();
                Ok(())
            })
            .unwrap();
        })
    };
    inside.recv().unwrap();
    // The watcher subscribes, then waits for the database to read its window.
    let watcher = {
        let (threads, task) = (b.threads.clone(), task.clone());
        std::thread::spawn(move || threads.watch(&task, 50, None).unwrap())
    };
    while b.threads.watchers(&task) == 0 {
        std::thread::yield_now();
    }
    assert_eq!(b.threads.watchers(&task), 1);
    commit_tx.send(()).unwrap();
    writer.join().unwrap();
    let mut watch = watcher.join().unwrap();
    b.threads
        .notice(&task, NoticeLevel::Info, "after", None)
        .unwrap();
    // The write before the read is in the window, and not sent again; the one after it is sent.
    assert_eq!(
        take(&mut watch, 2).await,
        ["snapshot 1 [legacy:1]", "2 added legacy:2"]
    );
}

#[tokio::test]
async fn with_a_since_the_log_reaches_the_events_after_it_otherwise_a_snapshot() {
    let b = board();
    let task = new_task(&b.db);
    for text in ["a", "b", "c"] {
        b.threads
            .notice(&task, NoticeLevel::Info, text, None)
            .unwrap();
    }
    let mut replay = b.threads.watch(&task, 50, Some(1)).unwrap();
    b.threads
        .notice(&task, NoticeLevel::Info, "d", None)
        .unwrap();
    assert_eq!(
        take(&mut replay, 3).await,
        ["2 added legacy:2", "3 added legacy:3", "4 added legacy:4"]
    );
    // Up to date: nothing but what comes.
    let mut current = b.threads.watch(&task, 50, Some(4)).unwrap();
    assert!(current.first.is_empty());
    b.threads
        .notice(&task, NoticeLevel::Info, "e", None)
        .unwrap();
    assert_eq!(take(&mut current, 1).await, ["5 added legacy:5"]);
    // Ahead of the thread (another boot's, say): a snapshot.
    let mut ahead = b.threads.watch(&task, 2, Some(99)).unwrap();
    assert_eq!(
        take(&mut ahead, 1).await,
        ["snapshot 5 [legacy:4 legacy:5]"]
    );
}

#[tokio::test]
async fn past_the_day_the_log_keeps_a_snapshot() {
    let b = board();
    let task = new_task(&b.db);
    let after = |seq| b.db.read(|c| store::events_after(c, &task, seq)).unwrap();
    b.threads
        .notice(&task, NoticeLevel::Info, "old", None)
        .unwrap();
    *b.clock.lock().unwrap() = "1970-01-02T01:00:00.000Z".into();
    b.threads
        .notice(&task, NoticeLevel::Info, "new", None)
        .unwrap();
    assert_eq!(after(0), None);
    assert_eq!(after(1).map(|e| e.len()), Some(1));
    let mut behind = b.threads.watch(&task, 50, Some(0)).unwrap();
    assert_eq!(
        take(&mut behind, 1).await,
        ["snapshot 2 [legacy:1 legacy:2]"]
    );
    let mut kept = b.threads.watch(&task, 50, Some(1)).unwrap();
    assert_eq!(take(&mut kept, 1).await, ["2 added legacy:2"]);
    // The hourly sweep prunes a thread nobody writes to.
    *b.clock.lock().unwrap() = "1970-01-03T02:00:00.000Z".into();
    assert_eq!(b.threads.prune().unwrap(), 1);
    assert_eq!(after(1), None);
    assert_eq!(b.db.read(|c| store::seq(c, &task)).unwrap(), 2);
}

#[tokio::test]
async fn the_threads_own_state_is_its_tasks() {
    let b = board();
    let task = new_task(&b.db);
    let state = || {
        let w = b.threads.watch(&task, 10, None).unwrap();
        let ThreadMessage::ThreadSnapshot(s) = &w.first[0] else {
            panic!("a snapshot")
        };
        to_json(&s.thread)
    };
    let set = |sql: &str| b.db.tx(|tx| tx.execute(sql, [&task])).unwrap();
    set(
        "UPDATE tasks SET model = 'sonnet', permission_mode = 'acceptEdits', session_id = 'sess_9', worktree_path = '/w' WHERE id = ?1",
    );
    let idle = state();
    assert_eq!(
        idle,
        json!({"id": task, "harness": "claude", "status": "idle", "title": "A task", "model": "sonnet",
               "permission_mode": "accept_edits", "cwd": "/w", "session_id": "sess_9", "created_at": AT, "updated_at": AT})
    );
    // Running, and waiting on a request.
    set("UPDATE tasks SET running = 1 WHERE id = ?1");
    assert_eq!(state()["status"], "running");
    b.threads
        .open_request(
            &task,
            request(json!({"id": "p9", "type": "permission", "name": "Bash", "kind": "shell", "input": {}})),
        )
        .unwrap();
    assert_eq!(state()["status"], "waiting");
    b.threads
        .resolve_request(&task, "p9", resolution(json!({"outcome": "allow"})))
        .unwrap();
    assert_eq!(state()["status"], "running");
}

fn resolution(v: Value) -> RequestResolution {
    serde_json::from_value(v).unwrap()
}

#[tokio::test]
async fn the_snapshot_carries_the_reply_being_written_and_a_saved_reply_ends_it() {
    let b = board();
    let task = new_task(&b.db);
    let t = &b.threads;
    t.user_message(&task, "go", &UserMessageMeta::default())
        .unwrap();
    let mut live = t.watch(&task, 50, None).unwrap();
    t.preview(&task, "Hel").unwrap();
    // Opened mid-reply: the reply so far.
    let mut late = t.watch(&task, 50, None).unwrap();
    t.preview(&task, "lo").unwrap();
    let ids: Vec<String> = {
        let mut got = vec![];
        for _ in 0..2 {
            if let Some(ThreadMessage::ThreadPreview(p)) = live.next().await {
                got.push(p.item_id);
            }
        }
        got
    };
    let mut again = t.watch(&task, 50, None).unwrap();
    assert_eq!(
        take(&mut again, 1).await,
        ["snapshot 1 [legacy:1] preview Hello"]
    );
    assert_eq!(
        take(&mut late, 2).await,
        ["snapshot 1 [legacy:1] preview Hel", "preview 3 lo"]
    );
    assert!(ids[0].starts_with("stream:boot1:"));
    assert_eq!(ids[0], ids[1]);
    // Saved (an item in the main conversation), the next text is another reply.
    t.append_from_agent(
        &task,
        vec![added(
            json!({"id": "a1", "type": "assistant_message", "text": "Hello"}),
        )],
        ItemMetas::new(),
    )
    .unwrap();
    let mut after = t.watch(&task, 50, None).unwrap();
    t.preview(&task, "Next").unwrap();
    let first = brief(&after.first[0]);
    let Some(ThreadMessage::ThreadPreview(next)) = after.next().await else {
        panic!("a preview")
    };
    assert_eq!(first, "snapshot 2 [legacy:1 a1]");
    assert_eq!((next.offset, next.text.as_str()), (0, "Next"));
    assert_ne!(next.item_id, ids[0]);
    // As does ending it.
    t.end_preview(&task);
    let mut ended = t.watch(&task, 50, None).unwrap();
    assert_eq!(take(&mut ended, 1).await, ["snapshot 2 [legacy:1 a1]"]);
}

#[tokio::test]
async fn a_threads_hub_is_made_with_its_first_watcher_and_goes_with_its_last() {
    let b = board();
    let task = new_task(&b.db);
    let one = b.threads.watch(&task, 99, None).unwrap();
    let two = b.threads.watch(&task, 99, None).unwrap();
    assert_eq!(b.threads.watchers(&task), 2);
    drop(one);
    assert_eq!(b.threads.watchers(&task), 1);
    drop(two);
    assert_eq!(b.threads.watchers(&task), 0);
    // Writes with nobody watching go nowhere.
    b.threads
        .notice(&task, NoticeLevel::Info, "unwatched", None)
        .unwrap();
}

#[tokio::test]
async fn pages_before_a_windows_start() {
    let b = board();
    let task = new_task(&b.db);
    for text in ["a", "b", "c", "d", "e"] {
        b.threads
            .notice(&task, NoticeLevel::Info, text, None)
            .unwrap();
    }
    let w = b.threads.watch(&task, 2, None).unwrap();
    let ThreadMessage::ThreadSnapshot(s) = &w.first[0] else {
        panic!("a snapshot")
    };
    assert_eq!(s.start, Some(3));
    let page = b.threads.page(&task, 3, 2).unwrap();
    assert_eq!(
        (page.start, ids(&page.items, |i| i.id()), page.seq),
        (1, vec!["legacy:2".to_owned(), "legacy:3".to_owned()], 5)
    );
}

#[test]
fn resolving_is_first_answer_wins() {
    let b = board();
    let task = new_task(&b.db);
    let p1 =
        json!({"id": "p1", "type": "permission", "name": "Bash", "kind": "shell", "input": {}});
    b.threads.open_request(&task, request(p1.clone())).unwrap();
    let answers: Vec<_> = [
        json!({"outcome": "allow"}),
        json!({"outcome": "deny", "message": "no"}),
    ]
    .into_iter()
    .map(|r| {
        let (threads, task) = (b.threads.clone(), task.clone());
        std::thread::spawn(move || threads.resolve_request(&task, "p1", resolution(r)))
    })
    .collect::<Vec<_>>()
    .into_iter()
    .map(|h| h.join().unwrap())
    .collect();
    assert_eq!(answers.iter().filter(|a| a.is_ok()).count(), 1);
    let winner = if answers[0].is_ok() { "allow" } else { "deny" };
    let stored =
        b.db.read(|c| store::request(c, &task, "p1"))
            .unwrap()
            .unwrap();
    assert_eq!(to_json(&stored.request)["resolution"]["outcome"], winner);
    let loser = answers.into_iter().find(|a| a.is_err()).unwrap();
    assert!(matches!(loser, Err(Error::RequestNotOpen { .. })));
    // One resolution event, then nothing.
    let kinds: Vec<String> =
        b.db.read(|c| store::events_after(c, &task, 0))
            .unwrap()
            .unwrap()
            .iter()
            .map(|e| e.kind().to_owned())
            .collect();
    assert_eq!(kinds, ["request.opened", "request.resolved"]);
    // Opened again (its answer could not be sent), it can be answered again.
    b.threads.open_request(&task, request(p1)).unwrap();
    b.threads
        .resolve_request(&task, "p1", resolution(json!({"outcome": "cancel"})))
        .unwrap();
    let missing = b
        .threads
        .resolve_request(&task, "nope", resolution(json!({"outcome": "cancel"})))
        .unwrap_err();
    assert!(matches!(missing, Error::RequestNotOpen { request_id, .. } if request_id == "nope"));
}

#[test]
fn learning_tools_calls_are_kept_without_their_answer_keys() {
    let b = board();
    let task = new_task(&b.db);
    let call = json!({"id": "q1", "type": "tool_call", "name": "quiz_ask", "kind": "mcp", "server": "huntaway",
        "input": {"question": "2+2?", "expected": "4", "check": "exact"}, "status": "running"});
    b.threads
        .append_from_agent(&task, vec![added(call)], ItemMetas::new())
        .unwrap();
    let stored = b.db.read(|c| store::item(c, &task, "q1")).unwrap().unwrap();
    let input = &to_json(&stored.item)["input"];
    assert_eq!(input.get("question"), Some(&json!("2+2?")));
    assert_eq!(
        *input,
        huntaway_protocol::domain::learning::keyless_input(
            "quiz_ask",
            &json!({"question": "2+2?", "expected": "4", "check": "exact"})
        )
    );
}

/// A call whose row doesn't read here is never rewritten as the notice that stands in for it, nor is a patch that may
/// hold its answer key sent.
#[test]
fn an_item_that_doesnt_read_is_neither_updated_nor_its_patch_sent_with_a_key() {
    let b = board();
    let task = new_task(&b.db);
    let call = json!({"id": "q1", "type": "tool_call", "name": "quiz_ask", "kind": "mcp", "server": "huntaway", "input": {}, "status": "running"});
    b.threads
        .append_from_agent(&task, vec![added(call)], ItemMetas::new())
        .unwrap();
    let newer = r#"{"id":"q1","type":"tool_call","name":"quiz_ask","kind":"newer","server":"huntaway","input":{},"status":"running"}"#;
    let data = |db: &Db| -> String {
        db.read(|c| {
            c.query_row("SELECT data FROM thread_items WHERE id = 'q1'", [], |r| {
                r.get(0)
            })
        })
        .unwrap()
    };
    b.db.tx(|tx| tx.execute("UPDATE thread_items SET data = ?1 WHERE id = 'q1'", [newer]))
        .unwrap();

    // The board's own update writes nothing; an agent's is kept in the log, without what may hold the key.
    let seq = b.db.read(|c| store::seq(c, &task)).unwrap();
    b.threads
        .update_item(
            &task,
            "q1",
            [("metadata".to_owned(), json!({"a": 1}))].into(),
        )
        .unwrap();
    assert_eq!(b.db.read(|c| store::seq(c, &task)).unwrap(), seq);
    let saved = b
        .threads
        .append_from_agent(
            &task,
            vec![event(json!({"type": "item.updated", "item_id": "q1", "patch": {
                "status": "completed", "input": {"expected": "4"}, "result": {"content": "expected 4"}}}))],
            ItemMetas::new(),
        )
        .unwrap();
    assert_eq!(to_json(&saved[0])["patch"], json!({"status": "completed"}));
    assert_eq!(data(&b.db), newer);
}

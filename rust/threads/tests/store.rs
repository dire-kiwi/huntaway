//! ThreadStore.test.ts's cases: appending numbers and applies events, requests in place, the log and its pruning,
//! windows and pages read from the tables against the protocol's reducer and window functions, write numbers.

mod common;

use common::*;
use huntaway_platform::db::Db;
use huntaway_protocol::thread::{
    AnyThreadEvent, Item, Snapshot, Thread, ThreadStatus, apply_event, initial_state, item_page,
    snapshot_window,
};
use huntaway_threads::model::{ItemMeta, ItemMetas};
use huntaway_threads::store;
use serde_json::json;

fn thread(id: &str) -> Thread {
    Thread {
        id: id.into(),
        harness: huntaway_protocol::contracts::Agent::Claude,
        status: ThreadStatus::Idle,
        title: None,
        model: None,
        effort: None,
        permission_mode: None,
        cwd: None,
        session_id: None,
        created_at: AT.into(),
        updated_at: None,
    }
}

/// The whole thread as the store has it.
fn whole(db: &Db, task: &str) -> Snapshot {
    let state = db.read(|c| store::window(c, task, None)).unwrap();
    Snapshot {
        thread: thread(task),
        items: state.items,
        requests: state.requests,
        seq: state.seq,
        start: state.start,
        context: state.context,
    }
}

fn positions(db: &Db, task: &str) -> Vec<(String, i64, Option<i64>)> {
    db.read(|c| store::entries(c, task))
        .unwrap()
        .into_iter()
        .map(|e| (e.item.id().to_owned(), e.pos, e.write_no))
        .collect()
}

fn metas(pairs: &[(&str, ItemMeta)]) -> ItemMetas {
    pairs
        .iter()
        .map(|(id, m)| ((*id).to_owned(), m.clone()))
        .collect()
}

#[test]
fn adds_items_after_the_last_and_updates_them_in_place() {
    let db = db();
    let task = new_task(&db);
    let call = json!({"id": "tc1", "type": "tool_call", "name": "Bash", "kind": "shell", "input": {"command": "ls"}, "status": "pending"});
    let saved = append_at(
        &db,
        &task,
        vec![
            added(json!({"id": "u1", "type": "user_message", "text": "hi"})),
            added(call.clone()),
        ],
        AT,
        Some(7),
        ItemMetas::new(),
    );
    let numbered: Vec<_> = saved
        .iter()
        .map(|e| {
            let v = to_json(e);
            (v["thread_id"].clone(), v["seq"].clone(), v["type"].clone())
        })
        .collect();
    assert_eq!(
        numbered,
        vec![
            (json!(task), json!(1), json!("item.added")),
            (json!(task), json!(2), json!("item.added"))
        ]
    );
    assert_eq!(
        positions(&db, &task),
        vec![("u1".into(), 0, Some(7)), ("tc1".into(), 1, Some(7))]
    );
    append_at(
        &db,
        &task,
        vec![event(
            json!({"type": "item.updated", "item_id": "tc1", "patch": {"status": "completed", "result": {"content": "a"}}}),
        )],
        AT,
        Some(8),
        ItemMetas::new(),
    );
    let mut done = call.clone();
    done["status"] = json!("completed");
    done["result"] = json!({"content": "a"});
    assert_eq!(
        db.read(|c| store::item(c, &task, "tc1"))
            .unwrap()
            .unwrap()
            .item,
        item(done)
    );
    // Added again with its id: replaced where it was, and it keeps the write that made it.
    let mut failed = call.clone();
    failed["status"] = json!("failed");
    append_at(
        &db,
        &task,
        vec![
            added(failed),
            added(json!({"id": "a1", "type": "assistant_message", "text": "done"})),
        ],
        AT,
        Some(9),
        ItemMetas::new(),
    );
    assert_eq!(
        positions(&db, &task),
        vec![
            ("u1".into(), 0, Some(7)),
            ("tc1".into(), 1, Some(7)),
            ("a1".into(), 2, Some(9))
        ]
    );
    let tc1 = db.read(|c| store::item(c, &task, "tc1")).unwrap().unwrap();
    assert_eq!(to_json(&tc1.item)["status"], "failed");
    // An update to an item it doesn't have only goes in the log.
    append(
        &db,
        &task,
        vec![event(
            json!({"type": "item.updated", "item_id": "nope", "patch": {"text": "x"}}),
        )],
    );
    assert_eq!(rows(&db, "thread_items", &task), 3);
    assert_eq!(db.read(|c| store::seq(c, &task)).unwrap(), 6);
    assert_eq!(whole(&db, &task).seq, 6);
}

#[test]
fn opens_and_resolves_requests_in_place() {
    let db = db();
    let task = new_task(&db);
    let p = json!({"id": "p1", "type": "permission", "name": "Bash", "kind": "shell", "input": {}, "tool_call_id": "tc1"});
    let q = json!({"id": "q1", "type": "question", "questions": [{"id": "a", "question": "?"}]});
    append(
        &db,
        &task,
        vec![
            event(json!({"type": "request.opened", "request": p})),
            event(json!({"type": "request.opened", "request": q})),
        ],
    );
    let open = |db: &Db| {
        ids(&db.read(|c| store::open_requests(c, &task)).unwrap(), |r| {
            r.id()
        })
    };
    assert_eq!(open(&db), ["p1", "q1"]);
    append(
        &db,
        &task,
        vec![
            event(
                json!({"type": "request.resolved", "request_id": "p1", "resolution": {"outcome": "allow", "always": true}}),
            ),
            event(
                json!({"type": "request.resolved", "request_id": "nope", "resolution": {"outcome": "cancel"}}),
            ),
        ],
    );
    let mut resolved = p.clone();
    resolved["resolution"] = json!({"outcome": "allow", "always": true});
    assert_eq!(
        db.read(|c| store::requests(c, &task)).unwrap(),
        vec![request(resolved), request(q.clone())]
    );
    assert_eq!(open(&db), ["q1"]);
    // Opened again: open again, where it was.
    append(
        &db,
        &task,
        vec![event(json!({"type": "request.opened", "request": p}))],
    );
    assert_eq!(
        db.read(|c| store::requests(c, &task)).unwrap(),
        vec![request(p), request(q)]
    );
    assert_eq!(rows(&db, "thread_requests", &task), 2);
}

#[test]
fn writes_all_of_a_write_or_none_of_it_with_the_callers_transaction() {
    let db = db();
    let task = new_task(&db);
    append(
        &db,
        &task,
        vec![added(
            json!({"id": "a", "type": "assistant_message", "text": "a"}),
        )],
    );
    let failed: Result<(), huntaway_store::Error> = db.tx(|tx| {
        store::append(
            tx,
            &task,
            vec![added(
                json!({"id": "c", "type": "assistant_message", "text": "c"}),
            )],
            AT,
            None,
            &ItemMetas::new(),
        )?;
        Err(huntaway_store::Error::Startup(
            "the rest of the write failed".into(),
        ))
    });
    assert!(failed.is_err());
    assert_eq!(db.read(|c| store::seq(c, &task)).unwrap(), 1);
    assert_eq!(
        positions(&db, &task)
            .into_iter()
            .map(|p| p.0)
            .collect::<Vec<_>>(),
        ["a"]
    );
    assert_eq!(rows(&db, "thread_events", &task), 1);
}

#[test]
fn numbers_each_threads_events_on_its_own() {
    let db = db();
    let task = new_task(&db);
    let other = new_task(&db);
    append(&db, &task, vec![note("a")]);
    append(&db, &other, vec![note("a"), note("b")]);
    append(&db, &task, vec![note("b")]);
    let seq = |t: &str| db.read(|c| store::seq(c, t)).unwrap();
    assert_eq!((seq(&task), seq(&other)), (2, 2));
    let [e] = append(&db, &task, vec![note("c")]).try_into().unwrap();
    let e = to_json(&e);
    assert_eq!(
        (e["thread_id"].as_str(), e["seq"].as_i64()),
        (Some(task.as_str()), Some(3))
    );
    // A thread with no row has seq 0.
    assert_eq!(seq(&new_task(&db)), 0);
}

#[test]
fn items_keep_what_the_board_knows_about_them() {
    let db = db();
    let task = new_task(&db);
    let meta = |db: &Db| {
        db.read(|c| store::item(c, &task, "u1"))
            .unwrap()
            .unwrap()
            .meta
    };
    append(
        &db,
        &task,
        vec![added(
            json!({"id": "u1", "type": "user_message", "text": "hi"}),
        )],
    );
    assert_eq!(meta(&db), ItemMeta::default());
    let from_agent = ItemMeta {
        from_agent: Some(true),
        ..ItemMeta::default()
    };
    append_at(
        &db,
        &task,
        vec![],
        AT,
        None,
        metas(&[("u1", from_agent.clone())]),
    );
    // An update to the item, or the item added again, leaves it.
    append(
        &db,
        &task,
        vec![
            event(json!({"type": "item.updated", "item_id": "u1", "patch": {"steered": true}})),
            added(json!({"id": "u1", "type": "user_message", "text": "hi!"})),
        ],
    );
    assert_eq!(meta(&db), from_agent);
    append_at(
        &db,
        &task,
        vec![],
        AT,
        None,
        metas(&[("u1", ItemMeta::default())]),
    );
    assert_eq!(meta(&db), ItemMeta::default());
}

#[test]
fn a_tasks_thread_goes_with_it() {
    let db = db();
    let task = new_task(&db);
    let other = new_task(&db);
    for t in [&task, &other] {
        append_at(
            &db,
            t,
            vec![
                added(json!({"id": "a", "type": "assistant_message", "text": "a"})),
                event(
                    json!({"type": "request.opened", "request": {"id": "p", "type": "permission", "name": "Bash", "kind": "shell", "input": {}}}),
                ),
            ],
            AT,
            None,
            metas(&[(
                "a",
                ItemMeta {
                    auto: Some(true),
                    ..ItemMeta::default()
                },
            )]),
        );
    }
    let counts = |t: &str| {
        [
            "threads",
            "thread_items",
            "thread_requests",
            "thread_events",
        ]
        .map(|table| rows(&db, table, t))
    };
    assert_eq!(counts(&task), [1, 1, 1, 2]);
    db.tx(|tx| tx.execute("DELETE FROM tasks WHERE id = ?1", [&task]))
        .unwrap();
    assert_eq!(counts(&task), [0, 0, 0, 0]);
    assert_eq!(counts(&other), [1, 1, 1, 2]);
    assert_eq!(
        db.read(|c| store::item(c, &other, "a"))
            .unwrap()
            .unwrap()
            .meta
            .auto,
        Some(true)
    );
}

#[test]
fn write_numbers_go_up_across_the_whole_board_from_1() {
    let db = db();
    let taken: Vec<i64> = (0..3)
        .map(|_| db.tx(|tx| store::next_write_no(tx)).unwrap())
        .collect();
    assert_eq!(taken, [1, 2, 3]);
    // One rolled back is not taken.
    let _: Result<(), huntaway_store::Error> = db.tx(|tx| {
        store::next_write_no(tx)?;
        Err(huntaway_store::Error::Startup("no".into()))
    });
    assert_eq!(db.tx(|tx| store::next_write_no(tx)).unwrap(), 4);
}

// ---- the log ----

const TWO_DAYS_AGO: &str = "2026-11-10T00:00:00.000Z";
const HALF_A_DAY_AGO: &str = "2026-11-11T12:00:00.000Z";

fn after(db: &Db, task: &str, seq: i64) -> Option<Vec<AnyThreadEvent>> {
    db.read(|c| store::events_after(c, task, seq)).unwrap()
}

fn as_any(saved: &[huntaway_protocol::thread::SavedEvent]) -> Vec<AnyThreadEvent> {
    saved
        .iter()
        .map(|e| serde_json::from_value(to_json(e)).unwrap())
        .collect()
}

#[test]
fn saves_events_numbered_and_reads_them_back_after_a_seq() {
    let db = db();
    let task = new_task(&db);
    let saved = as_any(&append(&db, &task, notices(5, 0)));
    assert_eq!(after(&db, &task, 0), Some(saved.clone()));
    assert_eq!(after(&db, &task, 3), Some(saved[3..].to_vec()));
    assert_eq!(after(&db, &task, 5), Some(vec![]));
    assert_eq!(after(&db, &task, 9), Some(vec![]));
}

#[test]
fn keeps_a_threads_last_day_of_events_and_its_seq_when_theyve_gone() {
    let db = db();
    let task = new_task(&db);
    append_at(
        &db,
        &task,
        notices(10, 0),
        TWO_DAYS_AGO,
        None,
        ItemMetas::new(),
    );
    // Old, but nothing has been written since: all kept.
    assert_eq!(rows(&db, "thread_events", &task), 10);
    append_at(
        &db,
        &task,
        notices(5, 10),
        HALF_A_DAY_AGO,
        None,
        ItemMetas::new(),
    );
    append(&db, &task, notices(1, 15));
    assert_eq!(db.read(|c| store::seq(c, &task)).unwrap(), 16);
    assert_eq!(rows(&db, "thread_events", &task), 6);
    // The items stay, and so does the seq.
    assert_eq!(whole(&db, &task).items.len(), 16);
    // A client further behind than the log takes a snapshot.
    assert_eq!(after(&db, &task, 0), None);
    assert_eq!(after(&db, &task, 9), None);
    assert_eq!(after(&db, &task, 10).map(|e| e.len()), Some(6));
    // With every event gone, the seq is kept.
    assert_eq!(
        db.tx(|tx| store::prune(tx, "2026-11-15T00:00:00.000Z"))
            .unwrap(),
        6
    );
    assert_eq!(db.read(|c| store::seq(c, &task)).unwrap(), 16);
    assert_eq!(after(&db, &task, 16), Some(vec![]));
    assert_eq!(after(&db, &task, 15), None);
    let next = append(&db, &task, notices(1, 16));
    assert_eq!(to_json(&next[0])["seq"], 17);
    assert_eq!(
        after(&db, &task, 16).map(|e| e.iter().map(|e| e.seq()).collect::<Vec<_>>()),
        Some(vec![17])
    );
}

#[test]
fn prune_sweeps_every_thread() {
    let db = db();
    let task = new_task(&db);
    let other = new_task(&db);
    append_at(
        &db,
        &task,
        notices(10, 0),
        TWO_DAYS_AGO,
        None,
        ItemMetas::new(),
    );
    append_at(
        &db,
        &other,
        notices(3, 0),
        TWO_DAYS_AGO,
        None,
        ItemMetas::new(),
    );
    append(&db, &other, notices(2, 3));
    let seqs = |t: &str| -> Vec<i64> {
        db.read(|c| {
            let mut s =
                c.prepare("SELECT seq FROM thread_events WHERE task_id = ?1 ORDER BY seq")?;
            s.query_map([t], |r| r.get(0))?.collect()
        })
        .unwrap()
    };
    assert_eq!(seqs(&other), [4, 5]);
    assert_eq!(
        db.tx(|tx| store::prune(tx, "2026-11-11T00:00:00.000Z"))
            .unwrap(),
        10
    );
    assert!(seqs(&task).is_empty());
    assert_eq!(seqs(&other), [4, 5]);
}

#[test]
fn an_event_of_a_type_a_newer_build_saved_reads_back_as_unknown() {
    let db = db();
    let task = new_task(&db);
    append(&db, &task, notices(1, 0));
    let newer =
        json!({"type": "thread.renamed", "thread_id": task, "seq": 2, "title": "x"}).to_string();
    db.tx(|tx| -> rusqlite::Result<()> {
        tx.execute(
            "INSERT INTO thread_events (task_id, seq, type, data, created_at) VALUES (?1, 2, 'thread.renamed', ?2, ?3)",
            [&task, &newer, AT],
        )?;
        tx.execute("UPDATE threads SET seq = 2 WHERE task_id = ?1", [&task])?;
        Ok(())
    })
    .unwrap();
    let events = after(&db, &task, 0).unwrap();
    assert!(
        matches!(&events[1], AnyThreadEvent::Unknown(e) if e.r#type == "thread.renamed" && e.seq == 2)
    );
}

// ---- windows and pages ----

fn msg(id: &str, parent: Option<&str>) -> NewEventJson {
    let mut v = json!({"id": id, "type": "assistant_message", "text": id});
    if let Some(p) = parent {
        v["parent_id"] = json!(p);
    }
    json!({"type": "item.added", "item": v})
}

type NewEventJson = serde_json::Value;

fn agent(id: &str, status: &str, parent: Option<&str>) -> NewEventJson {
    let mut v = json!({"id": id, "type": "tool_call", "name": "Agent", "kind": "subagent", "input": {}, "status": status});
    if let Some(p) = parent {
        v["parent_id"] = json!(p);
    }
    json!({"type": "item.added", "item": v})
}

fn permission(id: &str, extra: serde_json::Value) -> NewEventJson {
    let mut v =
        json!({"id": id, "type": "permission", "name": "Bash", "kind": "shell", "input": {}});
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    json!({"type": "request.opened", "request": v})
}

/// The contracts' windows thread, with sb's subagent still running: m0 sa m2 sb m4 b1 m6 tc m8 m9.
fn window_events() -> Vec<huntaway_threads::NewEvent> {
    let mut all = vec![
        msg("m0", None),
        agent("sa", "completed", None),
        msg("m2", None),
        agent("sb", "running", Some("sa")),
        msg("m4", None),
        msg("b1", Some("sb")),
        msg("m6", None),
        json!({"type": "item.added", "item": {"id": "tc", "type": "tool_call", "name": "Bash", "kind": "shell", "input": {}, "status": "pending", "parent_id": "sa"}}),
        msg("m8", None),
        msg("m9", None),
        permission("p-old", json!({"tool_call_id": "m2"})),
        permission("p-sa", json!({"tool_call_id": "tc", "parent_id": "sa"})),
        permission("p-new", json!({"tool_call_id": "m8"})),
        permission("p-none", json!({})),
        permission("p-gone", json!({"tool_call_id": "x1"})),
    ];
    for id in ["p-old", "p-new", "p-none", "p-gone"] {
        all.push(json!({"type": "request.resolved", "request_id": id, "resolution": {"outcome": "cancel"}}));
    }
    all.into_iter().map(event).collect()
}

/// Every window and page the store reads is the protocol's of the whole state.
fn same_as_contracts(db: &Db, task: &str) {
    let all = whole(db, task);
    let n = all.items.len() as i64;
    for limit in 0..=n + 1 {
        let state = db.read(|c| store::window(c, task, Some(limit))).unwrap();
        let got = Snapshot {
            thread: all.thread.clone(),
            items: state.items,
            requests: state.requests,
            seq: state.seq,
            start: state.start,
            context: state.context,
        };
        assert_eq!(got, snapshot_window(&all, Some(limit)), "limit {limit}");
    }
    for before in -1..=n + 1 {
        for limit in 0..=n + 1 {
            assert_eq!(
                db.read(|c| store::page(c, task, before, limit)).unwrap(),
                item_page(&all, before, limit),
                "before {before}, limit {limit}"
            );
        }
    }
}

fn folded(task: &str, events: &[AnyThreadEvent]) -> Snapshot {
    let mut state = initial_state(thread(task));
    for e in events {
        apply_event(&mut state, e);
    }
    state
}

#[test]
fn windows_and_pages_are_the_contracts_of_the_whole_thread() {
    let db = db();
    let task = new_task(&db);
    append(&db, &task, window_events());
    let all = whole(&db, &task);
    assert_eq!(
        ids(&all.items, Item::id),
        ["m0", "sa", "m2", "sb", "m4", "b1", "m6", "tc", "m8", "m9"]
    );
    assert_eq!(all, folded(&task, &after(&db, &task, 0).unwrap()));
    same_as_contracts(&db, &task);
    // sb is running: a window after it brings it, and sa (and tc, for the open p-sa).
    let context = |db: &Db| {
        db.read(|c| store::window(c, &task, Some(1)))
            .unwrap()
            .context
    };
    assert_eq!(context(&db), Some(vec![1, 3, 7]));
    // Ended, and p-sa answered: both subagents' calls still come.
    append(
        &db,
        &task,
        vec![
            event(
                json!({"type": "item.updated", "item_id": "sb", "patch": {"status": "completed"}}),
            ),
            event(
                json!({"type": "request.resolved", "request_id": "p-sa", "resolution": {"outcome": "allow"}}),
            ),
        ],
    );
    same_as_contracts(&db, &task);
    assert_eq!(context(&db), Some(vec![1, 3]));
}

#[test]
fn windows_and_pages_go_by_index_where_positions_have_gaps() {
    let db = db();
    let task = new_task(&db);
    append(&db, &task, window_events());
    db.tx(|tx| {
        tx.execute(
            "UPDATE thread_items SET pos = pos * 3 + 5 WHERE task_id = ?1",
            [&task],
        )
    })
    .unwrap();
    same_as_contracts(&db, &task);
}

#[test]
fn windows_and_pages_of_a_thread_with_no_items_are_empty() {
    let db = db();
    let task = new_task(&db);
    let w = db.read(|c| store::window(c, &task, Some(5))).unwrap();
    assert_eq!(
        (w.items.len(), w.requests.len(), w.seq, w.start, w.context),
        (0, 0, 0, None, None)
    );
    assert_eq!(
        to_json(&db.read(|c| store::page(c, &task, 5, 5)).unwrap()),
        json!({"thread_id": task, "items": [], "requests": [], "start": 0, "context": [], "seq": 0})
    );
}

#[test]
fn agent_threads_example_thread_saved_folds_to_what_the_store_reads() {
    let db = db();
    let task = new_task(&db);
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../packages/testing/fixtures/threads/examples/thread.events.jsonl"
    );
    let given: Vec<huntaway_threads::NewEvent> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<huntaway_protocol::thread::SavedEvent>(l).ok())
        .map(|e| huntaway_threads::NewEvent::of(&e))
        .collect();
    assert!(given.len() > 20);
    let saved = as_any(&append(&db, &task, given));
    let all = whole(&db, &task);
    assert_eq!(all, folded(&task, &saved));
    let w = db.read(|c| store::window(c, &task, Some(8))).unwrap();
    let want = snapshot_window(&all, Some(8));
    assert_eq!(
        (w.items, w.requests, w.seq, w.start, w.context),
        (
            want.items,
            want.requests,
            want.seq,
            want.start,
            want.context
        )
    );
    assert_eq!(
        db.read(|c| store::page(c, &task, 5, 3)).unwrap(),
        item_page(&all, 5, 3)
    );
}

// ---- rows the TypeScript host wrote ----

/// Sets a row's JSON text as the TypeScript host would have written it.
fn set_data(db: &Db, table: &str, task: &str, id: &str, data: &str) {
    db.tx(|tx| {
        tx.execute(
            &format!("UPDATE {table} SET data = ?1 WHERE task_id = ?2 AND id = ?3"),
            [data, task, id],
        )
    })
    .unwrap();
}

fn set_event(db: &Db, task: &str, seq: i64, data: &str) {
    db.tx(|tx| {
        tx.execute(
            "UPDATE thread_events SET data = ?1 WHERE task_id = ?2 AND seq = ?3",
            rusqlite::params![data, task, seq],
        )
    })
    .unwrap();
}

fn nested(depth: usize) -> String {
    format!("{}\"leaf\"{}", "[".repeat(depth), "]".repeat(depth))
}

#[test]
fn rows_the_typescript_host_wrote_read_and_one_that_doesnt_is_a_notice() {
    let db = db();
    let task = new_task(&db);
    let q = json!({"id": "q1", "type": "question", "questions": [{"id": "a", "question": "?"}]});
    let p = json!({"id": "p1", "type": "permission", "name": "Bash", "kind": "shell", "input": {}, "tool_call_id": "tc1"});
    let saved = append(
        &db,
        &task,
        vec![
            added(json!({"id": "u1", "type": "user_message", "text": "hi"})),
            added(
                json!({"id": "tc1", "type": "tool_call", "name": "Bash", "kind": "shell", "input": {}, "status": "pending"}),
            ),
            added(json!({"id": "u2", "type": "user_message", "text": "broken"})),
            added(json!({"id": "u3", "type": "user_message", "text": "after"})),
            event(json!({"type": "request.opened", "request": q})),
            event(json!({"type": "request.opened", "request": p})),
        ],
    );
    // JSON.stringify of a string cut between an emoji's halves; a tool's input 300 deep; a row that isn't JSON.
    set_data(
        &db,
        "thread_items",
        &task,
        "u1",
        r#"{"id":"u1","type":"user_message","text":"cut \ud83d"}"#,
    );
    let deep = format!(
        r#"{{"id":"tc1","type":"tool_call","name":"Bash","kind":"shell","input":{},"status":"pending"}}"#,
        nested(300)
    );
    set_data(&db, "thread_items", &task, "tc1", &deep);
    set_data(
        &db,
        "thread_items",
        &task,
        "u2",
        r#"{"id":"u2","type":"user_mes"#,
    );
    set_data(
        &db,
        "thread_requests",
        &task,
        "q1",
        r#"{"id":"q1","type":"question","questions":[{"id":"a","question":"\ud83d?"}]}"#,
    );
    set_data(&db, "thread_requests", &task, "p1", "{");

    let items = whole(&db, &task).items;
    assert_eq!(ids(&items, |i| i.id()), ["u1", "tc1", "u2", "u3"]);
    let read = to_json(&items);
    assert_eq!(read[0]["text"], "cut \u{fffd}");
    let mut input = &read[1]["input"];
    for _ in 0..300 {
        input = &input[0];
    }
    assert_eq!(input, "leaf");
    assert_eq!(read[2]["type"], "notice");
    assert_eq!(read[2]["level"], "warning");
    assert_eq!(read[2]["text"], store::UNREADABLE);
    assert_eq!(read[2]["code"], "unreadable");
    assert_eq!(read[2]["created_at"], AT);
    assert_eq!(read[3]["text"], "after");
    // The row that doesn't read is left as it was.
    let kept: String = db
        .read(|c| {
            c.query_row(
                "SELECT data FROM thread_items WHERE task_id = ?1 AND id = 'u2'",
                [&task],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(kept, r#"{"id":"u2","type":"user_mes"#);
    // A request that doesn't read is left out; the cut one reads.
    let requests = db.read(|c| store::requests(c, &task)).unwrap();
    assert_eq!(ids(&requests, |r| r.id()), ["q1"]);
    assert_eq!(
        to_json(&requests)[0]["questions"][0]["question"],
        "\u{fffd}?"
    );
    assert!(
        db.read(|c| store::request(c, &task, "p1"))
            .unwrap()
            .is_none()
    );

    // The log: a cut event reads; one that doesn't sends the client to a fresh window.
    let last = saved.len() as i64;
    set_event(
        &db,
        &task,
        last,
        &format!(
            r#"{{"type":"item.added","thread_id":"{task}","seq":{last},"item":{{"id":"x","type":"user_message","text":"\udc00"}}}}"#
        ),
    );
    let tail = after(&db, &task, last - 1).unwrap();
    assert_eq!(to_json(&tail)[0]["item"]["text"], "\u{fffd}");
    set_event(&db, &task, last, "nope");
    assert_eq!(after(&db, &task, last - 1), None);
}

#[test]
fn an_update_to_an_item_that_doesnt_read_leaves_its_row_as_it_is() {
    let db = db();
    let task = new_task(&db);
    let call = |id: &str| {
        added(
            json!({"id": id, "type": "tool_call", "name": "Bash", "kind": "shell", "input": {}, "status": "running"}),
        )
    };
    append(&db, &task, vec![call("newer"), call("cut"), call("ok")]);
    // A call of a kind only a newer host knows, and one whose JSON is cut short.
    let newer = r#"{"id":"newer","type":"tool_call","name":"Beam","kind":"teleport","input":{"to":"moon"},"status":"running"}"#;
    set_data(&db, "thread_items", &task, "newer", newer);
    let cut = r#"{"id":"cut","type":"tool_call","na"#;
    set_data(&db, "thread_items", &task, "cut", cut);
    let before = row_of(&db, &task, "newer");
    let unread: Vec<bool> = db
        .read(|c| store::entries(c, &task))
        .unwrap()
        .iter()
        .map(|e| e.unread)
        .collect();
    assert_eq!(unread, [true, true, false]);

    let done = |id: &str| {
        event(
            json!({"type": "item.updated", "item_id": id, "patch": {"status": "completed", "text": "x"}}),
        )
    };
    let saved = append(&db, &task, vec![done("newer"), done("cut"), done("ok")]);
    assert_eq!(saved.len(), 3);
    assert_eq!(row_of(&db, &task, "newer"), before);
    assert_eq!(before.2, newer);
    assert_eq!(row_of(&db, &task, "cut").2, cut);
    assert!(
        row_of(&db, &task, "ok")
            .2
            .contains(r#""status":"completed""#)
    );
}

/// An item's `type`, `parent_id`, `data` and `updated_at` as stored.
fn row_of(db: &Db, task: &str, id: &str) -> (String, Option<String>, String, String) {
    db.read(|c| {
        c.query_row(
            "SELECT type, parent_id, data, updated_at FROM thread_items WHERE task_id = ?1 AND id = ?2",
            [task, id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
    })
    .unwrap()
}

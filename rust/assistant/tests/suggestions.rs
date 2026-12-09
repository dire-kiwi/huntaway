//! Suggestions.test.ts's cases (apps/server/src/assistant): a suggestions card's rows picked on, each once, doing what
//! the board's own buttons do, as the user.

use std::sync::{Arc, Mutex};

use huntaway_assistant::assistant::memory::Memory;
use huntaway_assistant::assistant::suggestions::Suggestions;
use huntaway_assistant::assistant::{Assistant, BoxFuture, Sender};
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::facts::{NewRow, NumberFamily};
use huntaway_board::{Areas, Fail};
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{Status, SuggestionChoice, Task, TaskType};
use huntaway_threads::threads::Threads;
use serde_json::json;

const NOW: &str = "2026-11-04T10:00:00.000Z";

struct NoSends;

impl Sender for NoSends {
    fn user<'a>(&'a self, task: &'a str, _: &'a str) -> BoxFuture<'a, Result<Task, Fail>> {
        Box::pin(async move { Err(Fail::Defect(format!("no message to {task} expected"))) })
    }
    fn board<'a>(&'a self, task: &'a str, _: &'a str) -> BoxFuture<'a, Result<Task, Fail>> {
        Box::pin(async move { Err(Fail::Defect(format!("no message to {task} expected"))) })
    }
}

fn tag(e: &Fail) -> &'static str {
    match e {
        Fail::Error(e) => e.tag(),
        Fail::Defect(_) => "Defect",
    }
}

fn pick(c: &str) -> SuggestionChoice {
    serde_json::from_value(json!(c)).unwrap()
}

#[tokio::test]
async fn a_suggestions_rows_are_settled_one_pick_each() {
    let dir = tempfile::tempdir().unwrap();
    let areas = Arc::new(Areas::test(dir.path()));
    let db = areas.db.clone();
    let threads = Arc::new(Threads::new(
        db.clone(),
        "boot",
        Arc::new(huntaway_threads::NoTaskEvents),
    ));
    let memory = Memory::new(
        db.clone(),
        dir.path(),
        areas.locks.clone(),
        jiff::tz::TimeZone::UTC,
        Arc::new(|| 0),
    );
    let assistant = Assistant::new(areas.clone(), "host".into(), memory);
    assistant.set_sender(Arc::new(NoSends));
    let profile = huntaway_store::rows::profile::ProfileRow::new("p1", "personal", NOW);
    db.tx(|tx| huntaway_store::rows::profile::insert(tx, &profile))
        .unwrap();
    let a = assistant.get("p1", false).await.unwrap();
    // Two scratch tasks of the profile's to suggest things about.
    let mut ids = vec![];
    for title in ["Old one", "Later one"] {
        let id = uuid::Uuid::new_v4().to_string();
        db.tx(|tx| {
            huntaway_board::tasks::repo::insert(
                tx,
                &id,
                &NewRow {
                    family: NumberFamily::Scratch,
                    profile_id: "p1".into(),
                    project_id: None,
                    generate_title: false,
                    columns: TaskColumns {
                        title: Some(title.into()),
                        task_type: Some(Some(TaskType::Scratch)),
                        ..TaskColumns::default()
                    },
                },
                NOW,
            )
        })
        .unwrap();
        ids.push(id);
    }
    let row = |id: &str, actions: serde_json::Value| {
        json!({ "task_id": id, "key": id, "title": "t", "reason": "stale", "actions": actions,
                "remind_at": "3d", "message": null, "outcome": null })
    };
    let card = json!({ "title": "Tasks to tidy up", "suggestions": [
        row(&ids[0], json!(["done", "delete"])), row(&ids[1], json!(["remind"])) ] });
    let item = threads
        .card(
            &a.id,
            "task_suggestions",
            "Tasks to tidy up",
            serde_json::from_value(card).unwrap(),
        )
        .unwrap();
    // The moves noted as the user's own, with the column the task was in then.
    let moves = Arc::new(Mutex::new(vec![]));
    let s = Suggestions {
        assistant: assistant.clone(),
        threads: threads.clone(),
        before_move: Box::new({
            let (moves, assistant) = (moves.clone(), assistant.clone());
            move |id, status| {
                let was = assistant.task(id).unwrap().unwrap().status;
                moves
                    .lock()
                    .unwrap()
                    .push((id.to_owned(), was, status.to_owned()));
            }
        }),
    };
    let user = Actor::User;
    // A choice the row doesn't offer, a row or card that isn't there, a thread that isn't.
    let e = s.act(&a.id, &item, 0, &pick("remind"), &user, false).await;
    assert_eq!(tag(&e.unwrap_err()), "Invalid");
    let e = s.act(&a.id, &item, 5, &pick("done"), &user, false).await;
    assert_eq!(tag(&e.unwrap_err()), "NotFound");
    let e = s.act(&a.id, "nope", 0, &pick("done"), &user, false).await;
    assert_eq!(tag(&e.unwrap_err()), "NotFound");
    let e = s.act("nope", &item, 0, &pick("done"), &user, false).await;
    assert_eq!(tag(&e.unwrap_err()), "NotFound");
    // Done moves it, and the row is settled: a second pick is refused.
    s.act(&a.id, &item, 0, &pick("done"), &user, false)
        .await
        .unwrap();
    let t = assistant.task(&ids[0]).unwrap().unwrap();
    assert_eq!(serde_json::to_value(t.status).unwrap(), "done");
    // Its move was noted first.
    assert_eq!(
        *moves.lock().unwrap(),
        [(ids[0].clone(), Status::Todo, "done".to_owned())]
    );
    let e = s.act(&a.id, &item, 0, &pick("delete"), &user, false).await;
    assert_eq!(tag(&e.unwrap_err()), "Conflict");
    // Remind sets the reminder from now, with the row's reason.
    s.act(&a.id, &item, 1, &pick("remind"), &user, false)
        .await
        .unwrap();
    let t = assistant.task(&ids[1]).unwrap().unwrap();
    assert!(t.remind_at.is_some());
    assert_eq!(moves.lock().unwrap().len(), 1, "a reminder moves nothing");
    assert_eq!(t.reminder.as_deref(), Some("stale"));
    let entry = db
        .read(|c| huntaway_threads::store::item(c, &a.id, &item))
        .unwrap()
        .unwrap();
    let v = serde_json::to_value(&entry.item).unwrap();
    assert_eq!(v["metadata"]["suggestions"][0]["outcome"]["choice"], "done");
    assert!(v["metadata"]["suggestions"][1]["outcome"]["remind_at"].is_string());
}

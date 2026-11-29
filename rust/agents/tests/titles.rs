//! agents/Titles.test.ts: the cases that call the model, against a scripted model on the board's tasks service and
//! threads (a database in memory). The reactor's refresh on an unpin isn't here (the test makes it), as in the
//! TypeScript.

use std::sync::Arc;

use huntaway_agents::titles::Titles;
use huntaway_agents::titles::model::ScriptedTitleModel;
use huntaway_agents::tokens::calls::spent_from_claude;
use huntaway_board::Areas;
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{NewTask, Task, TaskPatch};
use huntaway_threads::NoTaskEvents;
use huntaway_threads::threads::{Threads, UserMessageMeta};
use serde_json::json;
use tokio::sync::oneshot;

const AT: &str = "2026-11-12T00:00:00.000Z";

struct Board {
    _tmp: tempfile::TempDir,
    areas: Arc<Areas>,
    threads: Threads,
    script: Arc<ScriptedTitleModel>,
    titles: Arc<Titles>,
}

impl Board {
    fn new() -> Board {
        let tmp = tempfile::tempdir().unwrap();
        let areas = Arc::new(Areas::test(tmp.path()));
        let threads = Threads::new(areas.db.clone(), "boot", Arc::new(NoTaskEvents));
        let script = Arc::new(ScriptedTitleModel::new());
        let titles = Titles::new(areas.clone(), script.clone());
        areas
            .db
            .tx(|tx| {
                tx.execute(
                    "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ?1)",
                    [AT],
                )
            })
            .unwrap();
        Board {
            _tmp: tmp,
            areas,
            threads,
            script,
            titles,
        }
    }

    async fn new_task(&self, title: &str, description: &str, status: &str) -> String {
        let input: NewTask = serde_json::from_value(
            json!({"profile_id": "p", "title": title, "description": description, "status": status}),
        )
        .unwrap();
        self.areas
            .tasks_create(&input, &Actor::User)
            .await
            .unwrap()
            .id
    }

    fn title_of(&self, id: &str) -> String {
        self.areas.tasks_get_by_id(id).unwrap().title
    }

    fn says(&self, id: &str, text: &str) {
        self.threads
            .user_message(id, text, &UserMessageMeta::default())
            .unwrap();
    }

    async fn update(&self, id: &str, patch: serde_json::Value) -> Task {
        let patch: TaskPatch = serde_json::from_value(patch).unwrap();
        self.areas
            .tasks_update(id, &patch, &Actor::User)
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn a_codex_sentence_saying_to_keep_the_title_doesnt_retitle_the_task() {
    let b = Board::new();
    let task = b.new_task("Say hello", "Say hello", "in_review").await;
    b.says(&task, "Say it again");
    b.script.set_reply(Some("Keep the task title “Say hello”."));
    b.titles.refresh(&task).await;
    assert_eq!(
        (b.title_of(&task), b.script.asked().len()),
        ("Say hello".into(), 1)
    );
}

#[tokio::test]
async fn a_message_sent_while_the_first_title_is_written_has_the_last_word() {
    let b = Board::new();
    for (first_ends_first, refreshed, expected) in [
        (true, "Add an export button", "Add an export button"),
        (false, "Add an export button", "Add an export button"),
        (true, "KEEP", "Fix the original issue"),
    ] {
        let task = b
            .new_task(
                "Investigate the original issue",
                "Investigate the original issue",
                "todo",
            )
            .await;
        let (open_generating, generating) = oneshot::channel();
        let (open_refreshing, refreshing) = oneshot::channel();
        let (took_first_tx, took_first) = oneshot::channel();
        let (took_second_tx, took_second) = oneshot::channel();
        b.script.push(
            "Fix the original issue",
            Some(generating),
            Some(took_first_tx),
        );
        b.script
            .push(refreshed, Some(refreshing), Some(took_second_tx));
        let titles = b.titles.clone();
        let id = task.clone();
        let generate = tokio::spawn(async move { titles.generate(&id).await });
        took_first.await.unwrap();
        b.says(&task, "Instead, add an export button");
        let titles = b.titles.clone();
        let id = task.clone();
        let refresh = tokio::spawn(async move { titles.refresh(&id).await });
        took_second.await.unwrap();
        if first_ends_first {
            open_generating.send(()).unwrap();
            generate.await.unwrap();
            open_refreshing.send(()).unwrap();
            refresh.await.unwrap();
        } else {
            open_refreshing.send(()).unwrap();
            refresh.await.unwrap();
            open_generating.send(()).unwrap();
            generate.await.unwrap();
        }
        assert_eq!(
            b.title_of(&task),
            expected,
            "first title ends first: {first_ends_first}, refresh replies {refreshed}"
        );
    }
    // A rename by hand still wins over both.
    let task = b
        .new_task(
            "Investigate the original issue",
            "Investigate the original issue",
            "todo",
        )
        .await;
    let (open, gate) = oneshot::channel();
    let (took_tx, took) = oneshot::channel();
    b.script
        .push("Add an export button", Some(gate), Some(took_tx));
    b.says(&task, "Instead, add an export button");
    let titles = b.titles.clone();
    let id = task.clone();
    let refresh = tokio::spawn(async move { titles.refresh(&id).await });
    took.await.unwrap();
    b.update(&task, json!({"title": "Mine"})).await;
    open.send(()).unwrap();
    refresh.await.unwrap();
    assert_eq!(b.title_of(&task), "Mine");
}

#[tokio::test]
async fn other_agents_queued_messages_dont_retitle_a_task() {
    let b = Board::new();
    let task = b.new_task("Add search", "", "in_progress").await;
    let queue = |text: &str, source: &str| {
        b.areas
            .db
            .tx(|tx| {
                tx.execute(
                    "INSERT INTO task_queue (task_id, text, source, created_at) VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![task, text, source, AT],
                )
            })
            .unwrap();
    };
    queue("Build a payment gateway", "agent");
    b.script.set_reply(Some("Build a payment gateway"));
    b.titles.refresh(&task).await;
    assert!(b.script.asked().is_empty());
    queue("and cache the results", "user");
    b.titles.refresh(&task).await;
    let asked = b.script.asked();
    assert!(
        asked.len() == 1
            && asked[0].contains("and cache the results")
            && !asked[0].contains("payment"),
        "{asked:?}"
    );
}

#[tokio::test]
async fn prompts_retitle_a_task_unless_its_title_is_pinned() {
    let b = Board::new();
    let task = b
        .new_task("Fix login", "The login page 500s", "in_review")
        .await;
    b.says(&task, "Now add a logout button");
    b.script.set_reply(Some("\"Add a logout button.\""));
    b.titles.refresh(&task).await;
    assert_eq!(b.title_of(&task), "Add a logout button");
    let first = b.script.asked()[0].clone();
    assert!(
        first.contains("<title>Fix login</title>") && first.contains("Now add a logout button"),
        "{first}"
    );

    let t = b.update(&task, json!({"title": "Logout"})).await;
    assert!(t.title_pinned);
    b.script.set_reply(Some("Something else"));
    b.titles.refresh(&task).await;
    assert_eq!(
        (b.title_of(&task), b.script.asked().len()),
        ("Logout".into(), 1)
    );
    let t = b
        .update(&task, json!({"title": "Logout", "status": "in_progress"}))
        .await;
    assert!(t.title_pinned);

    let t = b.update(&task, json!({"title_pinned": false})).await;
    assert!(!t.title_pinned);
    b.titles.refresh(&task).await;
    assert_eq!(
        (b.title_of(&task), b.script.asked().len()),
        ("Something else".into(), 2)
    );

    b.script.set_reply(Some("KEEP"));
    b.titles.refresh(&task).await;
    assert_eq!(b.title_of(&task), "Something else");
    let before = b.script.asked().len();
    b.script.set_reply(Some(
        "The latest message asks for a manual button in project settings, which is a new goal, so the title should change",
    ));
    b.titles.refresh(&task).await;
    assert_eq!(
        (b.title_of(&task), b.script.asked().len()),
        ("Something else".into(), before + 2)
    );
    b.script.set_reply(None);
    b.titles.refresh(&task).await;
    assert_eq!(b.title_of(&task), "Something else");
}

#[tokio::test]
async fn each_title_call_keeps_its_tokens_for_the_task_failed_or_not() {
    let b = Board::new();
    let task = b
        .new_task("Fix login", "The login page 500s", "in_review")
        .await;
    b.script.set_spent(Some(spent_from_claude(&json!({"type": "result", "modelUsage": {
        "claude-haiku-5-5": {"inputTokens": 2, "outputTokens": 7, "cacheCreationInputTokens": 600, "costUSD": 0.0002}}}))));
    b.says(&task, "Now add a logout button");
    b.script.set_reply(Some("Add a logout button"));
    b.titles.refresh(&task).await;
    b.script.set_reply(None);
    b.says(&task, "And a sign-up page");
    b.titles.refresh(&task).await;
    let kept: Vec<(String, String, String, i64, f64)> = b
        .areas
        .db
        .read(|c| {
            let mut st = c.prepare(
                "SELECT purpose, task_id, model, output_tokens, cost_usd FROM call_usage ORDER BY id",
            )?;
            st.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap();
    let row = (
        "title".to_owned(),
        task.clone(),
        "claude-haiku-5-5".to_owned(),
        7,
        0.0002,
    );
    assert_eq!(kept, vec![row.clone(), row]);
}

#[tokio::test]
async fn a_new_tasks_title_is_written_from_its_description_then_its_start_goes() {
    let b = Board::new();
    let task = b
        .new_task(
            "",
            "the login page 500s when the password has a quote in it",
            "todo",
        )
        .await;
    assert_eq!(
        b.title_of(&task),
        "the login page 500s when the password has a quote in it"
    );
    b.script
        .set_reply(Some("Fix login with quotes in passwords"));
    let (started_tx, started) = oneshot::channel();
    let areas = b.areas.clone();
    let id = task.clone();
    b.titles.generate_later(
        &task,
        Some(Box::pin(async move {
            let _ = started_tx.send(areas.tasks_get_by_id(&id).unwrap().title);
        })),
    );
    assert_eq!(started.await.unwrap(), "Fix login with quotes in passwords");
    assert_eq!(
        b.script.asked(),
        vec!["<task>\nthe login page 500s when the password has a quote in it\n</task>".to_owned()]
    );
}

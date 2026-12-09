//! Push.test.ts's cases (apps/server/src/push) against a push service on this machine (packages/testing's
//! `fakePushService`: it keeps what it's sent), each push read with the device's keys (`pushDevice`). Task changes are
//! the board's events as the watcher gets them, as the TypeScript tests emit them. Time is the Push's test clock.

use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use huntaway_board::Areas;
use huntaway_hosts::push::crypto::{b64, decrypt};
use huntaway_hosts::push::{Fail, Push};
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{PushEventsPatch, Task};
use huntaway_store::rows::permission::{PromptRow, PromptStatus};
use p256::SecretKey;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};

#[derive(Debug, Clone)]
struct Got {
    path: String,
    headers: HeaderMap,
    body: Vec<u8>,
}

/// A push service on 127.0.0.1 that keeps what it's sent and answers `answer`.
struct FakePushService {
    base: String,
    answer: Arc<AtomicU16>,
    got: Mutex<mpsc::UnboundedReceiver<Got>>,
}

type Shared = (Arc<AtomicU16>, mpsc::UnboundedSender<Got>);

async fn take(
    State((answer, tx)): State<Shared>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let _ = tx.send(Got {
        path: format!("/push/{name}"),
        headers,
        body: body.to_vec(),
    });
    StatusCode::from_u16(answer.load(Ordering::SeqCst)).unwrap()
}

impl FakePushService {
    async fn start() -> FakePushService {
        let answer = Arc::new(AtomicU16::new(201));
        let (tx, rx) = mpsc::unbounded_channel();
        let app = Router::new()
            .route("/push/{name}", post(take))
            .with_state((answer.clone(), tx));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        FakePushService {
            base: format!("http://127.0.0.1:{port}"),
            answer,
            got: Mutex::new(rx),
        }
    }
    fn endpoint(&self, name: &str) -> String {
        format!("{}/push/{name}", self.base)
    }
    fn answer(&self, status: u16) {
        self.answer.store(status, Ordering::SeqCst);
    }
    async fn next(&self) -> Got {
        tokio::time::timeout(Duration::from_secs(20), self.got.lock().await.recv())
            .await
            .expect("a push within 20 s")
            .expect("the service is up")
    }
    /// What it was sent and nobody took yet.
    async fn waiting(&self) -> Vec<Got> {
        let mut out = vec![];
        let mut rx = self.got.lock().await;
        while let Ok(g) = rx.try_recv() {
            out.push(g);
        }
        out
    }
}

/// A browser's keys, to read what it's pushed.
struct Device {
    key: SecretKey,
    auth: Vec<u8>,
    id: String,
}

impl Device {
    fn keys() -> (SecretKey, Vec<u8>) {
        (
            SecretKey::random(&mut rand_core_os()),
            huntaway_hosts::push::crypto::random_bytes(16),
        )
    }
    fn decrypt(&self, body: &[u8]) -> String {
        String::from_utf8(decrypt(&self.key, &self.auth, body).unwrap()).unwrap()
    }
    fn read(&self, body: &[u8]) -> Value {
        serde_json::from_str(&self.decrypt(body)).unwrap()
    }
}

fn rand_core_os() -> p256::elliptic_curve::rand_core::OsRng {
    p256::elliptic_curve::rand_core::OsRng
}

fn public(key: &SecretKey) -> String {
    b64(key.public_key().to_encoded_point(false).as_bytes())
}

fn patch(v: Value) -> PushEventsPatch {
    serde_json::from_value(v).unwrap()
}

const ALL_OFF: &str =
    r#"{"attention":false,"review":false,"merge":false,"done":false,"reports":false}"#;

fn with(base: &str, more: Value) -> Value {
    let mut v: Value = serde_json::from_str(base).unwrap();
    for (k, x) in more.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

struct Board {
    areas: Arc<Areas>,
    push: Arc<Push>,
    _dir: tempfile::TempDir,
}

const HOST: &str = "host-1";

impl Board {
    fn new() -> Board {
        let dir = tempfile::tempdir().unwrap();
        let areas = Arc::new(Areas::test(dir.path()));
        let push = Push::with_test_clock(areas.db.clone(), HOST);
        push.spawn();
        Board {
            areas,
            push,
            _dir: dir,
        }
    }

    async fn device(&self, service: &FakePushService, name: &str, events: Option<Value>) -> Device {
        let (key, auth) = Device::keys();
        let sub = self
            .push
            .subscribe(
                &service.endpoint(name),
                &public(&key),
                &b64(&auth),
                Some(name),
                events.map(patch).as_ref(),
            )
            .unwrap();
        Device {
            key,
            auth,
            id: sub.id,
        }
    }

    /// A project WEB's task "Fix the login", as the board has it.
    async fn project_task(&self) -> Task {
        let at = "2026-11-12T00:00:00.000Z".to_string();
        let profile = huntaway_store::rows::profile::ProfileRow::new("p1", "work", at.clone());
        let repo = self._dir.path().join("web");
        std::fs::create_dir_all(&repo).unwrap();
        let project = huntaway_store::rows::project::ProjectRow::new(
            "proj1",
            "p1",
            "Web",
            "WEB",
            repo.display().to_string(),
            self._dir.path().join("scratch").display().to_string(),
            self._dir.path().join("wt").display().to_string(),
            at,
        );
        self.areas
            .db
            .tx(|tx| -> huntaway_store::Result<()> {
                huntaway_store::rows::profile::insert(tx, &profile)?;
                huntaway_store::rows::project::insert(tx, &project)
            })
            .unwrap();
        self.areas
            .tasks_create(
                &serde_json::from_value(
                    json!({"project_id": "proj1", "title": "Fix the login", "status": "in_progress"}),
                )
                .unwrap(),
                &Actor::User,
            )
            .await
            .unwrap()
    }

    /// The profile's assistant's thread (a task in no project of `task_type` assistant), its event emitted.
    async fn assistant_of(&self, t: &Task) -> Value {
        let made = self
            .areas
            .tasks_create(
                &serde_json::from_value(json!({"profile_id": t.profile_id, "title": "Assistant"}))
                    .unwrap(),
                &Actor::User,
            )
            .await
            .unwrap();
        self.areas
            .db
            .tx(|tx| {
                tx.execute(
                    "UPDATE tasks SET task_type = 'assistant' WHERE id = ?1",
                    [&made.id],
                )
            })
            .unwrap();
        let mine = self
            .areas
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, &made.id))
            .unwrap()
            .unwrap();
        let mine = serde_json::to_value(mine).unwrap();
        self.emit(&mine, json!({}));
        mine
    }

    /// The board's event for task `t` with `fields` changed.
    fn emit(&self, t: &Value, fields: Value) {
        let mut t = t.clone();
        for (k, v) in fields.as_object().unwrap() {
            t[k] = v.clone();
        }
        self.areas
            .db
            .events()
            .emit("task", [("task".to_string(), t)]);
    }

    fn event(&self, kind: &str, fields: Value) {
        self.areas.db.events().emit(
            kind,
            fields
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<Vec<_>>(),
        );
    }

    /// A pending prompt of task `t` for `tool`, as `Permissions` raises it (its row; the task's event follows).
    fn prompt(&self, t: &Value, id: &str, tool: &str, input: Value) -> String {
        let row = PromptRow {
            id: id.into(),
            task_id: t["id"].as_str().unwrap().into(),
            write_no: 0,
            tool_name: tool.into(),
            input: input.to_string(),
            status: PromptStatus::Pending,
            kind: "tool".into(),
            call_id: Some(format!("call-{id}")),
            note: None,
            expires_at: None,
            rule: None,
            created_at: "2026-11-12T00:00:00.000Z".into(),
            run_id: None,
            control_id: None,
            answered: false,
        };
        self.areas
            .db
            .tx(|tx| huntaway_store::rows::permission::insert(tx, &row))
            .unwrap();
        id.into()
    }

    async fn idle(&self) {
        self.push.idle().await;
    }
}

fn h(g: &Got, k: &str) -> String {
    g.headers
        .get(k)
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default()
}

#[tokio::test]
async fn devices_subscribe_change_their_events_and_unsubscribe() {
    let b = Board::new();
    let push = &b.push;
    let info = push.info().unwrap();
    assert_eq!(
        huntaway_hosts::push::crypto::unb64(&info.public_key)
            .unwrap()
            .len(),
        65
    );
    assert!(info.subscriptions.is_empty());
    // The key is made once.
    assert_eq!(push.info().unwrap().public_key, info.public_key);

    let (key, auth) = Device::keys();
    let (p, a) = (public(&key), b64(&auth));
    let endpoint = "https://push.example.com/send/abc";
    let sub = push
        .subscribe(endpoint, &p, &a, Some("Pixel"), None)
        .unwrap();
    assert_eq!(
        serde_json::to_value(&sub.events).unwrap(),
        json!({"attention": true, "review": true, "merge": false, "done": false, "prompts": "assistant", "replies": false, "reports": true})
    );
    assert_eq!(sub.name, "Pixel");
    let shown = serde_json::to_value(&sub).unwrap();
    assert!(shown.get("auth").is_none() && shown.get("p256dh").is_none());

    // The same endpoint again (a browser that subscribed again) is the same device, keeping its events.
    let changed = push
        .update(
            &sub.id,
            None,
            Some(&patch(
                json!({"attention": true, "review": false, "merge": true, "done": false}),
            )),
        )
        .unwrap();
    assert!(changed.events.merge);
    let again = push
        .subscribe(endpoint, &p, &a, Some("Pixel 8"), None)
        .unwrap();
    assert_eq!(
        (again.id.as_str(), again.name.as_str(), again.events.merge),
        (sub.id.as_str(), "Pixel 8", true)
    );
    assert_eq!(push.info().unwrap().subscriptions.len(), 1);

    // Endpoints are HTTPS (HTTP only on this machine), and keys have to be real.
    let bad_key = b64(&[4u8; 65]);
    let one = b64(&[1u8; 16]);
    let short = b64(&[1u8; 8]);
    let refused: [(&str, &str, &str, &str); 4] = [
        ("http://push.example.com/x", &p, &a, "https"),
        ("not a url", &p, &a, "URL"),
        (endpoint, &bad_key, &one, "p256dh"),
        (endpoint, &p, &short, "auth"),
    ];
    for (endpoint, p256dh, auth, why) in refused {
        match push.subscribe(endpoint, p256dh, auth, None, None) {
            Err(Fail::Invalid(_, reason)) => assert!(reason.contains(why), "{reason}"),
            other => panic!("{other:?}"),
        }
    }

    push.unsubscribe(&sub.id).unwrap();
    assert_eq!(
        push.unsubscribe(&sub.id),
        Err(Fail::SubscriptionNotFound(sub.id.clone()))
    );
    assert_eq!(
        push.update("nope", Some("x"), None).unwrap_err(),
        Fail::SubscriptionNotFound("nope".into())
    );
    assert!(push.info().unwrap().subscriptions.is_empty());
}

#[tokio::test]
async fn events_left_out_keep_what_they_were_and_one_stored_before_reports_reads_as_without_them() {
    let b = Board::new();
    let push = &b.push;
    let (key, auth) = Device::keys();
    let (p, a) = (public(&key), b64(&auth));
    let endpoint = "https://push.example.com/a";
    let sub = push
        .subscribe(endpoint, &p, &a, None, Some(&patch(json!({"merge": true}))))
        .unwrap();
    assert_eq!(
        serde_json::to_value(&sub.events).unwrap(),
        json!({"attention": true, "review": true, "merge": true, "done": false, "prompts": "assistant", "replies": false, "reports": true})
    );
    let on = push
        .update(
            &sub.id,
            None,
            Some(&patch(json!({"replies": true, "reports": false}))),
        )
        .unwrap();
    assert_eq!(
        (on.events.replies, on.events.reports, on.events.merge),
        (true, false, true)
    );
    let kept = push
        .update(
            &sub.id,
            None,
            Some(&patch(
                json!({"attention": false, "review": true, "merge": false, "done": false}),
            )),
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(&kept.events).unwrap(),
        json!({"attention": false, "review": true, "merge": false, "done": false, "prompts": "assistant", "replies": true, "reports": false})
    );
    // Subscribed again (the same endpoint) without events, it keeps them.
    assert_eq!(
        push.subscribe(endpoint, &p, &a, None, None).unwrap().events,
        kept.events
    );
    // One stored before (with the board's four events only) gets neither replies nor reports.
    b.areas
        .db
        .tx(|tx| {
            tx.execute(
                r#"UPDATE push_subscriptions SET events = '{"attention":true,"review":true,"merge":false,"done":false}' WHERE id = ?1"#,
                [&sub.id],
            )
        })
        .unwrap();
    assert_eq!(
        serde_json::to_value(&push.info().unwrap().subscriptions[0].events).unwrap(),
        json!({"attention": true, "review": true, "merge": false, "done": false, "prompts": "assistant", "replies": false, "reports": false})
    );
}

#[tokio::test]
async fn task_events_are_pushed_encrypted_to_the_devices_that_want_them() {
    let b = Board::new();
    let service = FakePushService::start().await;
    let phone = b
        .device(
            &service,
            "phone",
            Some(json!({"attention": true, "review": false, "merge": true, "done": true})),
        )
        .await;
    // A device that only wants reviews gets none of these.
    b.device(
        &service,
        "other",
        Some(with(ALL_OFF, json!({"review": true}))),
    )
    .await;
    b.idle().await;
    let t = serde_json::to_value(b.project_task().await).unwrap();
    let id = t["id"].as_str().unwrap();
    let number = &t["number"];

    b.emit(
        &t,
        json!({"status": "needs_attention", "attention_reason": "Approve Bash?", "running": true}),
    );
    let got = service.next().await;
    assert_eq!(
        phone.read(&got.body),
        json!({
            "title": format!("WEB-{number} Fix the login"),
            "body": "Needs attention: Approve Bash?",
            "url": format!("/t/{id}"),
            "tag": format!("{HOST}:{id}"),
            "task_id": id,
            "event": "attention",
        })
    );
    assert_eq!(got.path, "/push/phone");
    assert_eq!(
        [
            h(&got, "content-encoding"),
            h(&got, "ttl"),
            h(&got, "urgency")
        ],
        ["aes128gcm", "86400", "high"]
    );
    let info = b.push.info().unwrap();
    let authz = h(&got, "authorization");
    assert!(authz.starts_with("vapid t=") && authz.ends_with(&format!(", k={}", info.public_key)));
    assert_eq!(h(&got, "topic").len(), 32);
    // Noted once the push service has answered.
    b.idle().await;
    assert!(
        b.push
            .info()
            .unwrap()
            .subscriptions
            .iter()
            .find(|s| s.id == phone.id)
            .unwrap()
            .last_sent_at
            .is_some()
    );

    // A move the user made doesn't notify them; the agent's next one does.
    b.push.note_move(id, "ready_for_merge");
    b.emit(&t, json!({"status": "ready_for_merge"}));
    b.emit(&t, json!({"status": "done", "resolution": "done"}));
    let done = service.next().await;
    let m = phone.read(&done.body);
    assert_eq!(
        (m["body"].clone(), m["event"].clone(), h(&done, "urgency")),
        (json!("Done"), json!("done"), "normal".to_string())
    );
    b.idle().await;
    assert!(
        service.waiting().await.is_empty(),
        "the device that only wants reviews got one"
    );

    // The move's grace is 15 seconds.
    b.push.note_move(id, "ready_for_merge");
    b.push.advance(Duration::from_secs(16));
    b.emit(&t, json!({"status": "ready_for_merge"}));
    assert_eq!(
        phone.read(&service.next().await.body)["body"],
        "Ready for merge"
    );
}

fn review(state: &str) -> Value {
    json!({"thread_id": "review", "state": state, "head": null, "summary": null, "issues": [], "fixes": 0,
        "extra_rounds": 0, "updated_at": "2026-11-12T00:00:00.000Z", "reviewers": []})
}

#[tokio::test]
async fn ready_to_review_waits_to_see_that_it_stays_so() {
    let b = Board::new();
    let service = FakePushService::start().await;
    let phone = b.device(&service, "phone", None).await;
    b.idle().await;
    let mut working = serde_json::to_value(b.project_task().await).unwrap();
    working["running"] = json!(true);
    b.emit(&working, json!({}));
    // Its review starts straight after: nothing.
    b.emit(&working, json!({"status": "in_review", "running": false}));
    b.emit(
        &working,
        json!({"status": "in_review", "running": false, "review": review("running")}),
    );
    // Then it passes, and stays passed.
    b.emit(
        &working,
        json!({"status": "in_review", "running": false, "review": review("passed")}),
    );
    b.idle().await;
    b.push.advance(Duration::from_secs(4));
    b.idle().await;
    assert!(service.waiting().await.is_empty());
    b.push.advance(Duration::from_secs(1));
    assert_eq!(
        phone.read(&service.next().await.body)["body"],
        "Ready to review: its review passed"
    );
    b.idle().await;
    assert!(service.waiting().await.is_empty());
}

#[tokio::test]
async fn a_subscription_its_push_service_has_dropped_is_deleted() {
    let b = Board::new();
    let service = FakePushService::start().await;
    service.answer(500);
    let phone = b.device(&service, "phone", None).await;
    match b.push.test(&phone.id).await {
        Err(Fail::PushFailed(reason)) => assert!(reason.contains("500"), "{reason}"),
        other => panic!("{other:?}"),
    }
    service.next().await;
    assert!(
        b.push.info().unwrap().subscriptions[0]
            .last_error
            .as_deref()
            .unwrap()
            .contains("500")
    );

    service.answer(410);
    assert!(matches!(
        b.push.test(&phone.id).await,
        Err(Fail::PushFailed(_))
    ));
    service.next().await;
    assert!(b.push.info().unwrap().subscriptions.is_empty());

    // A test that works says what the old one did.
    service.answer(201);
    let again = b.device(&service, "again", None).await;
    b.push.test(&again.id).await.unwrap();
    assert_eq!(
        again.read(&service.next().await.body),
        json!({"title": "Huntaway", "body": "Push notifications work on this device.", "url": "/settings/notifications", "tag": "test"})
    );
}

#[tokio::test]
async fn a_routines_report_is_pushed_once_to_the_devices_that_want_reports() {
    let b = Board::new();
    let service = FakePushService::start().await;
    // Reports are on unless a device turns them off.
    let phone = b
        .device(
            &service,
            "phone",
            Some(json!({"attention": false, "review": false, "merge": false, "done": false})),
        )
        .await;
    b.device(
        &service,
        "quiet",
        Some(serde_json::from_str(ALL_OFF).unwrap()),
    )
    .await;
    let report = |id: &str, outcome: &str, text: &str| {
        b.event(
            "routine_report",
            json!({"id": id, "task_id": "routine-run", "automation": "Morning brief", "outcome": outcome, "text": text}),
        )
    };
    report(
        "m1",
        "reported",
        "## Today\n\n**Dentist at 9:30**; two mails need you.\nMore lines",
    );
    // Tapping it opens the routine's thread.
    assert_eq!(
        phone.read(&service.next().await.body),
        json!({"title": "Morning brief", "body": "Today", "url": "/t/routine-run",
            "tag": format!("{HOST}:routine-run:report:m1"), "task_id": "routine-run", "event": "report"})
    );
    report("m2", "failed", "Out of usage");
    assert_eq!(
        phone.read(&service.next().await.body)["body"],
        "Failed: Out of usage"
    );
    // One waiting on the user is pushed as its attention, not here.
    report("m3", "asked", "Which calendar?");
    b.idle().await;
    assert!(
        service.waiting().await.is_empty(),
        "pushed what it shouldn't have"
    );
}

#[tokio::test]
async fn the_assistants_replies_are_pushed_to_the_devices_that_want_them() {
    let b = Board::new();
    let service = FakePushService::start().await;
    let phone = b
        .device(
            &service,
            "phone",
            Some(with(ALL_OFF, json!({"replies": true}))),
        )
        .await;
    // A device that never chose replies isn't sent them.
    b.device(
        &service,
        "quiet",
        Some(serde_json::from_str(ALL_OFF).unwrap()),
    )
    .await;
    b.idle().await;
    let t = b.project_task().await;
    let mine = b.assistant_of(&t).await;
    let id = mine["id"].as_str().unwrap();
    b.event(
        "assistant_reply",
        json!({"task_id": id, "profile_id": t.profile_id}),
    );
    assert_eq!(
        phone.read(&service.next().await.body),
        json!({"title": format!("{} Assistant", mine["key"].as_str().unwrap()), "body": "Replied",
            "url": format!("/t/{id}"), "tag": format!("{HOST}:{id}:reply"), "task_id": id, "event": "reply"})
    );
    // Not for a task that isn't the assistant.
    b.emit(&mine, json!({"id": "routine", "task_type": "routine"}));
    b.event(
        "assistant_reply",
        json!({"task_id": "routine", "profile_id": t.profile_id}),
    );
    b.event(
        "assistant_reply",
        json!({"task_id": "nope", "profile_id": t.profile_id}),
    );
    b.idle().await;
    assert!(
        service.waiting().await.is_empty(),
        "pushed what it shouldn't have"
    );
}

#[tokio::test]
async fn a_prompt_is_pushed_to_the_devices_that_want_it_and_they_arent_told_its_task_needs_attention_too()
 {
    let b = Board::new();
    let service = FakePushService::start().await;
    let phone = b
        .device(
            &service,
            "phone",
            Some(json!({"attention": true, "review": true, "prompts": "all"})),
        )
        .await;
    // Another device wants needs-attention, but no prompts: it's told of the task as before.
    let other = b
        .device(
            &service,
            "other",
            Some(json!({"attention": true, "prompts": "off"})),
        )
        .await;
    b.idle().await;
    let t = serde_json::to_value(b.project_task().await).unwrap();
    let id = t["id"].as_str().unwrap();
    b.emit(&t, json!({"running": true}));
    let request = b.prompt(
        &t,
        "r1",
        "Bash",
        json!({"command": "rm -rf /tmp/secret-stuff"}),
    );
    b.emit(
        &t,
        json!({"running": true, "status": "needs_attention", "attention_reason": "Approve Bash?"}),
    );
    b.idle().await;
    let pushes = service.waiting().await;
    let read = |path: &str, d: &Device| -> Vec<Value> {
        pushes
            .iter()
            .filter(|g| g.path == path)
            .map(|g| d.read(&g.body))
            .collect()
    };
    assert_eq!(
        read("/push/phone", &phone),
        vec![json!({
            "title": format!("WEB-{} Fix the login", t["number"]),
            "body": "Approve Bash?",
            "url": format!("/t/{id}"),
            "tag": format!("{HOST}:{id}:{request}"),
            "task_id": id,
            "event": "prompt",
            "request_id": request,
        })]
    );
    assert_eq!(
        read("/push/other", &other)
            .iter()
            .map(|m| m["event"].clone())
            .collect::<Vec<_>>(),
        vec![json!("attention")]
    );
    // No push carries a tool's input.
    assert!(!pushes.iter().any(|g| {
        let d = if g.path == "/push/phone" {
            &phone
        } else {
            &other
        };
        d.decrypt(&g.body).contains("secret-stuff")
    }));

    // A prompt the board missed the end of (its run ended) doesn't keep its task from notifying.
    b.emit(
        &t,
        json!({"running": false, "status": "in_progress", "attention_reason": null}),
    );
    b.emit(
        &t,
        json!({"running": false, "status": "needs_attention", "attention_reason": "The run failed"}),
    );
    b.idle().await;
    let later: Vec<(Value, Value)> = service
        .waiting()
        .await
        .iter()
        .filter(|g| g.path == "/push/phone")
        .map(|g| {
            let m = phone.read(&g.body);
            (m["event"].clone(), m["body"].clone())
        })
        .collect();
    assert_eq!(
        later,
        vec![(json!("attention"), json!("Needs attention: The run failed"))]
    );
}

#[tokio::test]
async fn questions_and_plans_are_pushed_without_what_they_ask_and_only_the_assistants_by_default() {
    let b = Board::new();
    let service = FakePushService::start().await;
    // Its events as a browser that subscribed before prompts sends them.
    let phone = b
        .device(
            &service,
            "phone",
            Some(json!({"attention": false, "review": false, "merge": false, "done": false})),
        )
        .await;
    b.idle().await;
    let task = b.project_task().await;
    let t = serde_json::to_value(&task).unwrap();
    b.emit(&t, json!({"running": true}));
    b.prompt(&t, "c0", "Bash", json!({}));
    b.emit(&t, json!({"running": true, "status": "needs_attention"}));
    let mine = b.assistant_of(&task).await;
    b.emit(&mine, json!({"running": true}));
    b.prompt(
        &mine,
        "c1",
        "AskUserQuestion",
        json!({"questions": [{"question": "Which account?"}]}),
    );
    b.emit(&mine, json!({"running": true, "status": "needs_attention"}));
    let msg = phone.read(&service.next().await.body);
    assert_eq!(
        (msg["task_id"].clone(), msg["body"].clone()),
        (mine["id"].clone(), json!("The agent has questions for you"))
    );
    b.prompt(
        &mine,
        "c2",
        "ExitPlanMode",
        json!({"plan": "# Plan: send it"}),
    );
    b.emit(
        &mine,
        json!({"running": true, "status": "needs_attention", "attention_reason": "Plan ready"}),
    );
    assert_eq!(
        phone.read(&service.next().await.body)["body"],
        "Plan ready for approval"
    );
    b.prompt(
        &mine,
        "c3",
        "mcp__gmail__send",
        json!({"to": "someone@example.com"}),
    );
    b.emit(
        &mine,
        json!({"running": true, "status": "needs_attention", "attention_reason": "Approve mcp__gmail__send?"}),
    );
    let got = service.next().await;
    assert_eq!(phone.read(&got.body)["body"], "Approve mcp__gmail__send?");
    assert!(!phone.decrypt(&got.body).contains("example.com"));
    // Nothing of the project task's, and each prompt once.
    b.emit(
        &mine,
        json!({"running": true, "status": "needs_attention", "attention_reason": "Still waiting"}),
    );
    b.idle().await;
    assert!(service.waiting().await.is_empty());
}

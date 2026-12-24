use axum::body::Bytes;
use axum::extract::{Path, State as Given};
use axum::http::{HeaderMap, StatusCode};
use p256::SecretKey;
use tokio::sync::mpsc;

use super::*;
use crate::testing::{Board, board};

struct Got {
    path: String,
    headers: HeaderMap,
    body: Bytes,
}
/// A push service of the test's own on 127.0.0.1.
struct Service {
    port: u16,
    answer: std::sync::Arc<Mutex<StatusCode>>,
    got: mpsc::UnboundedReceiver<Got>,
}
impl Service {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tell, got) = mpsc::unbounded_channel();
        let answer = std::sync::Arc::new(Mutex::new(StatusCode::CREATED));
        let take = async |Given((tell, answer)): Given<(mpsc::UnboundedSender<Got>, std::sync::Arc<Mutex<StatusCode>>)>,
                          Path(path): Path<String>,
                          headers: HeaderMap,
                          body: Bytes| {
            let _ = tell.send(Got { path, headers, body });
            (*held(&answer), "said the service")
        };
        let router = axum::Router::new().route("/push/{name}", axum::routing::post(take)).with_state((tell, answer.clone()));
        tokio::spawn(async move { axum::serve(listener, router).await });
        Self { port, answer, got }
    }
    fn endpoint(&self, name: &str) -> String {
        format!("http://127.0.0.1:{}/push/{name}", self.port)
    }
}

struct Device {
    key: SecretKey,
    id: String,
}
const AUTH: [u8; 16] = [7; 16];
fn device(board: &Board, endpoint: String, name: &str, events: Value) -> Device {
    let key = crypto::new_secret();
    let events = Some(serde_json::from_value(events).unwrap());
    let given = HubPushSubscribePayload { endpoint, keys: crypto::keys_of(&key, &AUTH), name: Some(name.into()), events };
    let id = subscribe(board, &given).unwrap().id;
    // They are told in the order they came, which one millisecond for two of them doesn't say.
    let at = "UPDATE push_subscriptions SET created_at = printf('2026-01-01T00:00:%02d.000Z', rowid) WHERE id = ?";
    board.tx(|t| t.run(at, [&id])).unwrap();
    Device { key, id }
}
fn off(more: Value) -> Value {
    let mut all = json!({"attention": false, "review": false, "merge": false, "done": false, "reports": false});
    all.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    all
}
/// Who is pushed what, by their names.
fn told(pushes: Vec<Push>) -> Vec<(Vec<String>, String)> {
    let one = |p: Push| (p.to.into_iter().map(|d| d.name).collect::<Vec<_>>(), p.message["body"].as_str().unwrap().to_owned());
    pushes.into_iter().map(one).filter(|(to, _)| !to.is_empty()).collect()
}
struct Seer<'a> {
    board: &'a Board,
    me: Watching,
}
impl<'a> Seer<'a> {
    fn new(board: &'a Board) -> Self {
        Self { board, me: Watching::start(board).unwrap() }
    }
    fn pushes(&mut self, e: Value) -> Vec<Push> {
        self.me.event(self.board, &e).unwrap()
    }
    fn is(&mut self, t: &Task, fields: Value) -> Vec<(Vec<String>, String)> {
        let mut task = serde_json::to_value(t).unwrap();
        task.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        told(self.pushes(json!({"type": "task", "task": task})))
    }
    fn asks(&mut self, t: &Task, id: &str, tool: &str, input: Value, why: &str) -> Vec<Push> {
        self.board
            .tx(|c| {
                let cols = Cols::new().set("id", id).set("task_id", &t.id).set("write_no", 0).set("tool_name", tool);
                let cols = cols.set("input", input.to_string()).set("kind", "tool").set("call_id", format!("call-{id}"));
                c.insert("permission_requests", &cols.set("status", "pending").set("created_at", time::now())).map(drop)
            })
            .unwrap();
        let mut task = serde_json::to_value(t).unwrap();
        task.as_object_mut().unwrap().extend(json!({"running": true, "status": "needs_attention", "attention_reason": why}).as_object().unwrap().clone());
        self.pushes(json!({"type": "task", "task": task}))
    }
}
fn to(name: &str, body: &str) -> Vec<(Vec<String>, String)> {
    vec![(vec![name.to_owned()], body.to_owned())]
}

#[tokio::test]
async fn devices_subscribe_and_choose_what_they_are_told() {
    let board = board().await;
    let first = info(&board).unwrap();
    assert_eq!((unb64(&first.public_key).unwrap().len(), first.subscriptions.len()), (65, 0));
    assert_eq!(
        Vapid::read(&board.read(|t| Ok(t.one::<String>("SELECT value FROM settings WHERE key = 'vapid_key'", [])?.unwrap())).unwrap()).unwrap().public,
        vapid(&board).unwrap().public
    );

    let given = |endpoint: &str, keys: &PushKeys| HubPushSubscribePayload { endpoint: endpoint.into(), keys: keys.clone(), ..Default::default() };
    let (keys, endpoint) = (crypto::keys_of(&crypto::new_secret(), &AUTH), "https://push.example.com/send/abc");
    let made = subscribe(&board, &HubPushSubscribePayload { name: Some(" Pixel ".into()), ..given(endpoint, &keys) }).unwrap();
    assert_eq!((made.events, made.name.as_str()), (rules::usual(), "Pixel"));
    let patch = |v: Value| Some(serde_json::from_value(v).unwrap());
    let updated = update(
        &board,
        &HubPushUpdatePayload { id: made.id.clone(), events: patch(json!({"merge": true, "replies": true, "reports": false})), ..Default::default() },
    );
    let events = PushEvents { merge: true, replies: true, reports: false, ..rules::usual() };
    assert_eq!(updated.unwrap().events, events);
    let again = subscribe(&board, &given(endpoint, &keys)).unwrap();
    assert_eq!((&again.id, again.events, info(&board).unwrap().subscriptions.len()), (&made.id, events, 1));

    let bad = |p256dh: Vec<u8>, auth: Vec<u8>| PushKeys { p256dh: b64(&p256dh), auth: b64(&auth) };
    let own = unb64(&keys.p256dh).unwrap();
    for (endpoint, keys, why) in [
        ("http://push.example.com/x", keys.clone(), "https"),
        ("not a url", keys.clone(), "URL"),
        (endpoint, bad(vec![4; 65], vec![1; 16]), "p256dh"),
        (endpoint, bad(own, vec![1; 8]), "auth"),
    ] {
        assert!(subscribe(&board, &given(endpoint, &keys)).unwrap_err().text().contains(why));
    }
    board.tx(|t| t.run("UPDATE push_subscriptions SET events = '{\"attention\":true,\"review\":true,\"merge\":false,\"done\":false}'", [])).unwrap();
    assert_eq!(info(&board).unwrap().subscriptions[0].events, PushEvents { reports: false, ..rules::usual() });
    unsubscribe(&board, &made.id).unwrap();
    assert!(matches!(unsubscribe(&board, &made.id), Err(Error::NotFound { .. })));
    assert!(matches!(update(&board, &HubPushUpdatePayload { id: made.id, ..Default::default() }), Err(Error::NotFound { .. })));
}

#[tokio::test]
async fn what_a_device_is_sent_and_what_the_service_answers() {
    let board = board().await;
    let mut service = Service::start().await;
    let phone = device(&board, service.endpoint("phone"), "phone", json!({"merge": true}));
    test(&board, &phone.id).await.unwrap();
    let got = service.got.recv().await.unwrap();
    let said: Value = serde_json::from_str(&crypto::decrypt(&phone.key, &AUTH, &got.body)).unwrap();
    let wanted = json!({"title": "Huntaway", "body": "Push notifications work on this device.", "url": "/settings/notifications", "tag": "test"});
    assert_eq!((got.path.as_str(), said), ("phone", wanted));
    let header = |name: &str| got.headers[name].to_str().unwrap();
    assert_eq!((header("content-encoding"), header("ttl"), header("urgency"), header("topic").len()), ("aes128gcm", "86400", "high", 32));
    assert!(header("authorization").starts_with("vapid t=") && header("authorization").ends_with(&info(&board).unwrap().public_key));
    assert!(info(&board).unwrap().subscriptions[0].last_sent_at.is_some());

    *held(&service.answer) = StatusCode::INTERNAL_SERVER_ERROR;
    let why = "the push service answered 500: said the service";
    assert!(matches!(test(&board, &phone.id).await, Err(Error::External { reason, .. }) if reason == why));
    assert_eq!(info(&board).unwrap().subscriptions[0].last_error.as_deref(), Some(why));
    *held(&service.answer) = StatusCode::GONE;
    assert!(test(&board, &phone.id).await.is_err());
    assert!(info(&board).unwrap().subscriptions.is_empty());
}

#[tokio::test]
async fn what_the_board_says_reaches_the_devices() {
    let board = board().await;
    board.thread("t");
    let mut service = Service::start().await;
    let phone = device(&board, service.endpoint("phone"), "phone", json!({}));
    crate::app::spawn("push", watching(App::clone(&board)));
    // It watches from its first turn on.
    tokio::task::yield_now().await;
    let patch = TaskPatch { status: Some(Status::NeedsAttention), ..TaskPatch::default() };
    crate::tasks::update(&board, "t", &patch, &crate::platform::changes::Actor::Board).await.unwrap();
    let got = service.got.recv().await.unwrap();
    let said: Value = serde_json::from_str(&crypto::decrypt(&phone.key, &AUTH, &got.body)).unwrap();
    assert_eq!((said["event"].as_str(), said["task_id"].as_str(), said["url"].as_str()), (Some("attention"), Some("t"), Some("/t/t")));
}

#[tokio::test(start_paused = true)]
async fn a_tasks_moves_are_told_but_not_the_users_own() {
    let board = board().await;
    board.thread("t");
    device(&board, "https://p.example.com/1".into(), "phone", json!({"review": false, "merge": true, "done": true}));
    device(&board, "https://p.example.com/2".into(), "reviewer", off(json!({"review": true})));
    let t = crate::tasks::get(&board, "t").unwrap();
    let mut seer = Seer::new(&board);
    let mut task = serde_json::to_value(&t).unwrap();
    task.as_object_mut()
        .unwrap()
        .extend(json!({"status": "needs_attention", "attention_reason": "Approve Bash?", "running": true}).as_object().unwrap().clone());
    let pushes = seer.pushes(json!({"type": "task", "task": task}));
    let tag = format!("{}:t", board.identity.host_id);
    let title = format!("{} {}", t.key, t.title);
    assert_eq!(
        pushes[0].message,
        json!({"title": title, "body": "Needs attention: Approve Bash?", "url": "/t/t", "tag": tag, "task_id": "t", "event": "attention"})
    );
    assert!(pushes[0].urgent && pushes[0].to.len() == 1);

    note_move(&board, "t", Status::ReadyForMerge);
    assert_eq!(seer.is(&t, json!({"status": "ready_for_merge"})), []);
    assert_eq!(seer.is(&t, json!({"status": "done", "resolution": "done"})), to("phone", "Done"));
    note_move(&board, "t", Status::ReadyForMerge);
    tokio::time::advance(secs(16)).await;
    assert_eq!(seer.is(&t, json!({"status": "ready_for_merge"})), to("phone", "Ready for merge"));
    assert_eq!(seer.is(&t, json!({"status": "needs_attention", "attention_reason": "Stopped by user"})), []);

    // Its review starts in the moment after it ends, and only when that has passed is it ready.
    let review = |state: &str| json!({"status": "in_review", "running": false, "review": {"thread_id": "r", "state": state, "head": null, "summary": null, "issues": [], "fixes": 0, "extra_rounds": 0, "updated_at": time::now(), "reviewers": []}});
    seer.is(&t, json!({"status": "in_progress", "running": true}));
    assert_eq!(seer.is(&t, json!({"status": "in_review", "running": false})), []);
    seer.is(&t, review("running"));
    assert!(seer.me.due().is_some());
    seer.is(&t, review("passed"));
    tokio::time::advance(secs(4)).await;
    assert_eq!(told(seer.me.reviews(&board).unwrap()), []);
    tokio::time::advance(secs(1)).await;
    assert_eq!(told(seer.me.reviews(&board).unwrap()), to("reviewer", "Ready to review: its review passed"));
    assert!(seer.me.due().is_none());
}

#[tokio::test]
async fn reports_and_replies_go_to_who_wants_them() {
    let board = board().await;
    board.thread("a");
    board.thread("t");
    device(&board, "https://p.example.com/1".into(), "reporter", off(json!({"reports": true})));
    device(&board, "https://p.example.com/2".into(), "replier", off(json!({"replies": true})));
    let mut seer = Seer::new(&board);
    let report = |outcome: &str, text: &str| json!({"type": "routine_report", "id": "m1", "task_id": "run", "automation": "Morning brief", "outcome": outcome, "text": text});
    let said = seer.pushes(report("reported", "## Today\n\n**Dentist at 9:30**; two mails need you.")).remove(0).message;
    let tag = format!("{}:run:report:m1", board.identity.host_id);
    assert_eq!(said, json!({"title": "Morning brief", "body": "Today", "url": "/t/run", "tag": tag, "task_id": "run", "event": "report"}));
    assert_eq!(told(seer.pushes(report("failed", "Out of usage"))), to("reporter", "Failed: Out of usage"));
    assert_eq!(told(seer.pushes(report("asked", "Which calendar?"))), []);
    board.tx(|t| t.run("UPDATE tasks SET task_type = 'assistant' WHERE id = 'a'", [])).unwrap();
    let reply = |id: &str| json!({"type": "assistant_reply", "task_id": id, "profile_id": "p"});
    assert_eq!(told(seer.pushes(reply("a"))), to("replier", "Replied"));
    assert_eq!(told(seer.pushes(reply("t"))), []);
    assert_eq!(told(seer.pushes(reply("nope"))), []);
}

#[tokio::test]
async fn an_approval_is_told_once_and_without_what_it_would_do() {
    let board = board().await;
    board.thread("a");
    board.thread("t");
    board.tx(|t| t.run("UPDATE tasks SET task_type = 'assistant' WHERE id = 'a'", [])).unwrap();
    let all = device(&board, "https://p.example.com/1".into(), "all", json!({"prompts": "all"}));
    device(&board, "https://p.example.com/2".into(), "none", json!({"prompts": "off"}));
    device(&board, "https://p.example.com/3".into(), "assistants", off(json!({})));
    let (t, a) = (crate::tasks::get(&board, "t").unwrap(), crate::tasks::get(&board, "a").unwrap());
    let mut seer = Seer::new(&board);
    let pushes = seer.asks(&t, "r1", "Bash", json!({"command": "rm -rf /tmp/secret-stuff"}), "Approve Bash?");
    assert_eq!((&pushes[0].message["request_id"], &pushes[0].message["event"]), (&json!("r1"), &json!("prompt")));
    assert!(!pushes.iter().any(|p| p.message.to_string().contains("secret-stuff")));
    assert_eq!(told(pushes), [to("all", "Approve Bash?"), to("none", "Needs attention: Approve Bash?")].concat());
    seer.is(&t, json!({"running": false, "status": "in_progress"}));
    let failed = seer.is(&t, json!({"running": false, "status": "needs_attention", "attention_reason": "The run failed"}));
    assert_eq!(failed, vec![(vec!["all".to_owned(), "none".to_owned()], "Needs attention: The run failed".to_owned())]);

    unsubscribe(&board, &all.id).unwrap();
    let mut ask = |id: &str, tool: &str| {
        told(seer.asks(&a, id, tool, json!({}), "Waits")).into_iter().filter(|(to, _)| to[0] == "assistants").map(|(_, said)| said).collect::<Vec<_>>()
    };
    assert_eq!(ask("c1", "AskUserQuestion"), ["The agent has questions for you"]);
    assert_eq!(ask("c2", "ExitPlanMode"), ["Plan ready for approval"]);
    assert_eq!(ask("c3", "mcp__gmail__send"), ["Approve mcp__gmail__send?"]);
    assert_eq!(ask("c3b", "Bash").len(), 1);
}

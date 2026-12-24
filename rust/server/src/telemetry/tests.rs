use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Query as Params, State as Given};
use axum::http::{HeaderMap, StatusCode};

use super::*;
use crate::testing::{Board, board, board_with};

const AT: &str = "2026-11-08T10:00:00.000Z";
const TASK: &str = "11111111-1111-1111-1111-111111111111";
const WORK: &str = "22222222-2222-2222-2222-222222222222";

struct Insert {
    params: BTreeMap<String, String>,
    headers: HeaderMap,
    rows: Vec<Value>,
}
impl Insert {
    fn token(&self) -> &str {
        &self.params["insert_deduplication_token"]
    }
}
/// How it answers: wrongly, as many times.
#[derive(Clone, Copy)]
struct Wrong(u16, u32, u32);
#[derive(Default)]
struct Took {
    inserts: Vec<Insert>,
    wrong: Option<Wrong>,
}
/// A ClickHouse of the test's own on 127.0.0.1.
struct Fake {
    url: String,
    took: Arc<Mutex<Took>>,
}
impl Fake {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let took = Arc::new(Mutex::new(Took::default()));
        let take = async |Given(took): Given<Arc<Mutex<Took>>>, Params(params): Params<BTreeMap<String, String>>, headers: HeaderMap, body: Bytes| {
            let mut took = held(&took);
            if let Some(Wrong(status, code, times)) = took.wrong {
                took.wrong = (times > 1).then_some(Wrong(status, code, times - 1));
                let said = format!("Code: {code}. DB::Exception: failed on purpose (version 26.1.1.1 (official build))");
                return (StatusCode::from_u16(status).unwrap(), [("x-clickhouse-exception-code", code.to_string())], said);
            }
            let body = if headers.contains_key("content-encoding") { otlp::gunzip(&body).unwrap() } else { body.to_vec() };
            let rows = String::from_utf8(body).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
            took.inserts.push(Insert { params, headers, rows });
            (StatusCode::OK, [("x-clickhouse-exception-code", String::new())], String::new())
        };
        let router = axum::Router::new().route("/", axum::routing::post(take)).with_state(took.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        Self { url, took }
    }
    fn fails(&self, wrong: Option<Wrong>) {
        held(&self.took).wrong = wrong;
    }
    fn inserts<T>(&self, f: impl FnOnce(&[Insert]) -> T) -> T {
        f(&held(&self.took).inserts)
    }
}

fn history(board: &Board) {
    board
        .tx(|t| {
            t.execute_batch(&format!(
                "UPDATE profiles SET name = 'personal', telemetry = 1, telemetry_titles = 1, created_at = '{AT}' WHERE id = 'p';
                 INSERT INTO profiles (id, name, created_at, telemetry, telemetry_titles) VALUES ('w', 'work', '{AT}', 0, 0);
                 INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
                   VALUES ('proj', 'p', 'Huntaway', 'HA', '/x', '/x', '/x', '{AT}');
                 INSERT INTO tasks (id, profile_id, project_id, number, title, status, last_activity_at, created_at, updated_at) VALUES
                   ('{TASK}', 'p', 'proj', 1, 'Secret plans', 'todo', '{AT}', '{AT}', '{AT}'), ('{WORK}', 'w', NULL, 1, 'Work', 'todo', '{AT}', '{AT}', '{AT}');"
            ))?;
            Ok(())
        })
        .unwrap();
}
fn patch(fields: Value) -> TelemetryPatch {
    serde_json::from_value(fields).unwrap()
}
async fn sending() -> (Board, Fake) {
    let (board, fake) = (board().await, Fake::start().await);
    history(&board);
    update(&board, &patch(json!({"url": fake.url, "user": "huntaway_h", "password": "pw"}))).unwrap();
    (board, fake)
}
fn event(board: &Board, row: Value) {
    emit(board, "events", row);
}
fn failed_with(board: &Board, error: &str) {
    event(board, json!({"event": "error", "error": error}));
}
fn outbox(board: &Board, target: &str) -> Vec<Value> {
    let rows: Vec<String> = board.read(|t| t.list("SELECT row FROM telemetry_outbox WHERE target = ? ORDER BY id", [target])).unwrap();
    rows.iter().map(|r| serde_json::from_str(r).unwrap()).collect()
}
fn of(board: &Board, task: &str, status: &str) {
    board
        .tx(|t| {
            of_task(t, task, json!({"event": "task_status", "status": status}));
            Ok(())
        })
        .unwrap();
}
fn setting(board: &Board, key: &str) -> Option<String> {
    board.read(|t| get(t, key)).unwrap()
}

#[tokio::test]
async fn nothing_is_kept_without_a_clickhouse() {
    let board = board().await;
    history(&board);
    event(&board, json!({"event": "server_start"}));
    of(&board, TASK, "in_progress");
    log_line(&board, &log::Line { at: AT.into(), level: "warn", module: "x".into(), text: "something".into() });
    assert!(TABLES.iter().all(|t| outbox(&board, t).is_empty()));
    assert_eq!(status(&board).unwrap().state, State_::Off);
}

#[tokio::test]
async fn a_profile_chooses_what_is_sent() {
    let (board, _fake) = sending().await;
    of(&board, TASK, "in_progress");
    of(&board, WORK, "in_progress");
    let rows = outbox(&board, "events");
    let r = &rows[0];
    assert_eq!((rows.len(), &r["profile"], &r["task_key"], &r["project_key"]), (1, &json!("personal"), &json!("HA-1"), &json!("HA")));
    assert_eq!((&r["task_title"], &r["host_id"]), (&json!("Secret plans"), &json!(board.identity.host_id)));
    assert!(r["ts"].as_str().unwrap().len() == 23 && !r["ts"].as_str().unwrap().contains(['T', 'Z']));
    board.tx(|t| t.run("UPDATE profiles SET telemetry_titles = 0", [])).unwrap();
    of(&board, TASK, "done");
    assert_eq!(outbox(&board, "events")[1]["task_title"], "");
    board.tx(|t| t.run("UPDATE profiles SET telemetry = 0", [])).unwrap();
    of(&board, TASK, "todo");
    assert_eq!(outbox(&board, "events").len(), 2);
}

#[tokio::test]
async fn rows_go_in_batches_under_a_name() {
    let (board, fake) = sending().await;
    for n in 0..5 {
        event(&board, json!({"event": "error", "error": format!("e{n}"), "attrs": {"n": n, "empty": ""}}));
    }
    emit(&board, "metrics", json!({"name": "rss_bytes", "value": 1, "labels": {}}));
    flush(&board).await;
    let host = &board.identity.host_id;
    fake.inserts(|all| {
        assert_eq!((all.len(), all[0].params["query"].as_str(), all[0].params["database"].as_str()), (2, "INSERT INTO events FORMAT JSONEachRow", "huntaway"));
        assert_eq!((all[0].rows.len(), all[1].params["query"].as_str()), (5, "INSERT INTO metrics FORMAT JSONEachRow"));
        assert_eq!((&all[0].headers["x-clickhouse-user"], &all[0].headers["x-clickhouse-key"]), (&"huntaway_h".parse().unwrap(), &"pw".parse().unwrap()));
        assert!(all[0].token().starts_with(&format!("{host}:events:1-5:")) && !all[0].headers.contains_key("content-encoding"));
        assert_eq!(all[0].rows[2]["attrs"], json!({"n": "2"}));
    });
    let now = status(&board).unwrap();
    assert_eq!((now.state, now.sent, now.queued["events"]), (State_::Ok, 6, 0));
    failed_with(&board, "b");
    flush(&board).await;
    assert!(fake.inserts(|all| all[2].token().starts_with(&format!("{host}:events:7-7:"))));
    for _ in 0..50 {
        emit(&board, "logs", json!({"level": "warn", "module": "x", "message": "y".repeat(100)}));
    }
    flush(&board).await;
    assert!(fake.inserts(|all| all[3].headers["content-encoding"] == "gzip" && all[3].rows.len() == 50));
}

#[tokio::test]
async fn what_failed_is_sent_again_as_it_was() {
    let (board, fake) = sending().await;
    for n in 0..3 {
        failed_with(&board, &format!("first {n}"));
    }
    fake.fails(Some(Wrong(503, 0, 1)));
    flush(&board).await;
    let now = status(&board).unwrap();
    assert_eq!((now.state, now.next_attempt_at.is_some(), now.queued["events"]), (State_::Retrying, true, 3));
    failed_with(&board, "later");
    flush(&board).await;
    fake.inserts(|all| {
        let said = |i: usize| all[i].rows.iter().map(|r| r["error"].as_str().unwrap()).collect::<Vec<_>>();
        assert_eq!((said(0), said(1)), (vec!["first 0", "first 1", "first 2"], vec!["later"]));
        assert!(all[0].token().contains(":events:1-3:") && all[1].token().contains(":events:4-4:"));
    });
    for n in 0..25 {
        failed_with(&board, &n.to_string());
    }
    cap(&board, 10, 1 << 20).unwrap();
    let left = outbox(&board, "events");
    assert_eq!((left.len(), &left[0]["error"], setting(&board, DROPPED).as_deref()), (9, &json!("16"), Some("16")));
}

#[tokio::test]
async fn a_wrong_setup_waits_and_bad_rows_are_dropped() {
    let (board, fake) = sending().await;
    failed_with(&board, "x");
    fake.fails(Some(Wrong(403, 516, 1)));
    flush(&board).await;
    let now = status(&board).unwrap();
    assert_eq!((now.state, now.queued["events"], now.last_error.as_deref()), (State_::Error, 1, Some("Code 516: failed on purpose")));
    assert!(time::parse(&now.next_attempt_at.unwrap()).unwrap() - time::now_ms() > 25 * 60_000);
    fake.fails(Some(Wrong(400, 27, 1)));
    update(&board, &patch(json!({"user": "huntaway_h"}))).unwrap();
    flush(&board).await;
    let rows = outbox(&board, "events");
    assert_eq!((rows.len(), &rows[0]["event"], &rows[0]["attrs"]), (1, &json!("telemetry_dropped"), &json!({"rows": "1"})));
    flush(&board).await;
    assert_eq!(fake.inserts(|all| all[0].rows[0]["event"].clone()), "telemetry_dropped");
    assert_eq!(status(&board).unwrap().dropped, 0);
}

#[tokio::test]
async fn its_settings() {
    let (board, fake) = sending().await;
    let now = update(&board, &patch(json!({"password": " spaced "}))).unwrap();
    assert_eq!((setting(&board, PASSWORD).as_deref(), now.has_password), (Some(" spaced "), true));
    assert!(!json!(now).to_string().contains("spaced"));
    sample(&board).unwrap();
    let names: Vec<_> = outbox(&board, "metrics").iter().map(|r| r["name"].as_str().unwrap().to_owned()).collect();
    assert_eq!(names.iter().filter(|n| ["runs_running", "tasks_needing_attention", "telemetry_outbox_rows"].contains(&n.as_str())).count(), 3);
    assert_eq!(test(&board, &patch(json!({}))).await.unwrap(), TelemetryTestResult { ok: true, error: None });
    fake.fails(Some(Wrong(404, 60, 1)));
    let tried = test(&board, &patch(json!({"url": fake.url, "user": "other", "password": "x"}))).await.unwrap();
    assert!(!tried.ok && tried.error.unwrap().contains("telemetry init"));
    failed_with(&board, "x");
    let now = update(&board, &patch(json!({"url": null}))).unwrap();
    assert_eq!((now.state, now.queued["events"]), (State_::Off, 0));
    for (fields, said) in [
        (json!({"url": "http://u:p@host:8123"}), "own fields"),
        (json!({"url": "http://host:8123/db"}), "own field"),
        (json!({"url": "ftp://x"}), ""),
        (json!({"database": "no-dashes"}), "database name"),
    ] {
        assert!(update(&board, &patch(fields)).unwrap_err().text().contains(said));
    }
}

#[tokio::test]
async fn the_log_is_sent_by_its_level() {
    let (board, _fake) = sending().await;
    let say = |level: &'static str, module: &str, text: &str| {
        // A second of their own for all of them.
        held(&board.telemetry.second).at = time::now_ms() / 1000;
        log_line(&board, &log::Line { at: AT.into(), level, module: module.into(), text: text.into() });
    };
    let run = "11111111-2222-3333-4444-555555555555";
    say("info", "huntaway", "listening");
    say("warn", "tokens", "couldn't keep");
    say("error", "runs", &format!("task={TASK} run={run}: broke"));
    say("error", "runs", &format!("task={WORK}: broke in /home/me/work"));
    say("warn", "telemetry", "sending to ClickHouse failed");
    let got = outbox(&board, "logs");
    assert_eq!(got.iter().map(|r| r["module"].as_str().unwrap()).collect::<Vec<_>>(), ["tokens", "runs"]);
    assert_eq!((&got[1]["task_id"], &got[1]["run_id"]), (&json!(TASK), &json!(run)));
    update(&board, &patch(json!({"logs": "info"}))).unwrap();
    say("info", "huntaway", "listening");
    assert_eq!(outbox(&board, "logs").len(), 3);

    *held(&board.telemetry.second) = Second { at: time::now_ms() / 1000 - 1, taken: LOG_LINES, left: 50 };
    log_line(&board, &log::Line { at: AT.into(), level: "warn", module: "x".into(), text: "after".into() });
    let got = outbox(&board, "logs");
    assert!(got[3]["message"].as_str().unwrap().starts_with("50 log lines weren't sent"));
    assert_eq!(got[4]["message"], "after");
}

#[tokio::test]
async fn an_address_from_the_command_line() {
    let fake = Fake::start().await;
    let url = format!("{}/hosts", fake.url.replace("http://", "http://writer:secret@"));
    let board = board_with(|c| c.telemetry_url = Some(url)).await;
    reload(&board).unwrap();
    event(&board, json!({"event": "server_start"}));
    flush(&board).await;
    let now = status(&board).unwrap();
    assert_eq!((now.from, now.flag_url), (Some(From::Flag), Some(format!("{}/hosts", fake.url))));
    fake.inserts(|all| assert_eq!((all[0].params["database"].as_str(), &all[0].headers["x-clickhouse-user"]), ("hosts", &"writer".parse().unwrap())));
    let since = setting(&board, SINCE).unwrap();
    board
        .tx(|t| {
            assert!(!began_since(t, "1970-01-01T00:00:00.000Z") && began_since(t, &since));
            Ok(())
        })
        .unwrap();
}

#[tokio::test]
async fn agents_are_asked_for_their_events() {
    let (board, _fake) = sending().await;
    let home = board.config.home.clone();
    let (claude, codex) = (format!("{home}/claude"), format!("{home}/codex"));
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::create_dir_all(&codex).unwrap();
    let env = |task: &str| board.tx(|t| Ok(claude_env(&board, t, task, "run-1", Some(&claude)))).unwrap();
    let overrides = || board.tx(|t| Ok(codex_overrides(&board, t, TASK, "run-1", Some(&codex)))).unwrap();
    let all: BTreeMap<_, _> = env(TASK).into_iter().collect();
    let secret = board.identity.run_secret("run-1");
    assert_eq!(all["OTEL_EXPORTER_OTLP_LOGS_HEADERS"], Some(format!("Authorization=Bearer%20{secret}")));
    assert!(all["OTEL_EXPORTER_OTLP_LOGS_ENDPOINT"].as_ref().unwrap().ends_with("/api/otlp/run-1/v1/logs"));
    assert_eq!((env(WORK).len(), overrides().len()), (0, 3));
    std::fs::write(format!("{claude}/settings.json"), r#"{"env":{"OTEL_EXPORTER_OTLP_ENDPOINT":"https://corp"}}"#).unwrap();
    std::fs::write(format!("{codex}/config.toml"), "model = \"x\"\n\n[otel]\nenvironment = \"corp\"\n").unwrap();
    assert_eq!((env(TASK).len(), overrides().len()), (0, 0));
    std::fs::write(format!("{claude}/settings.json"), "{}").unwrap();
    assert_eq!(env(TASK).len(), 8);
    update(&board, &patch(json!({"agents": false}))).unwrap();
    assert_eq!(env(TASK).len(), 0);
}

#[test]
fn clickhouse() {
    let p = split("http://a%40b:p%3Aw@host:8123/db/").unwrap();
    assert_eq!((p.url.as_str(), p.user.as_str(), p.password.as_str(), p.database.as_deref()), ("http://host:8123", "a@b", "p:w", Some("db")));
    let p = split("https://host").unwrap();
    assert_eq!((p.url.as_str(), p.user.as_str(), p.database), ("https://host", "", None));
    assert!(split("ftp://x").is_err());
    let failed = |status, code| Failed { why: String::new(), status, code: Some(code).filter(|c| *c > 0) };
    let of_setup = [(403, 516), (404, 115), (400, 62), (503, 0), (429, 0)].map(|(s, c)| failed(s, c).is_of_the_setup());
    assert_eq!(of_setup, [true, true, true, false, false]);
    assert!(failed(400, 27).is_of_the_rows() && !failed(503, 0).is_of_the_rows());
    assert_eq!(clickhouse::statements().len(), TABLES.len());
    assert_eq!(
        words(&json!({"a": 1, "b": "", "c": null, "d": {"e": true}, "f": false, "g": 12.0})),
        json!({"a": "1", "d": "{\"e\":true}", "f": "false", "g": "12"})
    );
}

#[test]
fn how_late_things_were() {
    let lag = lag::Lag::default();
    (1..=100).for_each(|ms| lag.add(f64::from(ms), 100.0));
    let report = lag.report(100.0, true);
    let d = report.delay_ms.unwrap();
    assert_eq!((d.count, d.min, d.mean, d.p50, d.p90, d.p99, d.max), (100, 1.0, 50.5, 50.0, 90.0, 99.0, 100.0));
    assert_eq!(report.stalls.iter().map(|s| s.ms).collect::<Vec<_>>(), [100.0]);
    assert_eq!((lag.minute(), lag.minute()), (Some([50.0, 99.0, 100.0]), None));
    let after = lag.report(100.0, false);
    assert!(after.delay_ms.is_none() && after.stalls.is_empty());
}

fn attributes(of: Value) -> Value {
    let value = |v: &Value| match v {
        Value::String(_) => json!({"stringValue": v}),
        Value::Bool(_) => json!({"boolValue": v}),
        v if v.is_f64() => json!({"doubleValue": v}),
        v => json!({"intValue": v.to_string()}),
    };
    of.as_object().unwrap().iter().map(|(k, v)| json!({"key": k, "value": value(v)})).collect()
}
fn otlp_logs(resource: Value, records: &[Value]) -> Value {
    let records: Vec<_> = records.iter().map(|r| json!({"attributes": attributes(r.clone())})).collect();
    json!({"resourceLogs": [{"resource": {"attributes": attributes(resource)}, "scopeLogs": [{"logRecords": records}]}]})
}
fn from_claude() -> Value {
    otlp_logs(
        json!({"service.name": "claude-code", "service.version": "2.1.300", "host.name": "laptop"}),
        &[
            json!({
                "event.name": "api_request", "event.timestamp": AT, "session.id": "sess-1", "prompt.id": "prompt-1", "user.email": "me@example.com",
                "user.account_uuid": "acct", "organization.id": "org", "model": "claude-opus-5-5", "cost_usd": 0.25, "duration_ms": 1200,
                "request_id": "req_1", "input_tokens": 10, "output_tokens": 20, "cache_read_tokens": 300, "cache_creation_tokens": 40,
            }),
            json!({"event.name": "tool_result", "tool_name": "Bash", "success": "false", "duration_ms": 50, "error": "rm: /home/me/secret: denied"}),
            json!({"event.name": "user_prompt", "prompt_length": 12, "prompt": "my secret"}),
        ],
    )
}

#[test]
fn what_agents_say_without_who_they_are_or_what_they_saw() {
    let rows = otlp::rows(&from_claude(), AT);
    let (api, tool, prompt) = (&rows[0], &rows[1], &rows[2]);
    for (key, want) in [("event", "api_request"), ("runtime", "claude"), ("agent_version", "2.1.300"), ("session_id", "sess-1"), ("prompt_id", "prompt-1")] {
        assert_eq!(api[key], want);
    }
    assert_eq!((&api["cost_usd"], &api["cache_write_tokens"], &api["attrs"]), (&json!(0.25), &json!(40), &json!({"request_id": "req_1"})));
    assert_eq!((&tool["tool"], &tool["success"], &tool["error"]), (&json!("Bash"), &json!(0), &json!("")));
    assert_eq!(words(&prompt["attrs"]), json!({"prompt_length": "12"}));
    let codex = otlp_logs(
        json!({"service.name": "codex_app_server", "service.version": "0.200.0"}),
        &[
            json!({
                "event.name": "codex.tool_result", "conversation.id": "conv-1", "user.email": "me@example.com", "user.account_id": "acct",
                "tool_name": "shell", "arguments": "cat ~/.ssh/id_rsa", "output": "-----BEGIN", "success": "true", "duration_ms": 7,
            }),
            json!({
                "event.name": "codex.sse_event", "conversation.id": "conv-1", "event.kind": "response.completed", "model": "gpt-5.5",
                "input_token_count": 100, "output_token_count": 5, "cached_token_count": 80, "reasoning_token_count": 2,
            }),
        ],
    );
    let codex = otlp::rows(&codex, AT);
    let r = &codex[0];
    assert_eq!((&r["event"], &r["runtime"], &r["session_id"], &r["success"]), (&json!("tool_result"), &json!("codex"), &json!("conv-1"), &json!(1)));
    let r = &codex[1];
    assert_eq!((&r["input_tokens"], &r["cache_read_tokens"], &r["reasoning_tokens"]), (&json!(100), &json!(80), &json!(2)));
    assert_eq!(r["attrs"], json!({"event.kind": "response.completed"}));
    let all = format!("{}{}", json!(rows), json!(codex));
    for secret in ["me@example.com", "acct", "\"org", "laptop", "my secret", "/home/me/secret", "id_rsa", "BEGIN"] {
        assert!(!all.contains(secret), "{secret}");
    }
    assert!(otlp::rows(&json!({"nonsense": true}), AT).is_empty());
}

#[tokio::test]
async fn a_run_sends_only_with_its_own_secret() {
    let (board, _fake) = sending().await;
    let sql = format!(
        "INSERT INTO runs (id, task_id, status, created_at) VALUES ('run', '{TASK}', 'running', '{AT}'), ('other', '{TASK}', 'running', '{AT}'),
           ('work', '{WORK}', 'running', '{AT}')"
    );
    board.tx(|t| t.run(&sql, [])).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/api/otlp", listener.local_addr().unwrap());
    let router = crate::http::router(App::clone(&board));
    tokio::spawn(async move { axum::serve(listener, router).await });
    let post = async |run: &str, secret: &str, signal: &str, kind: &str| {
        let sent = board.http.post(format!("{base}/{run}/v1/{signal}")).bearer_auth(secret).header("content-type", kind);
        let answer = sent.body(from_claude().to_string()).send().await.unwrap();
        (answer.status().as_u16(), answer.text().await.unwrap())
    };
    let (own, json) = (board.identity.run_secret("run"), "application/json");
    assert_eq!(post("run", &board.identity.run_secret("other"), "logs", json).await.0, 401);
    assert_eq!(post("run", &own, "logs", "application/x-protobuf").await.0, 415);
    assert_eq!(post("run", &own, "logs", json).await, (200, "{}".into()));
    let rows = outbox(&board, "agent_events");
    assert_eq!((rows.len(), &rows[0]["run_id"], &rows[0]["task_key"]), (3, &json!("run"), &json!("HA-1")));
    assert_eq!(post("work", &board.identity.run_secret("work"), "logs", json).await.0, 200);
    assert_eq!(post("run", &own, "metrics", json).await.0, 200);
    assert_eq!(post("run", &own, "other", json).await.0, 404);
    assert_eq!(outbox(&board, "agent_events").len(), 3);
}

#[tokio::test]
async fn what_came_before() {
    let board = board().await;
    history(&board);
    let (since, after) = ("2027-06-01T00:00:00.000Z", "2027-06-01T00:00:01.000Z");
    board
        .tx(|t| {
            let runs = [("t1", TASK, AT, Some(AT)), ("t2", TASK, AT, Some(after)), ("t3", TASK, AT, None), ("t4", TASK, after, Some(after)), ("w1", WORK, AT, Some(AT))];
            for (id, task, started, counted) in runs {
                let sql = "INSERT INTO runs (id, task_id, status, saw_result, created_at, ended_at, usage_at) VALUES (?1, ?2, 'exited', 1, ?3, ?3, ?4)";
                t.run(sql, (id, task, started, counted))?;
                t.run("INSERT INTO token_usage (run_id, model, runtime, input_tokens, output_tokens, cost_usd) VALUES (?, 'opus', 'claude', 5, 7, 0.5)", [id])?;
            }
            t.execute_batch(&format!(
                "UPDATE runs SET ended_at = '2026-11-08T10:01:00.000Z' WHERE id = 't1';
                 INSERT INTO approval_log (id, profile_id, task_id, tool_name, summary, rule, decision, outcome, answered_by, created_at, decided_at) VALUES
                   ('a', 'p', '{TASK}', 'Before', '', 'Bash', 'ask', 'allowed', 'user', '{AT}', '{AT}'),
                   ('b', 'p', '{TASK}', 'After', '', 'Bash', 'ask', 'allowed', 'user', '{AT}', '{after}');
                 INSERT INTO automations (id, profile_id, name, trigger, action, token, created_at, updated_at) VALUES ('auto', 'p', 'nightly', '{{}}', '{{}}', 't', '{AT}', '{AT}');
                 INSERT INTO automation_runs (id, automation_id, source, status, created_at, finished_at) VALUES
                   ('x', 'auto', 'schedule', 'ok', '{AT}', '{AT}'), ('y', 'auto', 'schedule', 'ok', '{AT}', '{after}');"
            ))?;
            Ok(())
        })
        .unwrap();
    let batches = board.read(|t| backfill::collect(t, since)).unwrap();
    let rows: Vec<_> = batches.iter().flat_map(|b| &b.rows).collect();
    assert_eq!(rows.iter().map(|r| r["event"].as_str().unwrap()).collect::<Vec<_>>(), ["run_usage", "run_end", "permission", "automation_run"]);
    let end = rows[1];
    assert_eq!((&end["run_id"], &end["duration_ms"], &end["cost_usd"]), (&json!("t1"), &json!(60_000), &json!(0.5)));
    assert_eq!((&end["model"], &end["task_key"], &rows[2]["tool"], &rows[3]["ts"]), (&json!("opus"), &json!("HA-1"), &json!("Before"), &json!(AT)));
    assert_eq!(board.read(|t| backfill::collect(t, since)).unwrap(), batches);
}

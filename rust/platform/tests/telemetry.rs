//! Telemetry.test.ts's and backfill.test.ts's cases (apps/server/src/platform), against a fake ClickHouse on 127.0.0.1
//! (packages/testing's `fakeClickHouse`: it keeps what it's sent, and fails on purpose when told). The exporter isn't
//! running: each test flushes and samples itself, on a clock of its own.

use std::io::Read;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use chrono::{DateTime, Utc};
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::identity::Identity;
use huntaway_platform::telemetry::{
    Host, LIMITS, Limits, LogLevel, Telemetry, backfill, row, string_map,
};
use huntaway_protocol::rpc::telemetry::{TelemetryPatch, TelemetryState, TelemetryStatusFrom};
use serde_json::{Map, Value, json};

#[derive(Debug, Clone)]
struct Insert {
    query: String,
    params: Vec<(String, String)>,
    headers: HeaderMap,
    rows: Vec<Map<String, Value>>,
}

impl Insert {
    fn param(&self, k: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
    }
    fn header(&self, k: &str) -> Option<&str> {
        self.headers.get(k).and_then(|v| v.to_str().ok())
    }
}

#[derive(Default)]
struct Fake {
    inserts: Vec<Insert>,
    /// Status, code, and how many more times (None: until cleared).
    fail: Option<(u16, i64, Option<u32>)>,
}

type Shared = Arc<Mutex<Fake>>;

async fn take(
    State(fake): State<Shared>,
    RawQuery(q): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> axum::response::Response {
    let params: Vec<(String, String)> =
        url::form_urlencoded::parse(q.unwrap_or_default().as_bytes())
            .into_owned()
            .collect();
    let mut f = fake.lock().unwrap();
    if let Some((status, code, times)) = f.fail {
        if let Some(t) = times {
            f.fail = if t <= 1 {
                None
            } else {
                Some((status, code, Some(t - 1)))
            };
        }
        return (
            StatusCode::from_u16(status).unwrap(),
            [("X-ClickHouse-Exception-Code", code.to_string())],
            format!("Code: {code}. DB::Exception: failed on purpose. (version 26.8.36.3 (official build))"),
        )
            .into_response();
    }
    let mut bytes = body.to_vec();
    if headers
        .get("content-encoding")
        .and_then(|v| v.to_str().ok())
        == Some("gzip")
    {
        let mut out = vec![];
        flate2::read::GzDecoder::new(bytes.as_slice())
            .read_to_end(&mut out)
            .unwrap();
        bytes = out;
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let in_query = params
        .iter()
        .find(|(k, _)| k == "query")
        .map(|(_, v)| v.clone());
    let rows = if in_query.is_some() {
        text.split('\n')
            .filter(|l| !l.is_empty())
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    } else {
        vec![]
    };
    f.inserts.push(Insert {
        query: in_query.unwrap_or(text),
        params,
        headers,
        rows,
    });
    (StatusCode::OK, "").into_response()
}

struct FakeClickHouse {
    url: String,
    fake: Shared,
}

impl FakeClickHouse {
    async fn start() -> FakeClickHouse {
        let fake: Shared = Arc::default();
        let app = Router::new()
            .route("/", post(take))
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        FakeClickHouse {
            url: format!("http://127.0.0.1:{port}"),
            fake,
        }
    }
    fn inserts(&self) -> Vec<Insert> {
        self.fake.lock().unwrap().inserts.clone()
    }
    fn fail(&self, f: Option<(u16, i64, Option<u32>)>) {
        self.fake.lock().unwrap().fail = f;
    }
    fn token(&self, i: usize) -> String {
        self.inserts()[i]
            .param("insert_deduplication_token")
            .unwrap_or_default()
            .to_string()
    }
}

const AT: &str = "2026-11-08T10:00:00.000Z";
const TASK: &str = "11111111-1111-1111-1111-111111111111";
const WORK_TASK: &str = "22222222-2222-2222-2222-222222222222";

fn identity() -> Identity {
    Identity {
        host_id: "host-1".into(),
        host_name: "here".into(),
        token: "test-token".into(),
        token_given: true,
        hub_token: "hub".into(),
    }
}

fn host(dir: &std::path::Path, flag: Option<String>) -> Host {
    Host {
        identity: identity(),
        version: "0.1.0".into(),
        commit: None,
        telemetry_url: flag,
        own_telemetry_env: false,
        home: dir.to_path_buf(),
        claude_config_dir: None,
        codex_home: None,
        platform: "linux-x64".into(),
    }
}

/// A clock tests move: milliseconds since the epoch.
#[derive(Clone)]
struct Clock(Arc<AtomicI64>);

impl Clock {
    fn new() -> Clock {
        Clock(Arc::new(AtomicI64::new(
            DateTime::parse_from_rfc3339(AT).unwrap().timestamp_millis(),
        )))
    }
    fn advance(&self, ms: i64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
    fn now(&self) -> Box<dyn Fn() -> DateTime<Utc> + Send + Sync> {
        let c = self.0.clone();
        Box::new(move || DateTime::from_timestamp_millis(c.load(Ordering::SeqCst)).unwrap())
    }
}

struct Board {
    db: Arc<Db>,
    telemetry: Arc<Telemetry>,
    clock: Clock,
    dir: tempfile::TempDir,
}

fn patch(v: Value) -> TelemetryPatch {
    serde_json::from_value(v).unwrap()
}

impl Board {
    /// A board with a profile that sends (`personal`, with a project HA and its task HA-1) and one that doesn't (`work`).
    fn new(url: Option<&str>) -> Board {
        Board::with(url, LIMITS, None)
    }

    fn with(url: Option<&str>, limits: Limits, flag: Option<String>) -> Board {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Db::memory(Arc::new(Events::new())));
        db.tx(|tx| {
            tx.execute_batch(&format!(
                "INSERT INTO profiles (id, name, created_at, telemetry, telemetry_titles) VALUES ('personal', 'personal', '{AT}', 1, 1);
                 INSERT INTO profiles (id, name, created_at) VALUES ('work', 'work', '{AT}');
                 INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
                   VALUES ('proj', 'personal', 'Huntaway', 'HA', '/tmp/x', '/tmp/x', '/tmp/x', '{AT}');
                 INSERT INTO tasks (id, profile_id, project_id, number, title, status, last_activity_at, created_at, updated_at)
                   VALUES ('{TASK}', 'personal', 'proj', 1, 'Secret plans', 'todo', '{AT}', '{AT}', '{AT}');
                 INSERT INTO tasks (id, profile_id, title, status, last_activity_at, created_at, updated_at)
                   VALUES ('{WORK_TASK}', 'work', 'Work thing', 'todo', '{AT}', '{AT}', '{AT}');"
            ))
        })
        .unwrap();
        let clock = Clock::new();
        let telemetry = Telemetry::with(
            db.clone(),
            host(dir.path(), flag),
            None,
            limits,
            clock.now(),
        );
        if let Some(url) = url {
            telemetry
                .update(&patch(
                    json!({"url": url, "user": "huntaway_h", "password": "pw"}),
                ))
                .unwrap();
        }
        Board {
            db,
            telemetry,
            clock,
            dir,
        }
    }

    /// Another exporter over the same database: as after a restart, or with other limits.
    fn another(&self, limits: Limits) -> Arc<Telemetry> {
        Telemetry::with(
            self.db.clone(),
            host(self.dir.path(), None),
            None,
            limits,
            self.clock.now(),
        )
    }

    fn outbox(&self) -> Vec<(i64, String, Map<String, Value>)> {
        self.db
            .read(|c| {
                let mut s =
                    c.prepare("SELECT id, target, row FROM telemetry_outbox ORDER BY id")?;
                let rows = s
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))?
                    .collect::<rusqlite::Result<Vec<(i64, String, String)>>>()?;
                Ok::<_, rusqlite::Error>(
                    rows.into_iter()
                        .map(|(i, t, r)| (i, t, serde_json::from_str(&r).unwrap_or_default()))
                        .collect(),
                )
            })
            .unwrap()
    }

    fn sql(&self, s: &str) {
        self.db.tx(|tx| tx.execute_batch(s)).unwrap();
    }

    fn setting(&self, k: &str) -> Option<String> {
        self.db
            .read(|c| huntaway_store::rows::settings::get(c, k))
            .unwrap()
    }
}

#[tokio::test]
async fn nothing_is_kept_or_sent_without_a_clickhouse() {
    let b = Board::new(None);
    let t = &b.telemetry;
    t.emit("events", row(json!({"event": "server_start"})));
    t.task_event(TASK, row(json!({"event": "run_start"})));
    t.log(LogLevel::Warn, "huntaway", "something");
    assert!(b.outbox().is_empty());
    assert_eq!(t.status().state, TelemetryState::Off);
}

#[tokio::test]
async fn only_a_profile_that_sends_has_its_tasks_rows_and_their_titles_only_if_it_says() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    let t = &b.telemetry;
    t.task_event(
        TASK,
        row(json!({"event": "task_status", "status": "in_progress"})),
    );
    t.task_event(
        WORK_TASK,
        row(json!({"event": "task_status", "status": "in_progress"})),
    );
    let rows: Vec<_> = b.outbox().into_iter().map(|r| r.2).collect();
    assert_eq!(rows.len(), 1, "the work profile doesn't send");
    let first = &rows[0];
    assert_eq!(first["profile"], "personal");
    assert_eq!(first["task_key"], "HA-1");
    assert_eq!(first["project_key"], "HA");
    assert_eq!(first["task_title"], "Secret plans");
    assert_eq!(first["host_id"], "host-1");
    let ts = first["ts"].as_str().unwrap();
    assert!(
        regex::Regex::new(r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3}$")
            .unwrap()
            .is_match(ts),
        "{ts}"
    );
    // The row's own fields after the task's, then the host's: the TypeScript's spread order.
    assert_eq!(
        first.keys().collect::<Vec<_>>(),
        [
            "profile",
            "project_id",
            "project_key",
            "task_id",
            "task_key",
            "task_title",
            "event",
            "status",
            "ts",
            "host_id",
            "host_name",
            "version"
        ]
    );
    b.sql("UPDATE profiles SET telemetry_titles = 0 WHERE id = 'personal'");
    t.task_event(TASK, row(json!({"event": "task_status", "status": "done"})));
    assert_eq!(b.outbox()[1].2["task_title"], "", "titles off");
    b.sql("UPDATE profiles SET telemetry = 0 WHERE id = 'personal'");
    t.task_event(TASK, row(json!({"event": "task_status", "status": "todo"})));
    assert_eq!(b.outbox().len(), 2, "the profile stopped sending");
}

#[tokio::test]
async fn a_batch_goes_in_one_insert_with_the_login_and_a_token_and_its_rows_go() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    let t = &b.telemetry;
    for i in 0..5 {
        t.emit(
            "events",
            row(
                json!({"event": "error", "error": format!("e{i}"), "attrs": {"n": i, "empty": ""}}),
            ),
        );
    }
    t.emit(
        "metrics",
        row(json!({"name": "rss_bytes", "value": 1, "labels": {}})),
    );
    t.flush().await;
    let inserts = f.inserts();
    assert_eq!(inserts.len(), 2, "one insert for each table");
    let (ev, m) = (&inserts[0], &inserts[1]);
    assert_eq!(ev.query, "INSERT INTO events FORMAT JSONEachRow");
    assert_eq!(ev.param("database"), Some("huntaway"));
    assert_eq!(ev.header("x-clickhouse-user"), Some("huntaway_h"));
    assert_eq!(ev.header("x-clickhouse-key"), Some("pw"));
    assert_eq!(ev.param("input_format_skip_unknown_fields"), Some("1"));
    assert!(f.token(0).starts_with("host-1:events:1-5:"));
    assert_eq!(ev.rows.len(), 5);
    assert_eq!(
        ev.rows[2]["attrs"],
        json!({"n": "2"}),
        "Map values are strings, without empty ones"
    );
    assert_eq!(m.query, "INSERT INTO metrics FORMAT JSONEachRow");
    assert!(b.outbox().is_empty());
    let st = t.status();
    assert_eq!(st.state, TelemetryState::Ok);
    assert_eq!(st.sent, 6);
}

#[tokio::test]
async fn large_batches_are_gzipped() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    for _ in 0..50 {
        b.telemetry.emit(
            "logs",
            row(json!({"level": "warn", "module": "x", "message": "y".repeat(100)})),
        );
    }
    b.telemetry.flush().await;
    assert_eq!(f.inserts()[0].header("content-encoding"), Some("gzip"));
    assert_eq!(f.inserts()[0].rows.len(), 50);
}

#[tokio::test]
async fn a_failed_batch_is_sent_again_as_it_was_with_its_token_after_a_restart_too() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    let t = &b.telemetry;
    for i in 0..3 {
        t.emit(
            "events",
            row(json!({"event": "error", "error": format!("first {i}")})),
        );
    }
    f.fail(Some((503, 0, None)));
    t.flush().await;
    let st = t.status();
    assert_eq!(st.state, TelemetryState::Retrying);
    assert!(st.next_attempt_at.is_some(), "it backs off");
    assert_eq!(b.outbox().len(), 3, "kept");
    // Rows that come meanwhile, and a restart.
    t.emit("events", row(json!({"event": "error", "error": "later"})));
    f.fail(None);
    let again = b.another(LIMITS);
    again.flush().await;
    let inserts = f.inserts();
    assert_eq!(inserts.len(), 2);
    assert_eq!(
        inserts[0]
            .rows
            .iter()
            .map(|r| r["error"].clone())
            .collect::<Vec<_>>(),
        [json!("first 0"), json!("first 1"), json!("first 2")],
        "the batch that failed, as it was"
    );
    assert!(f.token(0).starts_with("host-1:events:1-3:"));
    assert_eq!(inserts[1].rows[0]["error"], "later");
    assert!(f.token(1).starts_with("host-1:events:4-4:"));
}

#[tokio::test]
async fn ids_are_never_used_again_so_a_new_batch_never_has_an_old_token() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    b.telemetry
        .emit("events", row(json!({"event": "error", "error": "a"})));
    b.telemetry.flush().await;
    b.telemetry
        .emit("events", row(json!({"event": "error", "error": "b"})));
    b.telemetry.flush().await;
    let head = |i| f.token(i).split(':').take(3).collect::<Vec<_>>().join(":");
    assert_eq!(
        [head(0), head(1)],
        ["host-1:events:1-1", "host-1:events:2-2"]
    );
}

#[tokio::test]
async fn a_setup_error_waits_long_and_says_why_rows_clickhouse_cant_read_are_dropped_and_counted() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    let t = &b.telemetry;
    t.emit("events", row(json!({"event": "error", "error": "x"})));
    f.fail(Some((403, 516, None)));
    t.flush().await;
    let st = t.status();
    assert_eq!(st.state, TelemetryState::Error);
    assert!(
        st.last_error
            .as_deref()
            .unwrap()
            .contains("Code 516: failed on purpose"),
        "{:?}",
        st.last_error
    );
    let next = DateTime::parse_from_rfc3339(st.next_attempt_at.as_deref().unwrap()).unwrap();
    let now = DateTime::parse_from_rfc3339(AT).unwrap();
    assert!((next - now).num_minutes() > 25, "it waits half an hour");
    assert_eq!(st.queued["events"], 1);
    // The exporter's own warning isn't teed to `logs` (it'd log itself in a loop).
    t.queue_log(LogLevel::Warn, "telemetry", "sending to ClickHouse failed");
    t.drain_logs();
    assert_eq!(b.outbox().len(), 1);

    f.fail(Some((400, 27, Some(1))));
    // A change of settings tries again at once.
    t.update(&patch(json!({"user": "huntaway_h"}))).unwrap();
    t.flush().await;
    let rows = b.outbox();
    assert_eq!(
        rows.len(),
        1,
        "the bad batch went; its drop is counted in an event"
    );
    assert_eq!(rows[0].2["event"], "telemetry_dropped");
    assert_eq!(rows[0].2["attrs"], json!({"rows": "1"}));
    t.flush().await;
    assert_eq!(
        f.inserts().last().unwrap().rows[0]["event"],
        "telemetry_dropped"
    );
    assert_eq!(t.status().dropped, 0);
}

#[tokio::test]
async fn the_outbox_keeps_to_its_limit_dropping_the_oldest() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    let t = b.another(Limits {
        rows: 10,
        bytes: 1 << 20,
    });
    f.fail(Some((503, 0, None)));
    for i in 0..25 {
        t.emit(
            "events",
            row(json!({"event": "error", "error": i.to_string()})),
        );
    }
    t.flush().await;
    let left: Vec<Value> = b
        .outbox()
        .into_iter()
        .map(|r| r.2["error"].clone())
        .collect();
    assert_eq!(left.len(), 9);
    assert_eq!(left[0], "16", "the oldest went");
    assert_eq!(b.setting("telemetry_dropped").as_deref(), Some("16"));
}

#[tokio::test]
async fn turning_it_off_deletes_what_waits_a_url_with_a_login_or_a_database_is_refused() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    let t = &b.telemetry;
    t.emit("events", row(json!({"event": "error", "error": "x"})));
    t.update(&patch(json!({"url": null}))).unwrap();
    assert!(b.outbox().is_empty());
    assert_eq!(t.status().state, TelemetryState::Off);
    let reason = |p: Value| match t.update(&patch(p)) {
        Err(huntaway_protocol::errors::RpcError::Invalid { field, reason }) => (field, reason),
        other => panic!("{other:?}"),
    };
    assert!(
        reason(json!({"url": "http://u:p@host:8123"}))
            .1
            .contains("own fields")
    );
    assert!(
        reason(json!({"url": "http://host:8123/db"}))
            .1
            .contains("own field")
    );
    assert_eq!(reason(json!({"database": "no-dashes"})).0, "database");
}

#[tokio::test]
async fn the_password_is_stored_as_typed_and_never_given_back() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    b.telemetry
        .update(&patch(json!({"password": " spaced "})))
        .unwrap();
    assert_eq!(b.setting("telemetry_password").as_deref(), Some(" spaced "));
    let st = b.telemetry.status();
    assert!(st.has_password);
    assert!(!serde_json::to_string(&st).unwrap().contains("spaced"));
}

#[tokio::test]
async fn the_logs_tee_takes_lines_at_its_level_at_most_a_hundred_a_second_and_not_those_of_tasks_that_dont_send()
 {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    let t = &b.telemetry;
    let logs = || -> Vec<Map<String, Value>> {
        b.outbox()
            .into_iter()
            .filter(|r| r.1 == "logs")
            .map(|r| r.2)
            .collect()
    };
    // The host's level is `warn` unless it says.
    t.log(LogLevel::Info, "huntaway", "listening");
    t.log(LogLevel::Warn, "tokens", "purpose=title couldn't keep");
    t.log(LogLevel::Error, "server", "something failed: boom");
    let run = "11111111-2222-3333-4444-555555555555";
    t.log(
        LogLevel::Error,
        "runs",
        &format!("task={TASK} run={run}: broke"),
    );
    t.log(
        LogLevel::Error,
        "runs",
        &format!("task={WORK_TASK}: broke in /home/me/work"),
    );
    t.log(LogLevel::Warn, "telemetry", "sending to ClickHouse failed");
    let got = logs();
    assert_eq!(
        got.iter()
            .map(|r| (
                r["level"].clone(),
                r["module"].clone(),
                r["message"].clone()
            ))
            .collect::<Vec<_>>(),
        [
            (
                json!("warn"),
                json!("tokens"),
                json!("purpose=title couldn't keep")
            ),
            (
                json!("error"),
                json!("server"),
                json!("something failed: boom")
            ),
            (
                json!("error"),
                json!("runs"),
                json!(format!("task={TASK} run={run}: broke"))
            ),
        ]
    );
    assert_eq!(got[2]["task_id"], TASK);
    assert_eq!(got[2]["run_id"], run);
    // At `info`, info lines go too.
    t.update(&patch(json!({"logs": "info"}))).unwrap();
    t.log(LogLevel::Info, "huntaway", "listening");
    assert_eq!(logs().last().unwrap()["message"], "listening");
    // A storm: 100 in a second, the rest counted.
    b.sql("DELETE FROM telemetry_outbox");
    b.clock.advance(1000);
    for i in 0..150 {
        t.log(LogLevel::Warn, "x", &format!("line {i}"));
    }
    assert_eq!(logs().len(), 100);
    b.clock.advance(1000);
    t.log(LogLevel::Warn, "x", "after");
    let got = logs();
    assert!(
        got[100]["message"]
            .as_str()
            .unwrap()
            .starts_with("50 log lines weren't sent")
    );
    assert_eq!(got[101]["message"], "after");
}

#[tokio::test]
async fn the_loggers_lines_are_queued_for_the_tee_at_the_hosts_level() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    let t = &b.telemetry;
    t.queue_log(LogLevel::Warn, "tasks", "something odd");
    t.queue_log(LogLevel::Info, "server", "just so");
    t.queue_log(LogLevel::Warn, "telemetry", "its own");
    t.drain_logs();
    let logs: Vec<_> = b
        .outbox()
        .into_iter()
        .filter(|r| r.1 == "logs")
        .map(|r| {
            (
                r.2["level"].clone(),
                r.2["module"].clone(),
                r.2["message"].clone(),
            )
        })
        .collect();
    assert_eq!(
        logs,
        [(json!("warn"), json!("tasks"), json!("something odd"))]
    );
}

#[tokio::test]
async fn samples_are_rows_in_metrics() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    b.telemetry.sample();
    let names: Vec<Value> = b
        .outbox()
        .into_iter()
        .filter(|r| r.1 == "metrics")
        .map(|r| r.2["name"].clone())
        .collect();
    for n in [
        "rss_bytes",
        "heap_used_bytes",
        "runs_running",
        "tasks_needing_attention",
        "telemetry_outbox_rows",
    ] {
        assert!(names.contains(&json!(n)), "{n}");
    }
}

#[tokio::test]
async fn the_test_says_what_is_wrong() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    let r = b.telemetry.test(&patch(json!({}))).await.unwrap();
    assert!(r.ok && r.error.is_none());
    assert_eq!(
        f.inserts()[0].query,
        "INSERT INTO events FORMAT JSONEachRow"
    );
    f.fail(Some((404, 60, None)));
    let r = b
        .telemetry
        .test(&patch(
            json!({"url": f.url, "user": "other", "password": "x"}),
        ))
        .await
        .unwrap();
    assert!(!r.ok);
    assert!(r.error.unwrap().contains("telemetry init"));
}

#[tokio::test]
async fn the_flags_url_is_used_while_the_settings_name_none_without_its_login_in_the_status() {
    let f = FakeClickHouse::start().await;
    let url = f.url.replace("http://", "http://writer:secret@");
    let b = Board::with(None, LIMITS, Some(format!("{url}/hosts")));
    b.telemetry
        .emit("events", row(json!({"event": "server_start"})));
    b.telemetry.flush().await;
    let status = b.telemetry.status();
    assert_eq!(status.from, Some(TelemetryStatusFrom::Flag));
    assert_eq!(status.flag_url, Some(format!("{}/hosts", f.url)));
    assert_eq!(f.inserts()[0].param("database"), Some("hosts"));
    assert_eq!(f.inserts()[0].header("x-clickhouse-user"), Some("writer"));
}

#[tokio::test]
async fn runs_get_the_variables_only_when_their_profile_sends_and_their_login_doesnt_send_its_own()
{
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    b.telemetry.set_port(4321);
    let t = &b.telemetry;
    let claude = b.dir.path().join("claude");
    let codex = b.dir.path().join("codex");
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::create_dir_all(&codex).unwrap();
    let (claude_s, codex_s) = (claude.display().to_string(), codex.display().to_string());
    let env: std::collections::HashMap<_, _> = t
        .claude_env(TASK, "run-1", Some(&claude_s))
        .into_iter()
        .collect();
    assert_eq!(env["CLAUDE_CODE_ENABLE_TELEMETRY"], "1");
    assert_eq!(
        env["OTEL_EXPORTER_OTLP_LOGS_ENDPOINT"],
        "http://127.0.0.1:4321/api/otlp/run-1/v1/logs"
    );
    assert_eq!(
        env["OTEL_EXPORTER_OTLP_LOGS_HEADERS"],
        format!("Authorization=Bearer%20{}", identity().run_secret("run-1"))
    );
    assert_eq!(env["OTEL_METRICS_EXPORTER"], "none");
    assert!(
        t.claude_env(WORK_TASK, "run-2", Some(&claude_s)).is_empty(),
        "the work profile doesn't send"
    );
    let o = t.codex_overrides(TASK, "run-1", Some(&codex_s));
    assert_eq!(o.len(), 3);
    assert!(
        regex::Regex::new(r#"^otel\.exporter=\{otlp-http=\{endpoint="http://127\.0\.0\.1:\d+/api/otlp/run-1/v1/logs",protocol="json",headers=\{Authorization="Bearer [0-9a-f]+"\}\}\}$"#)
            .unwrap()
            .is_match(&o[0]),
        "{}",
        o[0]
    );
    // A login that sends its own.
    std::fs::write(
        claude.join("settings.json"),
        r#"{"env":{"OTEL_EXPORTER_OTLP_ENDPOINT":"https://corp"}}"#,
    )
    .unwrap();
    assert!(t.claude_env(TASK, "run-1", Some(&claude_s)).is_empty());
    std::fs::write(
        codex.join("config.toml"),
        "model = \"x\"\n\n[otel]\nenvironment = \"corp\"\n",
    )
    .unwrap();
    assert!(t.codex_overrides(TASK, "run-1", Some(&codex_s)).is_empty());
    // The host's agents setting off.
    std::fs::write(claude.join("settings.json"), "{}").unwrap();
    assert_eq!(t.claude_env(TASK, "run-1", Some(&claude_s)).len(), 8);
    t.update(&patch(json!({"agents": false}))).unwrap();
    assert!(t.claude_env(TASK, "run-1", Some(&claude_s)).is_empty());
}

#[tokio::test]
async fn a_board_tool_call_is_the_servers_to_send_only_if_it_began_once_sending_had() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    let since = b.setting("telemetry_since").unwrap();
    assert!(!b.telemetry.began_since("1970-01-01T00:00:00.000Z"));
    assert!(b.telemetry.began_since(&since));
}

/// A decided review's and an answered permission's rows are sent like this, once what they tell of is committed.
#[tokio::test]
async fn a_row_sent_after_a_commit_is_kept() {
    let f = FakeClickHouse::start().await;
    let b = Board::new(Some(&f.url));
    let t = b.telemetry.clone();
    b.db.tx(|tx| {
        tx.after_commit(move || t.task_event(TASK, row(json!({"event": "review"}))));
        Ok::<_, rusqlite::Error>(())
    })
    .unwrap();
    let rows = b.outbox();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].2["event"], "review");
}

#[test]
fn map_values_are_strings_without_empty_ones() {
    assert_eq!(
        Value::Object(string_map(
            &json!({"a": 1, "b": "", "c": null, "d": {"e": true}, "f": false, "g": 1.5})
        )),
        json!({"a": "1", "d": "{\"e\":true}", "f": "false", "g": "1.5"})
    );
}

#[test]
fn backfill_sends_the_history_of_profiles_that_send_from_before_it_started() {
    const SINCE: &str = "2026-06-01T00:00:00.000Z";
    const BEFORE: &str = "2026-01-01T00:00:00.000Z";
    const AFTER: &str = "2026-06-01T00:00:01.000Z";
    let db = Db::memory(Arc::new(Events::new()));
    let sql = |s: String| db.tx(|tx| tx.execute_batch(&s)).unwrap();
    sql(format!(
        "INSERT INTO profiles (id, name, created_at, telemetry, telemetry_titles) VALUES ('p', 'personal', '{BEFORE}', 1, 1), ('w', 'work', '{BEFORE}', 0, 0);
         INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
           VALUES ('proj', 'p', 'Huntaway', 'HA', '/x', '/x', '/x', '{BEFORE}');
         INSERT INTO tasks (id, profile_id, project_id, number, title, status, last_activity_at, created_at, updated_at)
           VALUES ('t', 'p', 'proj', 1, 'Secret plans', 'todo', '{BEFORE}', '{BEFORE}', '{BEFORE}'),
                  ('wt', 'w', NULL, 1, 'Work', 'todo', '{BEFORE}', '{BEFORE}', '{BEFORE}');"
    ));
    let mut n = 0;
    let mut run = |task: &str, started: &str, counted: Option<&str>| {
        n += 1;
        let id = format!("run-{n}");
        let counted = counted.map(|c| format!("'{c}'")).unwrap_or("NULL".into());
        sql(format!(
            "INSERT INTO runs (id, task_id, status, saw_result, created_at, ended_at, usage_at) VALUES ('{id}', '{task}', 'exited', 1, '{started}', '{started}', {counted});
             INSERT INTO token_usage (run_id, model, runtime, input_tokens, output_tokens, cost_usd) VALUES ('{id}', 'opus', 'claude', 5, 7, 0.5);"
        ));
        id
    };
    let old = run("t", BEFORE, Some(BEFORE));
    // Going when sending started, and counted (so sent by the server) after: not again.
    run("t", BEFORE, Some(AFTER));
    // Not counted yet: the server sends it once it is.
    run("t", BEFORE, None);
    run("t", AFTER, Some(AFTER));
    run("wt", BEFORE, Some(BEFORE));
    sql(format!(
        "UPDATE runs SET ended_at = '2026-01-01T00:01:00.000Z' WHERE id = '{old}';"
    ));
    // A prompt decided after sending started was sent by the server; one decided before wasn't.
    for (id, decided) in [("ToolBefore", BEFORE), ("ToolAfter", AFTER)] {
        sql(format!(
            "INSERT INTO approval_log (id, profile_id, task_id, tool_name, summary, rule, decision, outcome, answered_by, created_at, decided_at)
               VALUES ('a-{id}', 'p', 't', '{id}', '', 'Bash', 'ask', 'allowed', 'user', '{BEFORE}', '{decided}');"
        ));
    }
    // An automation's run, by when it finished.
    sql(format!(
        "INSERT INTO automations (id, profile_id, name, trigger, action, token, created_at, updated_at) VALUES ('auto', 'p', 'nightly', '{{}}', '{{}}', 't', '{BEFORE}', '{BEFORE}');
         INSERT INTO automation_runs (id, automation_id, source, status, created_at, finished_at) VALUES ('ar-before', 'auto', 'schedule', 'ok', '{BEFORE}', '{BEFORE}'),
           ('ar-after', 'auto', 'schedule', 'ok', '{BEFORE}', '{AFTER}');"
    ));
    let batches = db.read(|c| backfill::collect(c, SINCE)).unwrap();
    let rows: Vec<&Map<String, Value>> = batches.iter().flat_map(|b| b.rows.iter()).collect();
    let pick = |r: &Map<String, Value>, k: &str| r.get(k).cloned();
    assert_eq!(
        rows.iter()
            .map(|r| (
                r["event"].clone(),
                pick(r, "run_id").or(pick(r, "tool")).unwrap_or(json!("")),
                pick(r, "model").unwrap_or(json!(""))
            ))
            .collect::<Vec<_>>(),
        [
            (json!("run_usage"), json!(old), json!("opus")),
            (json!("run_end"), json!(old), json!("opus")),
            (json!("permission"), json!("ToolBefore"), json!("")),
            (json!("automation_run"), json!(""), json!("")),
        ]
    );
    assert_eq!(rows[1]["duration_ms"], 60_000);
    assert_eq!(rows[1]["cost_usd"], 0.5);
    assert_eq!(rows[1]["task_key"], "HA-1");
    assert_eq!(rows[3]["ts"], BEFORE);
    // The same rows make the same tokens.
    assert_eq!(
        db.read(|c| backfill::collect(c, SINCE))
            .unwrap()
            .iter()
            .map(|b| b.key.clone())
            .collect::<Vec<_>>(),
        batches.iter().map(|b| b.key.clone()).collect::<Vec<_>>()
    );
}

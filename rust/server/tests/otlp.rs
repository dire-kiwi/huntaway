//! The receiver of the agents' own OpenTelemetry on the Rust host (otlp.test.ts's receiver case): the server's router on
//! a free port, `POST /api/otlp/<run>/v1/<signal>`, which takes a run's events only with its own secret, as OTLP/JSON,
//! and keeps them as `agent_events` rows of its task only if its profile sends.

use std::sync::Arc;

use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::identity::Identity;
use huntaway_protocol::rpc::telemetry::TelemetryPatch;
use huntaway_server::board::Board;
use huntaway_server::{http, rpc};
use serde_json::{Value, json};

const AT: &str = "2026-11-08T10:00:00.000Z";

fn kv(o: Value) -> Value {
    Value::Array(
        o.as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| {
                let value = match v {
                    Value::Number(n) if n.is_i64() => json!({"intValue": n.to_string()}),
                    Value::Number(n) => json!({"doubleValue": n}),
                    other => json!({"stringValue": other}),
                };
                json!({"key": k, "value": value})
            })
            .collect(),
    )
}

fn claude_request() -> Value {
    json!({"resourceLogs": [{
        "resource": {"attributes": kv(json!({"service.name": "claude-code", "service.version": "2.1.300"}))},
        "scopeLogs": [{"logRecords": [
            {"body": {"stringValue": "claude_code.api_request"},
             "attributes": kv(json!({"event.name": "api_request", "event.timestamp": AT, "model": "opus", "cost_usd": 0.25}))},
            {"body": {"stringValue": "claude_code.tool_result"},
             "attributes": kv(json!({"event.name": "tool_result", "tool_name": "Bash", "success": "false"}))},
            {"body": {"stringValue": "claude_code.user_prompt"},
             "attributes": kv(json!({"event.name": "user_prompt", "prompt_length": 12, "prompt": "my secret"}))}
        ]}]
    }]})
}

#[tokio::test]
async fn the_receiver_takes_a_runs_events_only_with_its_own_secret() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let config = ServerConfig::test(&root);
    let identity = Identity::load(&huntaway_platform::DataDir::at(&root), &config).unwrap();
    let db = Arc::new(Db::memory(Arc::new(Events::new())));
    db.tx(|tx| {
        tx.execute_batch(&format!(
            "INSERT INTO profiles (id, name, created_at, telemetry, telemetry_titles) VALUES ('p', 'personal', '{AT}', 1, 1);
             INSERT INTO profiles (id, name, created_at) VALUES ('w', 'work', '{AT}');
             INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
               VALUES ('proj', 'p', 'Huntaway', 'HA', '/tmp/x', '/tmp/x', '/tmp/x', '{AT}');
             INSERT INTO tasks (id, profile_id, project_id, number, title, status, last_activity_at, created_at, updated_at)
               VALUES ('t', 'p', 'proj', 1, 'Secret plans', 'todo', '{AT}', '{AT}', '{AT}');
             INSERT INTO tasks (id, profile_id, title, status, last_activity_at, created_at, updated_at)
               VALUES ('wt', 'w', 'Work', 'todo', '{AT}', '{AT}', '{AT}');
             INSERT INTO runs (id, task_id, status, created_at) VALUES ('run', 't', 'running', '{AT}'), ('other', 't', 'running', '{AT}'),
               ('work-run', 'wt', 'running', '{AT}');"
        ))
    })
    .unwrap();
    let board = Board::new(db.clone(), None);
    let server = Arc::new(rpc::Server::new(
        config,
        identity,
        db.clone(),
        board,
        Arc::new(Events::new()),
    ));
    server
        .telemetry
        .update(
            &serde_json::from_value::<TelemetryPatch>(json!({"url": "http://127.0.0.1:9"}))
                .unwrap(),
        )
        .unwrap();
    let secret = |run: &str| server.identity.run_secret(run);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = http::router(server.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let client = huntaway_platform::http::client();
    let post = |run: &str, signal: &str, secret: String, content_type: &str, body: String| {
        client
            .post(format!(
                "http://127.0.0.1:{port}/api/otlp/{run}/v1/{signal}"
            ))
            .header("authorization", format!("Bearer {secret}"))
            .header("content-type", content_type)
            .body(body)
            .send()
    };
    let body = claude_request().to_string();
    let rows = || -> Vec<String> {
        db.read(|c| {
            let mut s = c.prepare(
                "SELECT row FROM telemetry_outbox WHERE target = 'agent_events' ORDER BY id",
            )?;
            s.query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        })
        .unwrap()
    };
    let status = |r: reqwest::Response| r.status().as_u16();
    assert_eq!(
        status(
            post(
                "run",
                "logs",
                secret("other"),
                "application/json",
                body.clone()
            )
            .await
            .unwrap()
        ),
        401,
        "another run's secret"
    );
    assert_eq!(
        status(
            post(
                "run",
                "logs",
                server.identity.token.clone(),
                "application/json",
                body.clone()
            )
            .await
            .unwrap()
        ),
        401,
        "the host's token"
    );
    assert_eq!(
        status(
            post(
                "run",
                "logs",
                secret("run"),
                "application/x-protobuf",
                body.clone()
            )
            .await
            .unwrap()
        ),
        415,
        "JSON only"
    );
    let ok = post(
        "run",
        "logs",
        secret("run"),
        "application/json",
        body.clone(),
    )
    .await
    .unwrap();
    assert_eq!(ok.status().as_u16(), 200);
    assert_eq!(ok.text().await.unwrap(), "{}");
    let got = rows();
    assert_eq!(got.len(), 3);
    assert!(got[0].contains(r#""run_id":"run""#), "{}", got[0]);
    assert!(got[0].contains(r#""task_key":"HA-1""#));
    assert!(!got.join(" ").contains("my secret"));
    // Half an emoji, or a byte that isn't UTF-8, in it: still its events.
    let cut = body.replacen("my secret", r"my secret \ud83d", 1);
    assert_ne!(cut, body);
    let ok = post("run", "logs", secret("run"), "application/json", cut).await;
    assert_eq!(status(ok.unwrap()), 200);
    assert_eq!(rows().len(), 6);
    // A run of a profile that doesn't send: taken, and dropped.
    assert_eq!(
        status(
            post(
                "work-run",
                "logs",
                secret("work-run"),
                "application/json",
                body.clone()
            )
            .await
            .unwrap()
        ),
        200
    );
    // Metrics and traces: taken, and dropped, so the agent doesn't retry.
    assert_eq!(
        status(
            post(
                "run",
                "metrics",
                secret("run"),
                "application/json",
                "{}".into()
            )
            .await
            .unwrap()
        ),
        200
    );
    assert_eq!(
        status(
            post(
                "run",
                "spans",
                secret("run"),
                "application/json",
                "{}".into()
            )
            .await
            .unwrap()
        ),
        404
    );
    assert_eq!(rows().len(), 6);
}

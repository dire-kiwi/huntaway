//! The board's MCP servers over HTTP (docs/plan/inventory/03-mcp.md 2.2): mcp/transport/http.test.ts's cases with the
//! test tools, on a real HTTP server on a free port: each run's secret, the JSON-RPC, a call answered on an event
//! stream with its priming event, and the answer of a call whose stream broke given on the stream its client
//! reconnects with (`Last-Event-ID`), across a restart too. The plugins' servers' case is left out: the Rust host runs
//! no plugins.

mod common;

use common::{Event, Events, TOKEN, TestMcp, running, serve, settings};
use huntaway_mcp::transport::http::{RETRY_MS, b64};
use huntaway_store::datadir::run::McpRunSettings;
use serde_json::{Value, json};

const ACCEPT: &str = "application/json, text/event-stream";

async fn post(url: &str, secret: &str, message: &Value, accept: &str) -> reqwest::Response {
    huntaway_platform::http::client()
        .post(url)
        .header("authorization", format!("Bearer {secret}"))
        .header("accept", accept)
        .header("content-type", "application/json")
        .body(message.to_string())
        .send()
        .await
        .unwrap()
}

async fn reconnect(url: &str, secret: &str, last: &str) -> reqwest::Response {
    huntaway_platform::http::client()
        .get(url)
        .header("authorization", format!("Bearer {secret}"))
        .header("accept", "text/event-stream")
        .header("last-event-id", last)
        .send()
        .await
        .unwrap()
}

async fn body(r: reqwest::Response) -> Value {
    serde_json::from_str(&r.text().await.unwrap()).unwrap()
}

fn said(result: &Value) -> (String, bool) {
    (
        result["content"][0]["text"]
            .as_str()
            .expect("a tool's result")
            .to_owned(),
        result["isError"] == json!(true),
    )
}

fn names(result: &Value) -> Vec<String> {
    result["tools"]
        .as_array()
        .expect("a tool list")
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

fn init() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25"}})
}

fn path(base: &str, run: &str, server: &str) -> String {
    format!("{base}/api/mcp/{run}/{server}")
}

#[tokio::test]
async fn a_runs_servers_take_only_its_own_secret() {
    let t = TestMcp::new();
    let base = serve(t.calls.clone()).await;
    let (run, secret) = running(&t, settings());
    let (_, other) = running(&t, settings());
    assert_ne!(secret, other);
    assert_eq!(secret.len(), 64);
    let url = path(&base, &run.id, "huntaway");
    assert_eq!(post(&url, &secret, &init(), ACCEPT).await.status(), 200);
    // Another run's secret, the board token, none at all.
    for s in [other.as_str(), TOKEN, ""] {
        let r = post(&url, s, &init(), ACCEPT).await;
        assert_eq!(r.status(), 401, "{s}");
        assert_eq!(body(r).await, json!({"error": "unauthorized"}));
    }
    // Only the board's servers.
    let r = post(&path(&base, &run.id, "other"), &secret, &init(), ACCEPT).await;
    assert_eq!(r.status(), 404);
    assert_eq!(body(r).await, json!({"error": "not found"}));
    // A run whose launch didn't record its servers' settings.
    let bare = t.fake_agent();
    let s = huntaway_store::datadir::identity::run_secret(TOKEN, &bare.id);
    let r = post(&path(&base, &bare.id, "huntaway"), &s, &init(), ACCEPT).await;
    assert_eq!(r.status(), 404);
    assert_eq!(body(r).await, json!({"error": "unknown run"}));
}

#[tokio::test]
async fn a_run_that_calls_the_board_on_its_output_has_only_the_other_servers_here() {
    let t = TestMcp::new();
    let base = serve(t.calls.clone()).await;
    let (run, secret) = running(
        &t,
        McpRunSettings {
            in_process: true,
            ..settings()
        },
    );
    let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "test_echo", "arguments": {"text": "x"}}});
    assert_eq!(
        post(&path(&base, &run.id, "huntaway"), &secret, &init(), ACCEPT)
            .await
            .status(),
        404
    );
    assert_eq!(
        post(&path(&base, &run.id, "huntaway"), &secret, &call, ACCEPT)
            .await
            .status(),
        404
    );
    assert_eq!(
        post(&path(&base, &run.id, "gh"), &secret, &init(), ACCEPT)
            .await
            .status(),
        200
    );
    for server in ["desktop", "spaces", "browser"] {
        assert_eq!(
            post(&path(&base, &run.id, server), &secret, &init(), ACCEPT)
                .await
                .status(),
            404,
            "{server}"
        );
    }
    let (desktop, s) = running(
        &t,
        McpRunSettings {
            desktop: true,
            spaces: true,
            browser: true,
            ..settings()
        },
    );
    for server in ["desktop", "spaces", "browser"] {
        let r = post(
            &path(&base, &desktop.id, server),
            &s,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
            "application/json",
        )
        .await;
        assert_eq!(r.status(), 200);
        let listed = body(r).await;
        let tools = &listed["result"]["tools"];
        // As the TypeScript lists them, with whether each only reads.
        let recorded = huntaway_prompts::tools::server_tools(server).unwrap();
        assert_eq!(tools.as_array().unwrap().len(), recorded.len());
        assert_eq!(tools[0], Value::Object(recorded[0].listed.clone()));
        assert!(tools[0]["annotations"]["readOnlyHint"].is_boolean());
    }
}

#[tokio::test]
async fn lists_and_calls_the_boards_tools() {
    let t = TestMcp::new();
    let base = serve(t.calls.clone()).await;
    let (run, secret) = running(&t, settings());
    let url = path(&base, &run.id, "huntaway");
    let answer = body(post(&url, &secret, &init(), ACCEPT).await).await;
    assert_eq!(answer["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(
        answer["result"]["serverInfo"],
        json!({"name": "huntaway", "version": "0.1.0"})
    );
    assert!(
        answer["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("Huntaway board")
    );
    // Notifications get no answer; nor do GETs for a stream of the server's own, or sessions to end.
    let note = post(
        &url,
        &secret,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        ACCEPT,
    )
    .await;
    assert_eq!(note.status(), 202);
    assert_eq!(note.text().await.unwrap(), "");
    let client = huntaway_platform::http::client();
    let auth = format!("Bearer {secret}");
    let get = client
        .get(&url)
        .header("authorization", &auth)
        .header("accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(get.status(), 405);
    assert_eq!(get.headers()["allow"], "POST");
    assert_eq!(
        body(get).await,
        json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32000, "message": "Method not allowed"}})
    );
    assert_eq!(
        client
            .delete(&url)
            .header("authorization", &auth)
            .send()
            .await
            .unwrap()
            .status(),
        405
    );
    let batch = post(
        &url,
        &secret,
        &json!([{"jsonrpc": "2.0", "id": 1, "method": "ping"}]),
        ACCEPT,
    )
    .await;
    assert_eq!(batch.status(), 400);
    assert_eq!(
        body(batch).await["error"],
        json!({"code": -32600, "message": "batches aren't supported"})
    );
    let bad = client
        .post(&url)
        .header("authorization", &auth)
        .body("{")
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 400);
    assert_eq!(
        body(bad).await,
        json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}})
    );
    let unknown = body(
        post(
            &url,
            &secret,
            &json!({"jsonrpc": "2.0", "id": 2, "method": "server/discover"}),
            ACCEPT,
        )
        .await,
    )
    .await;
    assert_eq!(
        unknown["error"],
        json!({"code": -32601, "message": "method not found: server/discover"})
    );
    assert_eq!(
        body(
            post(
                &url,
                &secret,
                &json!({"jsonrpc": "2.0", "id": "p", "method": "ping"}),
                ACCEPT
            )
            .await
        )
        .await,
        json!({"jsonrpc": "2.0", "id": "p", "result": {}})
    );
    let listed = names(
        &body(
            post(
                &url,
                &secret,
                &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
                ACCEPT,
            )
            .await,
        )
        .await["result"],
    );
    assert!(
        listed.contains(&"test_touch".into()) && !listed.contains(&"submit_test_review".into()),
        "{listed:?}"
    );

    // A call is answered on an event stream: its priming event (an id, a retry time, no data), then the answer.
    let call = json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "test_echo", "arguments": {"text": "hi"}}});
    let response = post(&url, &secret, &call, ACCEPT).await;
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let mut stream = Events::of(response);
    let prime = stream.next().await;
    assert_eq!(
        (prime.data.as_str(), prime.retry.clone()),
        ("", Some(RETRY_MS.to_string()))
    );
    assert!(
        prime
            .id
            .as_deref()
            .is_some_and(|id| id.starts_with("huntaway."))
    );
    let last = stream.next().await;
    assert_eq!(last.event.as_deref(), Some("message"));
    let v = last.message();
    assert_eq!(v["id"], 4);
    let (text, error) = said(&v["result"]);
    assert!(!error, "{text}");
    assert!(text.contains(&run.task_id));
    // The call went to the board as the run's.
    let rows: Vec<String> =
        t.db.read(|c| -> rusqlite::Result<_> {
            let mut s = c.prepare("SELECT run_id FROM mcp_calls")?;
            let rows = s.query_map([], |r| r.get(0))?;
            rows.collect()
        })
        .unwrap();
    assert_eq!(rows, [run.id.as_str()]);

    // A client that doesn't take event streams gets JSON once it is done.
    let plain = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "test_echo", "arguments": {"text": "plain"}}});
    let plain = body(post(&url, &secret, &plain, "application/json").await).await;
    assert!(said(&plain["result"]).0.contains("\"text\": \"plain\""));
}

#[tokio::test]
async fn a_reviews_server_offers_the_reviewers_tools() {
    let t = TestMcp::new();
    let base = serve(t.calls.clone()).await;
    let (run, secret) = running(
        &t,
        McpRunSettings {
            review: true,
            ..settings()
        },
    );
    let listed = body(
        post(
            &path(&base, &run.id, "huntaway"),
            &secret,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
            ACCEPT,
        )
        .await,
    )
    .await;
    let listed = names(&listed["result"]);
    assert!(
        listed.contains(&"submit_test_review".into()) && !listed.contains(&"test_touch".into()),
        "{listed:?}"
    );
}

#[tokio::test]
async fn a_call_whose_stream_broke_is_answered_when_the_client_reconnects_with_progress_on_its_streams()
 {
    let t = TestMcp::new();
    let base = serve(t.calls.clone()).await;
    let (run, secret) = running(&t, settings());
    let url = path(&base, &run.id, "huntaway");
    let call = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "test_block", "arguments": {"key": "k"}, "_meta": {"progressToken": 3}}});
    let mut first = Events::of(post(&url, &secret, &call, ACCEPT).await);
    let last = first.next().await.id.expect("an event id");
    // Claude Code drops a call 90 seconds after its stream broke unless it has had progress since.
    let progress = first.next().await.message();
    assert_eq!(
        (
            progress["method"].clone(),
            progress["params"]["progressToken"].clone()
        ),
        (json!("notifications/progress"), json!(3))
    );
    t.tools.blocked("k").await;
    // The connection goes (the client's, or a proxy's): the call stays.
    first.close();
    let mut again = Events::of(reconnect(&url, &secret, &last).await);
    // The new stream has the same id, so it can be resumed in turn.
    assert_eq!(again.next().await.id.as_deref(), Some(last.as_str()));
    let note = again.next().await.message();
    assert_eq!(note["method"], "notifications/progress");
    assert!(
        note["params"]["progress"].as_f64().unwrap()
            >= progress["params"]["progress"].as_f64().unwrap()
    );
    t.tools.release("k");
    let answer = again.next().await.message();
    assert_eq!(
        (answer["id"].clone(), said(&answer["result"])),
        (json!(7), ("{\n  \"key\": \"k\"\n}".to_owned(), false))
    );
    // Once only; and answered while the client was away, its answer is the one recorded.
    assert_eq!(t.tools.touched(), ["block:k"]);
    let mut third = Events::of(reconnect(&url, &secret, &last).await);
    third.next().await;
    third.next().await;
    assert_eq!(
        said(&third.next().await.message()["result"]),
        ("{\n  \"key\": \"k\"\n}".to_owned(), false)
    );
    assert_eq!(t.tools.touched(), ["block:k"]);
}

#[tokio::test]
async fn a_call_cut_short_by_a_restart_carries_on_when_the_client_reconnects_if_it_can() {
    let mut t = TestMcp::new();
    let base = serve(t.calls.clone()).await;
    let (run, secret) = running(&t, settings());
    let mut ids = Vec::new();
    for (name, key) in [("wait", "w"), ("test_block", "b")] {
        let call = json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": name, "arguments": {"key": key}}});
        let mut stream =
            Events::of(post(&path(&base, &run.id, "huntaway"), &secret, &call, ACCEPT).await);
        ids.push(stream.next().await.id.expect("an event id"));
        t.tools.blocked(key).await;
        // Its stream is dropped as the server goes.
        stream.close();
    }
    t.restart();
    // The server is back.
    let base = serve(t.calls.clone()).await;
    let url = path(&base, &run.id, "huntaway");
    let mut resumed = Events::of(reconnect(&url, &secret, &ids[0]).await);
    resumed.next().await;
    t.tools.release("w");
    let answer = next_message(&mut resumed).await;
    assert_eq!(
        said(&answer["result"]),
        ("{\n  \"key\": \"w\"\n}".to_owned(), false)
    );
    let mut lost = Events::of(reconnect(&url, &secret, &ids[1]).await);
    lost.next().await;
    let (text, error) = said(&next_message(&mut lost).await["result"]);
    assert!(error && text.contains("was interrupted"), "{text}");
    assert_eq!(t.tools.touched(), ["block:b"]);
}

/// The next event that is a message other than a progress notification.
async fn next_message(events: &mut Events) -> Value {
    loop {
        let e: Event = events.next().await;
        let v = e.message();
        if v["method"] != "notifications/progress" {
            return v;
        }
    }
}

#[tokio::test]
async fn a_resumed_call_the_board_never_got_or_another_runs_is_refused() {
    let t = TestMcp::new();
    let base = serve(t.calls.clone()).await;
    let (run, secret) = running(&t, settings());
    let (other, other_secret) = running(&t, settings());
    let url = path(&base, &run.id, "huntaway");
    // The server stopped before it recorded the call: it wasn't run, so the agent can call it again.
    let mut never =
        Events::of(reconnect(&url, &secret, &format!("huntaway.c0.{}", b64(b"9"))).await);
    never.next().await;
    let v = next_message(&mut never).await;
    let (text, error) = said(&v["result"]);
    assert!(
        v["id"] == 9 && error && text.contains("wasn't run"),
        "{text}"
    );

    let call = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "wait", "arguments": {"key": "w"}}});
    let mut stream = Events::of(post(&url, &secret, &call, ACCEPT).await);
    let last = stream.next().await.id.expect("an event id");
    t.tools.blocked("w").await;
    let r = reconnect(&path(&base, &other.id, "huntaway"), &other_secret, &last).await;
    assert_eq!(r.status(), 404);
    assert_eq!(
        body(r).await,
        json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32000, "message": "unknown event id"}})
    );
    // Nor on another server, or garbled.
    for bad in [last.as_str(), "nonsense"] {
        assert_eq!(
            reconnect(&path(&base, &run.id, "gh"), &secret, bad)
                .await
                .status(),
            404,
            "{bad}"
        );
    }
    t.tools.release("w");
}

#[tokio::test]
async fn a_run_the_board_has_ended_gets_no_calls_on_any_server() {
    let t = TestMcp::new();
    let base = serve(t.calls.clone()).await;
    let (run, secret) = running(&t, settings());
    t.runs.end(&run.id, "2026-11-12T00:00:00.000Z").unwrap();
    for (server, tool, args) in [
        ("gh", "git_push", json!({})),
        ("huntaway", "test_touch", json!({"label": "x"})),
    ] {
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}});
        let v = body(
            post(
                &path(&base, &run.id, server),
                &secret,
                &call,
                "application/json",
            )
            .await,
        )
        .await;
        let (text, error) = said(&v["result"]);
        assert!(
            error && text.contains("has ended on the board"),
            "{server}: {text}"
        );
    }
    assert!(t.tools.touched().is_empty());
}

#[tokio::test]
async fn a_built_in_tool_the_rust_host_doesnt_run_yet_says_so_once_its_arguments_are_checked() {
    let t = TestMcp::new();
    let base = serve(t.calls.clone()).await;
    let (run, secret) = running(&t, settings());
    let url = path(&base, &run.id, "gh");
    let call = |args: Value| json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "pr_view", "arguments": args}});
    let v = body(post(&url, &secret, &call(json!({})), "application/json").await).await;
    assert_eq!(
        said(&v["result"]),
        (
            "Error: pr_view isn't available on the Rust host yet".to_owned(),
            true
        )
    );
    let v = body(post(&url, &secret, &call(json!({"pr": 5})), "application/json").await).await;
    assert_eq!(
        said(&v["result"]).0,
        "Error: pr_view's arguments don't fit its schema: Expected string\n  at [\"pr\"]"
    );
    // The body over the servers' limit isn't read.
    let big = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "pr_view", "arguments": {"pr": "A".repeat(33 << 20)}}});
    assert_eq!(
        post(&url, &secret, &big, "application/json").await.status(),
        400
    );
}

/// An agent's call whose arguments have half an emoji, or a byte that isn't UTF-8, is a call (`JSON.parse` takes it).
#[tokio::test]
async fn a_call_with_half_an_emoji_in_its_arguments_is_answered() {
    let t = TestMcp::new();
    let base = serve(t.calls.clone()).await;
    let (run, secret) = running(&t, settings());
    for cut in [&b"\\ud83d"[..], b"\xff"] {
        let message = [
            &br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"test_echo","arguments":{"text":"cut "#[..],
            cut,
            b"\"}}}",
        ]
        .concat();
        let r = huntaway_platform::http::client()
            .post(format!("{base}/api/mcp/{}/huntaway", run.id))
            .header("authorization", format!("Bearer {secret}"))
            .header("accept", ACCEPT)
            .header("content-type", "application/json")
            .body(message)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 200);
        let text = r.text().await.unwrap();
        assert!(text.contains("cut \u{fffd}"), "{text}");
    }
}

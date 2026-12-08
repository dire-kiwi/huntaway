//! `mcp-stdio` (src/stdio.rs) against the board's own MCP server over HTTP, with the test tools, on a real port:
//! mcp-stdio.test.ts's cases: the handshake, a notification that gets no answer, calls answered from their event
//! streams, a long call not holding up another, a batch, and a board it can't reach. (Its ACP agent cases come with
//! the ACP adapter, which runs it.)

mod common;

use std::io::Write;

use common::{TestMcp, running, serve, settings};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

/// What the bridge writes, a line at a time.
struct Lines(mpsc::UnboundedSender<Value>, Vec<u8>);

impl Write for Lines {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.1.extend_from_slice(buf);
        while let Some(at) = self.1.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.1.drain(..=at).collect();
            let _ = self.0.send(serde_json::from_slice(&line).unwrap());
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Bridge {
    input: tokio::io::DuplexStream,
    out: mpsc::UnboundedReceiver<Value>,
    exited: tokio::task::JoinHandle<i32>,
}

impl Bridge {
    fn start(url: String, headers: Vec<(String, String)>) -> Bridge {
        let (input, theirs) = tokio::io::duplex(1 << 16);
        let (tx, out) = mpsc::unbounded_channel();
        let exited = tokio::spawn(async move {
            huntaway_mcp::stdio::run_on(&url, headers, theirs, Box::new(Lines(tx, Vec::new())))
                .await
        });
        Bridge { input, out, exited }
    }

    async fn send(&mut self, m: Value) {
        self.input
            .write_all(format!("{m}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn next(&mut self) -> Value {
        // A line the bridge skips is never answered: that fails the test rather than holding it up.
        tokio::time::timeout(std::time::Duration::from_secs(30), self.out.recv())
            .await
            .expect("an answer in time")
            .expect("a line")
    }

    async fn end(self) -> i32 {
        drop(self.input);
        self.exited.await.unwrap()
    }
}

#[tokio::test]
async fn speaks_the_boards_mcp_server_on_stdio() {
    let t = TestMcp::new();
    let base = serve(t.calls.clone()).await;
    let (run, secret) = running(&t, settings());
    let url = format!("{base}/api/mcp/{}/huntaway", run.id);
    let headers = huntaway_mcp::stdio::headers_from(Some(
        &json!({"Authorization": format!("Bearer {secret}")}).to_string(),
    ));
    let mut b = Bridge::start(url, headers);
    b.send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}})).await;
    let init = b.next().await;
    assert_eq!(
        (
            init["id"].clone(),
            init["result"]["serverInfo"]["name"].clone()
        ),
        (json!(1), json!("huntaway"))
    );
    b.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
        .await;
    // A long call, then a short one: the short one's answer doesn't wait for it.
    b.send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "test_block", "arguments": {"key": "k"}}})).await;
    t.tools.blocked("k").await;
    b.send(json!({"jsonrpc": "2.0", "id": "three", "method": "tools/call", "params": {"name": "test_echo", "arguments": {"text": "hi"}}})).await;
    let echo = b.next().await;
    assert_eq!(echo["id"], "three");
    assert!(
        echo["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("\"text\": \"hi\"")
    );
    t.tools.release("k");
    let block = b.next().await;
    assert_eq!(
        (
            block["id"].clone(),
            block["result"]["content"][0]["text"].clone()
        ),
        (json!(2), json!("{\n  \"key\": \"k\"\n}"))
    );
    // A method the board hasn't is answered with its error.
    b.send(json!({"jsonrpc": "2.0", "id": 4, "method": "server/discover"}))
        .await;
    let refused = b.next().await;
    assert_eq!(
        (refused["id"].clone(), refused["error"]["code"].clone()),
        (json!(4), json!(-32601))
    );
    // A batch's messages go each on its own (the board takes no batches): its request is answered, its notification isn't.
    b.send(json!([{"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 99}}, {"jsonrpc": "2.0", "id": 5, "method": "tools/list"}])).await;
    let listed = b.next().await;
    assert_eq!(listed["id"], 5);
    assert!(listed["result"]["tools"].is_array());
    // A refusal the server answers in JSON is the answer, with the request's id.
    b.send(json!({"jsonrpc": "2.0", "id": 6, "method": "tools/list"}))
        .await;
    assert_eq!(b.next().await["id"], 6);
    assert_eq!(b.end().await, 0);
}

#[tokio::test]
async fn an_error_the_board_answers_with_is_the_requests_answer() {
    let t = TestMcp::new();
    let base = serve(t.calls.clone()).await;
    let (run, _) = running(&t, settings());
    // The wrong secret: what the board answered, with the request's id, is the answer (an object with an error).
    let mut b = Bridge::start(
        format!("{base}/api/mcp/{}/huntaway", run.id),
        vec![("Authorization".into(), "Bearer nope".into())],
    );
    b.send(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .await;
    assert_eq!(b.next().await, json!({"error": "unauthorized", "id": 1}));
    // A batch of what aren't messages is skipped, and the next line answered.
    let (run, secret) = running(&t, settings());
    let mut b = Bridge::start(
        format!("{base}/api/mcp/{}/huntaway", run.id),
        vec![("Authorization".into(), format!("Bearer {secret}"))],
    );
    b.send(json!([1, 2])).await;
    b.send(json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}))
        .await;
    assert_eq!(
        b.next().await,
        json!({"jsonrpc": "2.0", "id": 2, "result": {}})
    );
    assert_eq!(b.end().await, 0);
}

#[tokio::test]
async fn a_board_server_it_cant_reach_answers_each_request_with_an_error() {
    let mut b = Bridge::start("http://127.0.0.1:1/api/mcp/r/huntaway".into(), vec![]);
    b.send(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .await;
    let answer = b.next().await;
    assert_eq!(answer["id"], 1);
    assert!(
        answer["error"]["message"]
            .as_str()
            .unwrap()
            .contains("couldn't reach the board"),
        "{answer}"
    );
    assert_eq!(b.end().await, 0);
}

/// An agent's line and the board's answer are read as JSON.parse reads them: text cut inside an emoji has half of it,
/// and a byte that isn't UTF-8 doesn't end the reading.
#[tokio::test]
async fn half_an_emoji_goes_through_both_ways() {
    let t = TestMcp::new();
    let base = serve(t.calls.clone()).await;
    let (run, secret) = running(&t, settings());
    let mut b = Bridge::start(
        format!("{base}/api/mcp/{}/huntaway", run.id),
        vec![("Authorization".into(), format!("Bearer {secret}"))],
    );
    for (id, cut) in [(1, &b"\\ud83d"[..]), (2, &b"\xff"[..])] {
        let mut line = format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"test_echo","arguments":{{"text":"cut "#
        )
        .into_bytes();
        line.extend_from_slice(cut);
        line.extend_from_slice(b"\"}}}\n");
        b.input.write_all(&line).await.unwrap();
        let echo = b.next().await;
        assert_eq!(echo["id"], id);
        let text = echo["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("\"text\": \"cut \u{fffd}\""), "{text}");
    }
    assert_eq!(b.end().await, 0);

    // A board (the TypeScript one) whose answers have half an emoji: a JSON body, an event, an error's body.
    use axum::response::IntoResponse;
    let app = axum::Router::new().fallback(|body: String| async move {
        let asked: Value = serde_json::from_str(&body).unwrap();
        let id = &asked["id"];
        let answer = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"text":"cut \ud83d"}}}}"#);
        match id.as_i64() {
            Some(1) => ([("content-type", "application/json")], answer).into_response(),
            Some(2) => (
                [("content-type", "text/event-stream")],
                format!("data: {answer}\n\n"),
            )
                .into_response(),
            _ => (
                axum::http::StatusCode::BAD_REQUEST,
                r#"{"error":{"code":1,"message":"cut \ud83d"}}"#,
            )
                .into_response(),
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let serving = tokio::spawn(async move { axum::serve(listener, app).await });
    let mut b = Bridge::start(url, vec![]);
    for id in 1..=3 {
        b.send(json!({"jsonrpc": "2.0", "id": id, "method": "x"}))
            .await;
        let got = b.next().await;
        assert_eq!(got["id"], id);
        let text = if id == 3 {
            &got["error"]["message"]
        } else {
            &got["result"]["text"]
        };
        assert_eq!(text, "cut \u{fffd}");
    }
    serving.abort();
}

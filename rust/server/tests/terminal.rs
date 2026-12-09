//! A task's terminal on the Rust host end to end (R7.1): the server's router on a free port, `terminal.open` over
//! `POST /api/rpc`, then the terminal's websocket (`GET /api/terminal/<ticket>`) as the web app's xterm uses it:
//! `ready`, `echo hi` typed as a binary frame, `hi` read back, and the session's end closing it 1000. Skipped where tmux
//! isn't installed.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::identity::Identity;
use huntaway_server::board::Board;
use huntaway_server::{http, rpc};
use huntaway_store::rows::profile::{self, ProfileRow};
use huntaway_store::rows::task::{self, TaskRow};
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

const PATIENCE: Duration = Duration::from_secs(20);

fn has_tmux() -> bool {
    std::process::Command::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
}

struct Host {
    url: String,
    token: String,
    dir: tempfile::TempDir,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = std::process::Command::new("tmux")
            .arg("-S")
            .arg(self.dir.path().join("tmux.sock"))
            .arg("kill-server")
            .output();
    }
}

/// A server on a data folder of its own with one profile and one task (`t-1`), listening on a free port.
async fn host() -> Host {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let config = ServerConfig::test(&root);
    let identity = Identity::load(&huntaway_platform::DataDir::at(&root), &config).unwrap();
    let events = Arc::new(Events::new());
    let db = Arc::new(Db::memory(events.clone()));
    db.tx(|tx| -> huntaway_store::Result<()> {
        profile::insert(tx, &ProfileRow::new("p-1", "p", "2026-11-30T00:00:00.000Z"))?;
        task::insert(
            tx,
            &TaskRow::new("t-1", "p-1", "Say hi", "2026-11-30T00:00:00.000Z"),
        )
    })
    .unwrap();
    let board = Board::new(db.clone(), None);
    let token = identity.token.clone();
    let server = Arc::new(rpc::Server::new(config, identity, db, board, events));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, http::router(server)).await });
    Host {
        url: format!("127.0.0.1:{port}"),
        token,
        dir,
    }
}

/// One RPC over HTTP: its exit.
async fn call(h: &Host, tag: &str, payload: Value) -> Value {
    let line = serde_json::json!({
        "_tag": "Request", "id": "1", "tag": tag, "payload": payload,
        "headers": [["authorization", format!("Bearer {}", h.token)]],
    });
    let body = huntaway_platform::http::client()
        .post(format!("http://{}/api/rpc", h.url))
        .body(format!("{line}\n"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let exit: Value = serde_json::from_str(body.lines().next().unwrap()).unwrap();
    exit["exit"].clone()
}

/// The socket's next message, within [`PATIENCE`].
async fn next<S, E>(ws: &mut S) -> Message
where
    S: futures_util::Stream<Item = Result<Message, E>> + Unpin,
    E: std::fmt::Debug,
{
    tokio::time::timeout(PATIENCE, ws.next())
        .await
        .expect("the terminal answers")
        .expect("the socket is open")
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_opened_on_the_rust_host_echoes_hi_over_its_socket() {
    if !has_tmux() {
        return;
    }
    let h = host().await;
    let status = call(
        &h,
        "terminal.status",
        serde_json::json!({ "task_id": "t-1" }),
    )
    .await;
    assert_eq!(status["value"]["available"], true, "{status}");
    assert_eq!(status["value"]["running"], false);
    let open = call(
        &h,
        "terminal.open",
        serde_json::json!({ "task_id": "t-1", "tool": null }),
    )
    .await;
    let ticket = open["value"]["ticket"].as_str().unwrap().to_owned();
    assert_eq!(ticket.len(), 48, "24 random bytes in hex");
    let (mut ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://{}/api/terminal/{ticket}?cols=120&rows=30",
        h.url
    ))
    .await
    .unwrap();
    assert_eq!(
        next(&mut ws).await,
        Message::Text(r#"{"type":"ready"}"#.into())
    );
    ws.send(Message::Text(
        r#"{"type":"resize","cols":100,"rows":20}"#.into(),
    ))
    .await
    .unwrap();
    ws.send(Message::Binary(b"echo h''i\r".to_vec().into()))
        .await
        .unwrap();
    // What the shell prints, not what it echoes of the line typed.
    let mut seen = String::new();
    let mut drawn = 0;
    while !seen.replace("h''i", "").contains("hi") {
        match next(&mut ws).await {
            Message::Binary(b) => {
                drawn += b.len();
                seen.push_str(&String::from_utf8_lossy(&b));
            }
            other => panic!("{other:?} before the output"),
        }
    }
    ws.send(Message::Text(
        format!(r#"{{"type":"ack","bytes":{drawn}}}"#).into(),
    ))
    .await
    .unwrap();
    assert_eq!(
        call(
            &h,
            "terminal.status",
            serde_json::json!({ "task_id": "t-1" })
        )
        .await["value"]["running"],
        true
    );
    // The session's end closes the socket with 1000.
    assert_eq!(
        call(&h, "terminal.kill", serde_json::json!({ "task_id": "t-1" })).await,
        serde_json::json!({ "_tag": "Success", "value": null })
    );
    loop {
        match next(&mut ws).await {
            Message::Close(Some(frame)) => {
                assert_eq!(frame.code, CloseCode::Normal);
                assert_eq!(frame.reason.as_str(), "Session ended");
                break;
            }
            Message::Binary(_) => {}
            other => panic!("{other:?}"),
        }
    }
    // A ticket opens one socket, once: then it's a 403, before any upgrade.
    let again = huntaway_platform::http::client()
        .get(format!("http://{}/api/terminal/{ticket}", h.url))
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), reqwest::StatusCode::FORBIDDEN);
    assert_eq!(
        again.text().await.unwrap(),
        r#"{"error":"no such terminal ticket, or it expired"}"#
    );
}

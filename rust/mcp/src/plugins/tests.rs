//! The plugins' parts that need no Node: the line to the plugin host (over an in-memory pipe, with this test as the
//! host), route matching, the board's address. The cases that run real plugins are rust/mcp/tests/plugins.rs.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::*;

struct Echo;

impl Answer for Echo {
    fn answer(&self, method: String, params: Value) -> BoxFuture<'static, Result<Value, Failure>> {
        Box::pin(async move {
            match method.as_str() {
                "boardUrl" => Ok(json!("http://127.0.0.1:1")),
                _ => Err(Failure::not_found(format!("no {method} ({params})"))),
            }
        })
    }
}

#[test]
fn a_route_matches_its_path_with_params_and_a_rest() {
    assert!(path_matches("/plugins/notes/count", "/plugins/notes/count"));
    assert!(!path_matches(
        "/plugins/notes/count",
        "/plugins/notes/count/x"
    ));
    assert!(!path_matches("/plugins/notes/count", "/plugins/notes"));
    assert!(path_matches(
        "/plugins/docs/uploads/:token",
        "/plugins/docs/uploads/abc"
    ));
    assert!(!path_matches(
        "/plugins/docs/uploads/:token",
        "/plugins/docs/uploads/"
    ));
    assert!(path_matches(
        "/plugins/docs/files/*",
        "/plugins/docs/files/a/b.png"
    ));
}

#[test]
fn the_boards_address_is_its_public_url_else_its_own_port() {
    assert_eq!(board_url_of(None, 4100), "http://127.0.0.1:4100");
    assert_eq!(board_url_of(Some("  "), 4100), "http://127.0.0.1:4100");
    assert_eq!(
        board_url_of(Some(" https://b.example.com// "), 4100),
        "https://b.example.com"
    );
}

#[test]
fn a_plugin_may_copy_only_the_tables_listed_for_it() {
    assert!(services::importable("docs").contains(&"doc_images"));
    assert!(services::importable("notes").is_empty());
}

#[tokio::test]
async fn the_line_carries_questions_both_ways_and_fails_them_once_the_host_has_gone() {
    // The plugin host's ends: what it reads (our questions) and what it writes (its answers and questions).
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (their_read, mut their_write) = tokio::io::split(theirs);
    let (our_read, our_write) = tokio::io::split(ours);
    let peer = Peer::over(BufReader::new(our_read), our_write, Arc::new(Echo));
    let mut lines = BufReader::new(their_read).lines();

    let asking = tokio::spawn({
        let peer = peer.clone();
        async move { peer.ask("page", json!({ "plugin": "notes" })).await }
    });
    let asked: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(
        asked,
        json!({ "id": 0, "method": "page", "params": { "plugin": "notes" } })
    );
    // While it works on ours, the host asks one of its own, which is answered.
    their_write
        .write_all(b"{\"id\":0,\"method\":\"boardUrl\",\"params\":{}}\n{\"id\":1,\"method\":\"nope\",\"params\":null}\n")
        .await
        .unwrap();
    let mut answers = [
        serde_json::from_str::<Value>(&lines.next_line().await.unwrap().unwrap()).unwrap(),
        serde_json::from_str::<Value>(&lines.next_line().await.unwrap().unwrap()).unwrap(),
    ];
    answers.sort_by_key(|a| a["id"].as_i64());
    assert_eq!(answers[0], json!({ "id": 0, "ok": "http://127.0.0.1:1" }));
    assert_eq!(answers[1]["err"]["reason"], "not_found");
    their_write
        .write_all(b"{\"id\":0,\"err\":{\"reason\":\"invalid\",\"message\":\"no\"}}\n")
        .await
        .unwrap();
    assert_eq!(asking.await.unwrap(), Err(Failure::new("invalid", "no")));

    // A question the host never answers fails once it's gone, and so does every later one.
    let waiting = tokio::spawn({
        let peer = peer.clone();
        async move { peer.ask("call", json!({})).await }
    });
    lines.next_line().await.unwrap().unwrap();
    drop(their_write);
    drop(lines);
    assert_eq!(
        waiting.await.unwrap().unwrap_err().message,
        "the plugin host stopped"
    );
    assert_eq!(
        peer.ask("call", json!({})).await.unwrap_err().reason,
        "unavailable"
    );
}

#[tokio::test]
async fn a_host_without_plugins_lists_none_and_has_none_of_their_parts() {
    let none = Plugins::none();
    assert!(none.list().is_empty());
    assert!(none.route_for("GET", "/plugins/notes/count").is_none());
    let request = PluginPageRequest {
        plugin: "docs".into(),
        slot: PluginSlot::Page,
        path: "".into(),
        query: Default::default(),
        task_id: None,
    };
    assert_eq!(
        none.page(&request, &Session::board()).await.unwrap_err(),
        huntaway_board::Fail::Error(RpcError::not_found("plugin page", "docs/page"))
    );
}

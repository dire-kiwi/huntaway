use super::*;
use crate::mcp::calls::{self, Call};
use crate::testing::{Board, board_with, script};

/// In place of Node: a plugin that says what it was asked, and asks the board of its own.
const NODE: &str = r#"#!/bin/sh
info='{"id":"notes","name":"Notes","version":"1","description":null,"nav":{"title":"Notes"},"settings":null,"task":true,"mcp":{"tools":["add","ask"]},"error":null}'
tool='"inputSchema":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}'
echo "{\"ready\":[{\"info\":$info,\"mcp\":{\"tools\":[{\"name\":\"add\",\"description\":\"Adds\",\"read_only\":true,$tool},{\"name\":\"ask\",\"description\":\"Asks\",\"read_only\":false,$tool}],\"pre_approved\":true,\"most\":1000},\"calls\":{\"delete\":\"operate\"}}]}"
while read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"answer":7'*) echo "{\"id\":$asked,\"ok\":$(printf '%s' "$line" | sed 's/.*"ok":\(.*\)}$/\1/')}" ;;
    *'"do":"instructions"'*) echo "{\"id\":$id,\"ok\":\"Keep notes.\"}" ;;
    *'"do":"offers"'*) echo "{\"id\":$id,\"ok\":[\"add\"]}" ;;
    *'"tool":"add"'*) echo '{"emit":{"type":"plugin","plugin":"notes","topic":"notes","profile_id":null,"data":null,"reload":true}}'; echo "{\"id\":$id,\"ok\":{\"id\":3}}" ;;
    *'"tool":"ask"'*) asked=$id; echo '{"ask":7,"host":"task","id":"t"}' ;;
    *'"do":"page"'*) echo "{\"id\":$id,\"ok\":{\"type\":\"redirect\",\"path\":\"p\"}}" ;;
    *'"do":"call"'*) echo "{\"id\":$id,\"error\":{\"reason\":\"conflict\",\"message\":\"busy\"}}" ;;
    *'"do":"route"'*'"board":true'* | *'"board":true'*) echo "{\"id\":$id,\"ok\":{\"status\":201,\"headers\":[[\"x-own\",\"yes\"]],\"body\":\"aGk=\"}}" ;;
    *'"board":false'*) exit 0 ;;
  esac
done
"#;

async fn with_plugins() -> Board {
    let board = board_with(|c| {
        std::fs::create_dir_all(&c.home).unwrap();
        c.node_bin = format!("{}/node", c.home);
        c.plugin_host = Some("host.js".into());
        script(&c.node_bin, NODE);
    })
    .await;
    start(&board);
    ready(&board).await;
    board
}
fn running(board: &Board) -> String {
    board.thread("t");
    board.tx(|t| run::insert(t, "r", "t", run::Kind::Prompt, 0, &crate::platform::time::now()).map(drop)).unwrap();
    "r".into()
}

#[tokio::test]
async fn an_agent_has_a_plugins_tools() {
    let board = with_plugins().await;
    let run = running(&board);
    assert_eq!(servers(&board), [PluginServer { name: "notes".into(), pre_approved: true, tools: vec!["add".into(), "ask".into()] }]);
    assert!(mcp::served(&board).plugins.iter().any(|p| p.name == "notes") && serves(&board, "notes") && !serves(&board, "docs"));
    let id = json!(1);
    let said = answer(&board, &run, "notes", (&id, "initialize", &json!({}))).await;
    assert_eq!((&said["result"]["serverInfo"]["name"], &said["result"]["instructions"]), (&json!("notes"), &json!("Keep notes.")));
    let said = answer(&board, &run, "notes", (&id, "tools/list", &json!({}))).await;
    let tools = said["result"]["tools"].as_array().unwrap();
    assert_eq!((tools.len(), &tools[0]["name"], &tools[0]["annotations"]["readOnlyHint"]), (1, &json!("add"), &json!(true)));

    let mut events = board.events.watch(None).live;
    let ask = |id: &str, tool: &str, args: Value| {
        calls::call(&board, Call { id: id.into(), run: run.clone(), server: "notes".into(), tool: tool.into(), args, answer: None, from: None })
    };
    assert_eq!(ask("a", "add", json!({"text": "x"})).await, Ok(json!({"id": 3})));
    assert_eq!(events.recv().await.unwrap()["type"], "plugin");
    assert_eq!(ask("b", "ask", json!({"text": "x"})).await.unwrap()["title"], "A thread");
    assert!(ask("c", "add", json!({})).await.unwrap_err().message.starts_with("add needs text"));
    assert_eq!(ask("d", "drop", json!({})).await.unwrap_err().message, "unknown tool drop");
}

#[tokio::test]
async fn a_plugins_pages_calls_and_routes() {
    let board = with_plugins().await;
    assert_eq!(list(&board).await[0].name, "Notes");
    let (me, page_of) = (Session::board(), |slot| PluginPageRequest { plugin: "notes".into(), slot, ..PluginPageRequest::default() });
    assert_eq!(page(&board, &page_of(PluginPageRequestSlot::Task), &me).await.unwrap(), json!({"type": "redirect", "path": "p"}));
    assert_eq!(page(&board, &page_of(PluginPageRequestSlot::Settings), &me).await.unwrap_err().text(), "plugin page notes/settings not found");
    let call_of = |method: &str| PluginsCallPayload { plugin: "notes".into(), method: method.into(), payload: Value::Null };
    let wrong = call(&board, call_of("delete"), &me).await.unwrap_err();
    assert_eq!(wrong.wire().unwrap(), json!({"_tag": "PluginFailed", "plugin": "notes", "reason": "conflict", "message": "busy"}));
    assert!(matches!(call(&board, call_of("toString"), &me).await, Err(Error::NotFound { .. })));
    assert!(matches!(call(&board, call_of("delete"), &Session::new(Kind::Device, &["read"])).await, Err(Error::Forbidden { .. })));

    let get = async |token: &str| {
        let headers = HeaderMap::from_iter([(axum::http::header::AUTHORIZATION, format!("Bearer {token}").parse().unwrap())]);
        let path = Path(("notes".to_owned(), "count".to_owned()));
        route(Given(App::clone(&board)), path, Method::GET, "/plugins/notes/count".parse().unwrap(), headers, Bytes::new()).await
    };
    let response = get(&board.identity.token).await;
    assert_eq!((response.status().as_u16(), &response.headers()["x-own"]), (201, &"yes".parse::<axum::http::HeaderValue>().unwrap()));
    // This one ends their process: who waits is told, and it is started again.
    assert_eq!(get("nope").await.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn a_board_without_node_has_no_plugins() {
    let board = board_with(|c| {
        c.node_bin = format!("{}/none", c.home);
        c.plugin_host = Some("host.js".into());
    })
    .await;
    start(&board);
    assert!(list(&board).await.is_empty());
}

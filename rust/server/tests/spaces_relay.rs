//! The Space relay, `/api/spaces/v/<ticket>/…` (apps/server/src/http/spaces.test.ts, HE-35), against a stand-in for
//! whatever answers on a Space's port: it is the Space's to choose, so the relay must never follow it anywhere, and
//! always sandboxes what it passes on. And its media socket, piped both ways.

use std::sync::{Arc, Mutex};

use axum::extract::ws::{Message as WsMessage, WebSocketUpgrade};
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::identity::Identity;
use huntaway_server::board::Board;
use huntaway_server::{http, rpc};
use tokio_tungstenite::tungstenite::Message;

/// What answers on the Space's port, and the paths it was asked for.
async fn space_port(asked: Arc<Mutex<Vec<String>>>) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = axum::Router::new()
        .route(
            "/media",
            axum::routing::get(|ws: WebSocketUpgrade| async move {
                ws.protocols(["rcdp.v2"])
                    .on_upgrade(|mut socket| async move {
                        while let Some(Ok(m)) = socket.recv().await {
                            if let WsMessage::Text(t) = m {
                                let _ = socket
                                    .send(WsMessage::Text(format!("echo {}", t.as_str()).into()))
                                    .await;
                            }
                        }
                    })
            }),
        )
        .fallback(move |uri: Uri| {
            let asked = asked.clone();
            async move {
                asked.lock().unwrap().push(uri.path().to_owned());
                let answer: Response = match uri.path() {
                    "/ssrf" => (
                        StatusCode::FOUND,
                        [("location", format!("http://127.0.0.1:{port}/secret"))],
                    )
                        .into_response(),
                    "/in" => {
                        (StatusCode::TEMPORARY_REDIRECT, [("location", "/viewer/")]).into_response()
                    }
                    "/secret" => "LOOPBACK-ONLY-SECRET".into_response(),
                    "/viewer/" => (
                        [
                            ("content-type", "text/html"),
                            (
                                "content-security-policy",
                                "img-src *, sandbox allow-scripts allow-same-origin",
                            ),
                            ("set-cookie", "a=b"),
                        ],
                        "<script>steal()</script>",
                    )
                        .into_response(),
                    _ => StatusCode::NOT_FOUND.into_response(),
                };
                answer
            }
        });
    tokio::spawn(async move { axum::serve(listener, app).await });
    port
}

/// A board whose Spaces have one relay ticket open, to the Space port `port`; its address and the ticket.
async fn board(port: u16) -> (String, String, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let config = ServerConfig::test(&root);
    let identity = Identity::load(&huntaway_platform::DataDir::at(&root), &config).unwrap();
    let events = Arc::new(Events::new());
    let db = Arc::new(Db::memory(events.clone()));
    let server = Arc::new(rpc::Server::new(
        config,
        identity,
        db.clone(),
        Board::new(db, None),
        events,
    ));
    let (ticket, _) = server.spaces.open_relay("s1", port);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, http::router(server)).await });
    (format!("127.0.0.1:{at}"), ticket, dir)
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .unwrap()
}

#[tokio::test]
async fn passes_a_redirect_back_to_the_browser_rather_than_following_it_to_the_hosts_loopback() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let port = space_port(asked.clone()).await;
    let (at, ticket, _dir) = board(port).await;
    let out = client()
        .get(format!("http://{at}/api/spaces/v/{ticket}/ssrf"))
        .send()
        .await
        .unwrap();
    assert_eq!(out.status(), 302);
    assert!(!out.text().await.unwrap().contains("LOOPBACK-ONLY-SECRET"));
    assert_eq!(*asked.lock().unwrap(), ["/ssrf"]);
    // A redirect within the Space stays under the relay.
    let inside = client()
        .get(format!("http://{at}/api/spaces/v/{ticket}/in"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        inside.headers()["location"],
        format!("/api/spaces/v/{ticket}/viewer/").as_str()
    );
    let refused = client()
        .get(format!("http://{at}/api/spaces/v/nope/in"))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), 403);
    assert_eq!(
        refused.text().await.unwrap(),
        r#"{"error":"no such Space viewer ticket, or it expired: open the Space again"}"#
    );
}

#[tokio::test]
async fn sandboxes_a_page_from_the_space_whatever_csp_it_sends_and_drops_its_cookies() {
    let port = space_port(Arc::default()).await;
    let (at, ticket, _dir) = board(port).await;
    let r = client()
        .get(format!("http://{at}/api/spaces/v/{ticket}/viewer/"))
        .send()
        .await
        .unwrap();
    let csp = r.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(!csp.contains("allow-same-origin"), "{csp}");
    assert!(csp.ends_with(
        "frame-ancestors 'self'; sandbox allow-scripts allow-forms allow-popups allow-downloads allow-pointer-lock"
    ));
    assert!(r.headers().get("set-cookie").is_none());
    assert_eq!(r.text().await.unwrap(), "<script>steal()</script>");
}

#[tokio::test]
async fn pipes_the_viewers_media_socket_to_the_spaces() {
    let port = space_port(Arc::default()).await;
    let (at, ticket, _dir) = board(port).await;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut request = format!("ws://{at}/api/spaces/v/{ticket}/media")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("sec-websocket-protocol", "rcdp.v2".parse().unwrap());
    let (mut ws, answer) = tokio_tungstenite::connect_async(request).await.unwrap();
    assert_eq!(answer.headers()["sec-websocket-protocol"], "rcdp.v2");
    ws.send(Message::Text("hi".into())).await.unwrap();
    let got = ws.next().await.unwrap().unwrap();
    assert_eq!(got, Message::Text("echo hi".into()));
}

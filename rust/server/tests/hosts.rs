//! Hosts (docs/plan/08-hosts.md), whole Rust servers in this process, each on its own runtime: the cases of
//! apps/server/tests/e2e/hosts.test.ts. A hub links a host by URL and token and keeps a connection to it; a client of
//! the hub reaches the host's board through the relay with the session the hub sealed for it; forgetting the link ends
//! it. A host dials in with the hub token; another under its id is refused while it is connected; a host the hub dials
//! as a profile's assistant host can't be stood in for. (scripts/hosts-pairs.mjs runs the same against the TypeScript
//! server in every pairing.)

use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use huntaway_hosts::peer::{CallError, PeerClient};
use huntaway_hosts::pipe::dial;
use huntaway_platform::DataDir;
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::identity::Identity;
use huntaway_server::board::Board;
use huntaway_server::{http, rpc};
use serde_json::{Value, json};

const PATIENCE: Duration = Duration::from_secs(20);

/// A server on its own runtime and thread, until dropped (which ends its connections too).
struct Served {
    port: u16,
    token: String,
    host_id: String,
    hub_token: String,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Served {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Served {
    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

fn serve(
    dir: &Path,
    token: &str,
    host_id: Option<&str>,
    hubs: &[String],
    hub_token: Option<&str>,
) -> Served {
    std::fs::create_dir_all(dir).unwrap();
    if let Some(id) = host_id {
        std::fs::write(dir.join("host_id"), format!("{id}\n")).unwrap();
    }
    let mut config = ServerConfig::test(dir);
    config.token = Some(token.into());
    config.no_agents = true;
    config.no_discovery = true;
    config.hubs = hubs.to_vec();
    config.hub_token = hub_token.map(str::to_owned);
    let data = DataDir::open(&config.data_dir).unwrap();
    let identity = Identity::load(&data, &config).unwrap();
    let (host_id, hub) = (identity.host_id.clone(), identity.hub_token.clone());
    let events = Arc::new(Events::new());
    let db = match Db::open(&data, events.clone(), true, &mut |_| {}) {
        Ok((db, _)) => Arc::new(db),
        Err(_) => panic!("the database opens"),
    };
    let board = Board::new(db.clone(), Some(config.home.clone()));
    let (port_tx, port_rx) = mpsc::channel();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                .await
                .unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = Arc::new(rpc::Server::new(config, identity, db, board, events));
            let _hosts = server.hosts.start(&server.config, &server.identity, port);
            port_tx.send(port).unwrap();
            tokio::select! {
                _ = axum::serve(listener, http::router(server)) => {}
                _ = stopped => {}
            }
        });
        runtime.shutdown_timeout(Duration::from_millis(100));
    });
    Served {
        port: port_rx.recv_timeout(PATIENCE).unwrap(),
        token: token.into(),
        host_id,
        hub_token: hub,
        stop: Some(stop),
        thread: Some(thread),
    }
}

/// A client of `s`'s own board over its websocket.
async fn board(s: &Served) -> PeerClient {
    let end = dial(&format!("ws://127.0.0.1:{}/api/rpc", s.port), &[])
        .await
        .unwrap();
    PeerClient::over(end, &s.token)
}

/// A client of a host through `hub`'s relay, with no token on its requests (as the web app's).
async fn relayed(hub: &Served, ticket: &str) -> PeerClient {
    let end = dial(
        &format!("ws://127.0.0.1:{}/api/relay/{ticket}", hub.port),
        &[],
    )
    .await
    .unwrap();
    PeerClient::over(end, "")
}

/// The hub's directory once `ready` holds of it (`hub.hosts.watch`).
async fn until(c: &PeerClient, ready: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let mut watch = c.stream("hub.hosts.watch", &Value::Null).await.unwrap();
    tokio::time::timeout(PATIENCE, async {
        while let Some(Ok(hosts)) = watch.next().await {
            let hosts = hosts.as_array().cloned().unwrap_or_default();
            if ready(&hosts) {
                return hosts;
            }
        }
        panic!("the hub's hosts stream ended")
    })
    .await
    .expect("the hub's hosts never got there")
}

fn has(hosts: &[Value], id: &str, connected: bool) -> bool {
    hosts
        .iter()
        .any(|h| h["id"] == id && h["connected"] == connected)
}

fn hello(id: &str) -> Value {
    json!({"host_id": id, "name": "x", "protocol": 1, "version": "x", "capabilities": [], "commit": null, "agents": false, "updates_from": null})
}

/// What a dial-in under `id` with `hub`'s hub token is told when it attaches.
async fn attach_as(hub: &Served, id: &str) -> Result<Value, CallError> {
    let end = dial(&format!("ws://127.0.0.1:{}/api/rpc", hub.port), &[])
        .await
        .unwrap();
    let c = PeerClient::over(end, &hub.hub_token);
    let mut attach = c.stream("link.attach", &hello(id)).await?;
    match tokio::time::timeout(Duration::from_secs(2), attach.next()).await {
        Ok(Some(r)) => r,
        _ => Ok(Value::Null),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hub_links_a_host_by_url_and_token_a_client_reaches_its_board_through_the_relay_and_forgetting_ends_it()
 {
    let root = tempfile::tempdir().unwrap();
    let hub = serve(&root.path().join("hub"), "hub-token-1", None, &[], None);
    let host = serve(&root.path().join("host"), "host-token-1", None, &[], None);
    let b = board(&hub).await;

    // A wrong token is refused before anything is stored.
    let wrong = b
        .call_value("hub.hosts.add", json!({"url": host.url(), "token": "nope"}))
        .await
        .unwrap_err();
    assert_eq!(wrong.tag(), Some("Invalid"));
    assert!(wrong.reason().contains("refused the token"), "{wrong}");
    assert_eq!(
        b.call_value("hub.hosts.list", Value::Null)
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let added = b
        .call_value(
            "hub.hosts.add",
            json!({"url": format!("{}/", host.url()), "token": host.token}),
        )
        .await
        .unwrap();
    assert_eq!(added["id"], host.host_id);
    assert_eq!(added["url"], host.url());
    let linked = until(&b, |h| has(h, &host.host_id, true)).await;
    let entry = linked.iter().find(|h| h["id"] == host.host_id).unwrap();
    assert_eq!(entry["mode"], "outbound");
    assert_eq!(entry["status"], "connected");
    assert_eq!(linked[0]["local"], true);
    // Both ways: the host registers the hub as a link that reaches it back.
    let back = until(&board(&host).await, |h| has(h, &hub.host_id, true)).await;
    assert_eq!(
        back.iter().find(|h| h["id"] == hub.host_id).unwrap()["mode"],
        "reverse"
    );

    // Through the relay: the host's own board.
    let ticket = b
        .call_value("hub.hosts.openRelay", json!({"host_id": host.host_id}))
        .await
        .unwrap();
    let ticket = ticket["ticket"].as_str().unwrap().to_owned();
    let r = relayed(&hub, &ticket).await;
    assert_eq!(
        r.call_value("host.info", Value::Null).await.unwrap()["host_id"],
        host.host_id
    );
    assert!(
        r.call_value("profiles.list", Value::Null)
            .await
            .unwrap()
            .is_array()
    );
    // The relayed session never has `link`.
    let as_link = r
        .call_value("link.hello", hello(&host.host_id))
        .await
        .unwrap_err();
    assert_eq!(as_link.tag(), Some("Forbidden"));
    // A ticket is used once.
    let again = reqwest::get(format!("{}/api/relay/{ticket}", hub.url()))
        .await
        .unwrap();
    assert_eq!(again.status().as_u16(), 404);

    b.call_value(
        "hub.hosts.update",
        json!({"id": host.host_id, "name": "renamed", "uplink": true}),
    )
    .await
    .unwrap();
    let list = b.call_value("hub.hosts.list", Value::Null).await.unwrap();
    let renamed = list
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["id"] == host.host_id)
        .unwrap()
        .clone();
    assert_eq!(
        (renamed["name"].as_str(), renamed["uplink"].as_bool()),
        (Some("renamed"), Some(true))
    );

    b.call_value("hub.hosts.remove", json!({"id": host.host_id}))
        .await
        .unwrap();
    assert_eq!(
        b.call_value("hub.hosts.list", Value::Null)
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let gone = b
        .call_value("hub.hosts.openRelay", json!({"host_id": host.host_id}))
        .await
        .unwrap_err();
    assert_eq!(gone.tag(), Some("NotFound"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_dials_in_with_the_hub_token_and_a_second_under_its_id_is_refused_while_it_is_connected()
 {
    let root = tempfile::tempdir().unwrap();
    let hub = serve(&root.path().join("hub"), "hub-token-2", None, &[], None);
    let dial_in = [hub.url()];
    let host = serve(
        &root.path().join("host"),
        "host-token-2",
        None,
        &dial_in,
        Some(&hub.hub_token),
    );
    let b = board(&hub).await;
    let linked = until(&b, |h| has(h, &host.host_id, true)).await;
    assert_eq!(
        linked.iter().find(|h| h["id"] == host.host_id).unwrap()["mode"],
        "inbound"
    );

    // The hub reaches it through sockets it opens back to the hub: the relay, and the hub's own client.
    let ticket = b
        .call_value("hub.hosts.openRelay", json!({"host_id": host.host_id}))
        .await
        .unwrap();
    let r = relayed(&hub, ticket["ticket"].as_str().unwrap()).await;
    assert_eq!(
        r.call_value("host.info", Value::Null).await.unwrap()["host_id"],
        host.host_id
    );
    assert!(
        r.call_value("profiles.list", Value::Null)
            .await
            .unwrap()
            .is_array()
    );

    // Another claiming its id is refused while it is connected.
    let refused = attach_as(&hub, &host.host_id).await.unwrap_err();
    assert_eq!(refused.tag(), Some("LinkRefused"));
    assert!(
        refused
            .reason()
            .contains("is already connected to this hub"),
        "{refused}"
    );
    let list = b.call_value("hub.hosts.list", Value::Null).await.unwrap();
    assert_eq!(
        list.as_array()
            .unwrap()
            .iter()
            .filter(|h| h["id"] == host.host_id)
            .count(),
        1
    );

    // A wrong hub token gets nowhere.
    let stranger = serve(
        &root.path().join("stranger"),
        "stranger-token",
        None,
        &dial_in,
        Some("wrong"),
    );
    let end = dial(&format!("ws://127.0.0.1:{}/api/rpc", hub.port), &[])
        .await
        .unwrap();
    let wrong = PeerClient::over(end, "wrong")
        .call_value("link.hello", hello(&stranger.host_id))
        .await
        .unwrap_err();
    assert_eq!(wrong.tag(), Some("Unauthorized"));
    let list = b.call_value("hub.hosts.list", Value::Null).await.unwrap();
    assert!(
        !list
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["id"] == stranger.host_id)
    );

    // With its Mesh switch on, the host reaches the hub back: it registers the hub as a `hub` link.
    b.call_value(
        "hub.hosts.update",
        json!({"id": host.host_id, "mesh": true}),
    )
    .await
    .unwrap();
    let back = until(&board(&host).await, |h| has(h, &hub.host_id, true)).await;
    assert_eq!(
        back.iter().find(|h| h["id"] == hub.host_id).unwrap()["mode"],
        "hub"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_the_hub_dials_as_a_profiles_assistant_host_cant_be_stood_in_for_by_one_dialling_in_under_its_id()
 {
    let root = tempfile::tempdir().unwrap();
    let hub = serve(&root.path().join("hub"), "hub-token-3", None, &[], None);
    let host = serve(&root.path().join("host"), "host-token-3", None, &[], None);
    let host_id = host.host_id.clone();
    let b = board(&hub).await;
    b.call_value(
        "hub.hosts.add",
        json!({"url": host.url(), "token": host.token}),
    )
    .await
    .unwrap();
    until(&b, |h| has(h, &host_id, true)).await;
    let profile = b
        .call_value("profiles.create", json!({"profile": {"name": "Me"}}))
        .await
        .unwrap();
    b.call_value(
        "profiles.update",
        json!({"id": profile["id"], "patch": {"assistant_host": host_id}}),
    )
    .await
    .unwrap();

    // The dialled host goes; another dials in under its id, and is refused even though the link is down.
    drop(host);
    until(&b, |h| has(h, &host_id, false)).await;
    let refused = attach_as(&hub, &host_id).await.unwrap_err();
    assert_eq!(refused.tag(), Some("LinkRefused"));
    assert!(
        refused.reason().contains("links assistant host"),
        "{refused}"
    );
    let list = b.call_value("hub.hosts.list", Value::Null).await.unwrap();
    assert!(
        !list
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["id"] == host_id && h["connected"] == true)
    );
}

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
    serve_with(dir, token, host_id, hubs, hub_token, 0, |_| {})
}

/// [`serve`] on `port` (0: a free one), its configuration changed by `tweak` first.
fn serve_with(
    dir: &Path,
    token: &str,
    host_id: Option<&str>,
    hubs: &[String],
    hub_token: Option<&str>,
    port: u16,
    tweak: impl FnOnce(&mut ServerConfig),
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
    tweak(&mut config);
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
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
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
    let again = huntaway_platform::http::client()
        .get(format!("{}/api/relay/{ticket}", hub.url()))
        .send()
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

fn entry<'a>(hosts: &'a [Value], id: &str) -> Option<&'a Value> {
    hosts.iter().find(|h| h["id"] == id)
}

async fn ticket(c: &PeerClient, host: &str) -> Result<String, CallError> {
    let t = c
        .call_value("hub.hosts.openRelay", json!({ "host_id": host }))
        .await?;
    Ok(t["ticket"].as_str().unwrap().to_owned())
}

/// A client of `port`'s RPC over its websocket, with `token` on its requests.
async fn client_of(port: u16, token: &str) -> PeerClient {
    let end = dial(&format!("ws://127.0.0.1:{port}/api/rpc"), &[])
        .await
        .unwrap();
    PeerClient::over(end, token)
}

// hosts-mesh.test.ts's first case: hosts linked in a chain by URL each show and reach every other, both ways; a link's
// Mesh switch off makes it one way again.
#[tokio::test(flavor = "multi_thread")]
async fn hosts_linked_in_a_chain_each_show_and_reach_every_other_both_ways() {
    let root = tempfile::tempdir().unwrap();
    let a_s = serve(&root.path().join("a"), "a-token", None, &[], None);
    let b_s = serve(&root.path().join("b"), "b-token", None, &[], None);
    let c_s = serve(&root.path().join("c"), "c-token", None, &[], None);
    let (a, b, c) = (board(&a_s).await, board(&b_s).await, board(&c_s).await);
    let (a_id, b_id, c_id) = (
        a_s.host_id.clone(),
        b_s.host_id.clone(),
        c_s.host_id.clone(),
    );
    // A links B, B links C: each by URL and token, one way.
    a.call_value(
        "hub.hosts.add",
        json!({"url": b_s.url(), "token": b_s.token}),
    )
    .await
    .unwrap();
    b.call_value(
        "hub.hosts.add",
        json!({"url": c_s.url(), "token": c_s.token}),
    )
    .await
    .unwrap();

    // B shows A, which links it, as it does C; C shows B, and A through B; A shows C through B.
    let on_b = until(&b, |h| has(h, &a_id, true) && has(h, &c_id, true)).await;
    assert_eq!(entry(&on_b, &a_id).unwrap()["mode"], "reverse");
    assert!(entry(&on_b, &a_id).unwrap().get("mesh").is_none());
    assert_eq!(entry(&on_b, &c_id).unwrap()["mesh"], true);
    let on_c = until(&c, |h| has(h, &a_id, true) && has(h, &b_id, true)).await;
    assert_eq!(entry(&on_c, &b_id).unwrap()["mode"], "reverse");
    let a_on_c = entry(&on_c, &a_id).unwrap();
    assert_eq!(
        (&a_on_c["mode"], &a_on_c["through"], &a_on_c["route"]),
        (&json!("mesh"), &json!(b_id), &json!([b_id]))
    );
    let on_a = until(&a, |h| has(h, &c_id, true)).await;
    let c_on_a = entry(&on_a, &c_id).unwrap();
    assert_eq!(
        (&c_on_a["mode"], &c_on_a["through"]),
        (&json!("mesh"), &json!(b_id))
    );
    // Each host once, with no route back through itself.
    let mut ids: Vec<String> = on_a
        .iter()
        .map(|h| h["id"].as_str().unwrap().to_owned())
        .collect();
    ids.sort();
    let mut want = vec![a_id.clone(), b_id.clone(), c_id.clone()];
    want.sort();
    assert_eq!(ids, want);

    // A client of C reaches B (which links C) and A (two hops away); a client of A reaches C.
    let c_to_b = relayed(&c_s, &ticket(&c, &b_id).await.unwrap()).await;
    assert_eq!(
        c_to_b.call_value("host.info", Value::Null).await.unwrap()["host_id"],
        b_id
    );
    let c_to_a = relayed(&c_s, &ticket(&c, &a_id).await.unwrap()).await;
    assert_eq!(
        c_to_a.call_value("host.info", Value::Null).await.unwrap()["host_id"],
        a_id
    );
    assert!(
        c_to_a
            .call_value("profiles.list", Value::Null)
            .await
            .unwrap()
            .is_array()
    );
    let a_to_c = relayed(&a_s, &ticket(&a, &c_id).await.unwrap()).await;
    assert_eq!(
        a_to_c.call_value("host.info", Value::Null).await.unwrap()["host_id"],
        c_id
    );

    // A's Mesh switch off: B and C no longer reach A; A still reaches B, and C through it.
    a.call_value("hub.hosts.update", json!({"id": b_id, "mesh": false}))
        .await
        .unwrap();
    until(&b, |h| !has(h, &a_id, true)).await;
    until(&c, |h| entry(h, &a_id).is_none()).await;
    until(&a, |h| has(h, &b_id, true) && has(h, &c_id, true)).await;
    let refused = ticket(&c, &a_id).await.unwrap_err();
    assert_eq!(refused.tag(), Some("NotFound"));
}

/// What a host this one links may do here ends when the user says so, on sockets it has open too.
#[tokio::test(flavor = "multi_thread")]
async fn forgetting_a_host_or_turning_its_mesh_off_cuts_the_sockets_it_has_open_here() {
    for (n, method, with) in [
        (0, "hub.hosts.remove", json!({})),
        (1, "hub.hosts.update", json!({"mesh": false})),
    ] {
        let root = tempfile::tempdir().unwrap();
        let a_s = serve(&root.path().join("a"), &format!("a-{n}"), None, &[], None);
        let b_s = serve(&root.path().join("b"), &format!("b-{n}"), None, &[], None);
        let (a, b) = (board(&a_s).await, board(&b_s).await);
        a.call_value(
            "hub.hosts.add",
            json!({"url": b_s.url(), "token": b_s.token}),
        )
        .await
        .unwrap();
        until(&b, |h| has(h, &a_s.host_id, true)).await;
        let b_to_a = relayed(&b_s, &ticket(&b, &a_s.host_id).await.unwrap()).await;
        assert_eq!(
            b_to_a.call_value("host.info", Value::Null).await.unwrap()["host_id"],
            a_s.host_id
        );

        let mut payload = with;
        payload["id"] = json!(b_s.host_id);
        a.call_value(method, payload).await.unwrap();
        tokio::time::timeout(PATIENCE, b_to_a.closed())
            .await
            .unwrap_or_else(|_| panic!("the socket stayed open after {method}"));
        assert!(b_to_a.call_value("host.info", Value::Null).await.is_err());
    }
}

/// The proxy in the environment, which Node's `fetch` doesn't use either, is asked for nothing on this machine or a
/// linked host: it would be sent their tokens. This test runs itself again with one set, as that is read from the
/// process's environment.
#[tokio::test(flavor = "multi_thread")]
async fn the_environments_proxy_is_sent_no_hosts_calls() {
    if std::env::var_os("HUNTAWAY_TEST_PROXIED").is_some() {
        return proxied().await;
    }
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", proxy.local_addr().unwrap());
    let (asked, requests) = mpsc::channel();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for stream in proxy.incoming() {
            let Ok(mut s) = stream else { return };
            let mut head = [0; 4096];
            let n = s.read(&mut head).unwrap_or(0);
            let _ = asked.send(String::from_utf8_lossy(&head[..n]).into_owned());
            let _ = s.write_all(
                b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            );
        }
    });
    let mut again = tokio::process::Command::new(std::env::current_exe().unwrap());
    again
        .args(["--exact", "the_environments_proxy_is_sent_no_hosts_calls"])
        .env("HUNTAWAY_TEST_PROXIED", "1")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy");
    for name in ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
        again.env(name, &url);
    }
    let out = again.output().await.unwrap();
    let seen: Vec<String> = requests.try_iter().collect();
    assert!(seen.is_empty(), "the proxy was asked: {seen:#?}");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// Links a host by URL, and asks a board's MCP server through `mcp-stdio`, as an ACP agent does.
async fn proxied() {
    let root = tempfile::tempdir().unwrap();
    let hub = serve(&root.path().join("hub"), "hub-token-7", None, &[], None);
    let host = serve(&root.path().join("host"), "host-token-7", None, &[], None);
    let added = board(&hub)
        .await
        .call_value(
            "hub.hosts.add",
            json!({"url": host.url(), "token": host.token}),
        )
        .await;
    let mut bridge = tokio::process::Command::new(env!("CARGO_BIN_EXE_huntaway-rs"))
        .args([
            "mcp-stdio",
            &format!("{}/api/mcp/no-run/huntaway", hub.url()),
        ])
        .env_remove("HUNTAWAY_EXE")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = bridge.stdin.take().unwrap();
    let line = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    tokio::io::AsyncWriteExt::write_all(&mut input, format!("{line}\n").as_bytes())
        .await
        .unwrap();
    // It ends with its input, so that stays open until it has answered.
    let mut out = tokio::io::BufReader::new(bridge.stdout.take().unwrap());
    let mut said = String::new();
    tokio::time::timeout(
        PATIENCE,
        tokio::io::AsyncBufReadExt::read_line(&mut out, &mut said),
    )
    .await
    .expect("the bridge never answered")
    .unwrap();
    drop(input);
    bridge.wait().await.unwrap();
    assert_eq!(added.unwrap()["id"], host.host_id);
    // The board's own answer: this one, with no agents, has no MCP server.
    assert!(said.contains("no such API route"), "{said}");
}

// hosts-devices.test.ts: a phone pairs by PIN, reaches the hub and its linked host as a device, and unpairing it cuts
// it off.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_pairs_by_pin_reaches_the_hub_and_its_host_as_a_device_and_unpairing_cuts_it_off() {
    let root = tempfile::tempdir().unwrap();
    let hub = serve(&root.path().join("hub"), "hub-token-4", None, &[], None);
    let host = serve(&root.path().join("host"), "host-token-4", None, &[], None);
    let b = board(&hub).await;
    b.call_value(
        "hub.hosts.add",
        json!({"url": host.url(), "token": host.token}),
    )
    .await
    .unwrap();
    until(&b, |h| has(h, &host.host_id, true)).await;

    // The phone, with no token yet: pairing is off until the board turns it on.
    let stranger = client_of(hub.port, "").await;
    let health = stranger
        .call_value("public.health", Value::Null)
        .await
        .unwrap();
    assert!(
        health["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("device_pairing"))
    );
    let off = stranger
        .call_value("public.pair", json!({"pin": "000000", "name": "Phone"}))
        .await
        .unwrap_err();
    assert_eq!(off.tag(), Some("Unavailable"));

    let pin = b
        .call_value("hub.devices.startPairing", Value::Null)
        .await
        .unwrap()["pin"]
        .as_str()
        .unwrap()
        .to_owned();
    let paired = stranger
        .call_value("public.pair", json!({"pin": pin, "name": "Pixel 8"}))
        .await
        .unwrap();
    assert_eq!(paired["host_id"], hub.host_id);
    let listed = b.call_value("hub.devices.list", Value::Null).await.unwrap();
    assert_eq!(listed["devices"][0]["name"], "Pixel 8");
    assert_eq!(listed["pairing"], Value::Null);
    let token = paired["token"].as_str().unwrap().to_owned();

    // On the hub: reads and operating, but not settings or admin.
    let phone = client_of(hub.port, &token).await;
    assert!(
        phone
            .call_value("hub.hosts.list", Value::Null)
            .await
            .unwrap()
            .is_array()
    );
    assert!(
        phone
            .call_value("profiles.list", Value::Null)
            .await
            .unwrap()
            .is_array()
    );
    for (tag, payload) in [
        ("hub.devices.list", Value::Null),
        ("profiles.create", json!({"profile": {"name": "Nope"}})),
        ("hub.devices.startPairing", Value::Null),
    ] {
        let e = phone.call_value(tag, payload).await.unwrap_err();
        assert_eq!(e.tag(), Some("Forbidden"), "{tag}");
    }

    // On the linked host, through the relay: a device's session there too.
    let t = ticket(&phone, &host.host_id).await.unwrap();
    let end = dial(&format!("ws://127.0.0.1:{}/api/relay/{t}", hub.port), &[])
        .await
        .unwrap();
    let relayed = PeerClient::over(end, &token);
    assert_eq!(
        relayed.call_value("host.info", Value::Null).await.unwrap()["host_id"],
        host.host_id
    );
    let e = relayed
        .call_value("profiles.create", json!({"profile": {"name": "Nope"}}))
        .await
        .unwrap_err();
    assert_eq!(e.tag(), Some("Forbidden"));
    // A stream of the phone's on the hub ends with its pairing.
    let mut watching = phone.stream("hub.hosts.watch", &Value::Null).await.unwrap();
    assert!(watching.next().await.unwrap().is_ok());

    // Unpaired: the token is refused, its stream ends, and the relayed socket ends.
    b.call_value("hub.devices.revoke", json!({"id": paired["device"]["id"]}))
        .await
        .unwrap();
    let e = phone
        .call_value("hub.hosts.list", Value::Null)
        .await
        .unwrap_err();
    assert_eq!(e.tag(), Some("Unauthorized"));
    let ended = tokio::time::timeout(PATIENCE, async {
        loop {
            match watching.next().await {
                Some(Ok(_)) => continue,
                other => return other,
            }
        }
    })
    .await
    .unwrap();
    assert!(
        matches!(&ended, Some(Err(e)) if e.tag() == Some("Unauthorized")),
        "{ended:?}"
    );
    let after = tokio::time::timeout(
        Duration::from_secs(10),
        relayed.call_value("host.info", Value::Null),
    )
    .await;
    assert!(
        !matches!(after, Ok(Ok(_))),
        "the relayed socket still answers"
    );

    // A device unpairs itself; a board session can't "unpair itself".
    let pin = b
        .call_value("hub.devices.startPairing", Value::Null)
        .await
        .unwrap()["pin"]
        .as_str()
        .unwrap()
        .to_owned();
    let second = stranger
        .call_value("public.pair", json!({"pin": pin, "name": "Tablet"}))
        .await
        .unwrap();
    let tablet = client_of(hub.port, second["token"].as_str().unwrap()).await;
    tablet
        .call_value("hub.devices.unpair", Value::Null)
        .await
        .unwrap();
    let e = tablet
        .call_value("hub.hosts.list", Value::Null)
        .await
        .unwrap_err();
    assert_eq!(e.tag(), Some("Unauthorized"));
    let e = b
        .call_value("hub.devices.unpair", Value::Null)
        .await
        .unwrap_err();
    assert_eq!(e.tag(), Some("Invalid"));
    assert_eq!(
        b.call_value("hub.devices.list", Value::Null).await.unwrap()["devices"],
        json!([])
    );
}

// hosts-assistant.test.ts's case without the agent: the hub sends `assistant.get` for a profile whose assistant runs on
// a linked host to that host's profile of the same name; asked for its own, it's the hub's; offline, it says so.
#[tokio::test(flavor = "multi_thread")]
async fn the_hub_sends_a_profiles_assistant_to_its_host() {
    let root = tempfile::tempdir().unwrap();
    let hub_s = serve(&root.path().join("hub"), "hub-token-5", None, &[], None);
    let host_s = serve(&root.path().join("host"), "host-token-5", None, &[], None);
    let (hub, host) = (board(&hub_s).await, board(&host_s).await);
    let host_id = host_s.host_id.clone();
    hub.call_value(
        "hub.hosts.add",
        json!({"url": host_s.url(), "token": host_s.token}),
    )
    .await
    .unwrap();
    hub.call_value(
        "hub.hosts.update",
        json!({"id": host_id, "name": "homeserver"}),
    )
    .await
    .unwrap();
    until(&hub, |h| has(h, &host_id, true)).await;
    let personal = hub
        .call_value("profiles.create", json!({"profile": {"name": "personal"}}))
        .await
        .unwrap();
    hub.call_value(
        "profiles.update",
        json!({"id": personal["id"], "patch": {"assistant_host": host_id}}),
    )
    .await
    .unwrap();

    // The host has no personal profile yet.
    let none = hub
        .call_value("assistant.get", json!({"profile_id": personal["id"]}))
        .await
        .unwrap_err();
    let CallError::Failed(e) = &none else {
        panic!("{none:?}")
    };
    assert_eq!(e["reason"], "no_profile");
    assert!(
        e["detail"]
            .as_str()
            .unwrap()
            .contains("homeserver has no profile named personal")
    );
    let there = host
        .call_value("profiles.create", json!({"profile": {"name": "personal"}}))
        .await
        .unwrap();

    // Its own profile's, on that host, which says so; none is made on the hub.
    let a = hub
        .call_value("assistant.get", json!({"profile_id": personal["id"]}))
        .await
        .unwrap();
    assert_eq!(
        (&a["host_id"], &a["task_type"], &a["profile_id"]),
        (&json!(host_id), &json!("assistant"), &there["id"])
    );
    assert_eq!(
        host.call_value("tasks.get", json!({"id": a["id"]}))
            .await
            .unwrap()["id"],
        a["id"]
    );

    // Asked for the hub's own (`here`), it's the hub's.
    let own = hub
        .call_value(
            "assistant.get",
            json!({"profile_id": personal["id"], "here": true}),
        )
        .await
        .unwrap();
    assert_eq!(own["host_id"], hub_s.host_id);

    // Offline: says so, rather than using the hub's.
    drop(host);
    drop(host_s);
    until(&hub, |h| has(h, &host_id, false)).await;
    let e = hub
        .call_value("assistant.get", json!({"profile_id": personal["id"]}))
        .await
        .unwrap_err();
    assert_eq!(e.tag(), Some("Unavailable"));
    assert_eq!(
        e.reason(),
        "personal's assistant runs on homeserver, which is offline"
    );
    // Without the setting, it's the hub's own.
    hub.call_value(
        "profiles.update",
        json!({"id": personal["id"], "patch": {"assistant_host": null}}),
    )
    .await
    .unwrap();
    assert_eq!(
        hub.call_value("assistant.get", json!({"profile_id": personal["id"]}))
            .await
            .unwrap()["id"],
        own["id"]
    );
}

/// The stand-in ssh's command line: rust/testing's fake-ssh (with `HUNTAWAY_FAKES=rust`, or no node; `cargo build -p
/// huntaway-testing`), else scripts/fake-ssh.mjs under `HUNTAWAY_NODE`, else `node` on PATH; None (the test is
/// skipped, saying so) without either.
fn fake_ssh() -> Option<String> {
    if huntaway_testing::rust_fakes() {
        return huntaway_testing::bin("fake-ssh").map(|p| format!("'{}'", p.display()));
    }
    let node = std::env::var("HUNTAWAY_NODE").unwrap_or_else(|_| "node".into());
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/fake-ssh.mjs");
    huntaway_testing::has_node().then(|| format!("{node} '{}'", script.display()))
}

/// A port nothing listens on now.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

// hosts.test.ts's SSH case: a hub links a host over SSH, the forced command (this build's `ssh-host`) gives its token,
// and the hub follows it through a tunnel; ssh runs as the specification says. The stand-in ssh is
// rust/testing's fake-ssh or scripts/fake-ssh.mjs (`fake_ssh`): no sshd, no key installed anywhere.
#[tokio::test(flavor = "multi_thread")]
async fn a_hub_links_a_host_over_ssh_and_follows_it_through_a_tunnel() {
    let Some(ssh) = fake_ssh() else {
        eprintln!("skipped: no fake ssh (node, or cargo build -p huntaway-testing)");
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let host_dir = root.path().join("host");
    std::fs::create_dir_all(&host_dir).unwrap();
    // `ssh-host` reads the board token from the data folder.
    std::fs::write(host_dir.join("auth_token"), "host-token-6\n").unwrap();
    let host = serve(&host_dir, "host-token-6", None, &[], None);
    let fake = root.path().join("ssh");
    let env = root.path().join("fake-ssh.env");
    let log = root.path().join("fake-ssh.log");
    huntaway_platform::proc::write_executable(
        &fake,
        format!(
            "#!/bin/sh\nFAKE_SSH_ENV={} FAKE_SSH_LOG={} exec {ssh} \"$@\"\n",
            env.display(),
            log.display(),
        ),
    )
    .unwrap();
    std::fs::write(
        &env,
        format!(
            "FAKE_SSH_HOST={}\nFAKE_SSH_PORT={}\nFAKE_SSH_DATA_DIR={}\n",
            env!("CARGO_BIN_EXE_huntaway-rs"),
            host.port,
            host_dir.display()
        ),
    )
    .unwrap();
    let hub_dir = root.path().join("hub");
    let fake_bin = fake.to_string_lossy().into_owned();
    let hub = serve_with(&hub_dir, "hub-token-6", None, &[], None, 0, |c| {
        c.ssh_bin = fake_bin;
    });
    let b = board(&hub).await;

    let bad = b
        .call_value("hub.hosts.addSsh", json!({"target": "-oProxyCommand=evil"}))
        .await
        .unwrap_err();
    assert_eq!(bad.tag(), Some("Invalid"));
    assert!(
        !log.exists(),
        "ssh never ran for a target that starts with -"
    );

    let key = b.call_value("hub.hosts.sshKey", Value::Null).await.unwrap();
    assert!(
        key["public_key"]
            .as_str()
            .unwrap()
            .starts_with("ssh-ed25519 ")
    );
    let added = b
        .call_value(
            "hub.hosts.addSsh",
            json!({"target": "me@there", "ssh_port": 2222, "remote_port": host.port}),
        )
        .await
        .unwrap();
    assert_eq!(
        (&added["id"], &added["started"]),
        (&json!(host.host_id), &json!(false))
    );
    let linked = until(&b, |h| has(h, &host.host_id, true)).await;
    let e = entry(&linked, &host.host_id).unwrap();
    assert_eq!(
        (&e["mode"], &e["url"]),
        (&json!("ssh"), &json!("ssh://me@there"))
    );

    let r = relayed(&hub, &ticket(&b, &host.host_id).await.unwrap()).await;
    assert_eq!(
        r.call_value("host.info", Value::Null).await.unwrap()["host_id"],
        host.host_id
    );

    // ssh was run as the specification says: the hub's key, its own known_hosts, batch mode, the port given.
    let calls: Vec<Vec<String>> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let first = calls[0].join(" ");
    for part in [
        "IdentitiesOnly=yes",
        "BatchMode=yes",
        "StrictHostKeyChecking=accept-new",
        "UserKnownHostsFile=",
        "-p 2222",
        "me@there link",
    ] {
        assert!(first.contains(part), "{part} in {first}");
    }
    assert!(calls.iter().any(|c| {
        let c = c.join(" ");
        c.contains("ExitOnForwardFailure=yes") && c.contains(&format!(":127.0.0.1:{}", host.port))
    }));
}

// The old ssh.test.ts's ssh-host cases. HA-278: ssh-host never starts a host, and a hub adding one (`link`) is told at
// once that none runs. HA-271: otherwise it waits for one that is restarting (an Update), so the hub reconnects
// without a failure for each restart.
#[tokio::test(flavor = "multi_thread")]
async fn ssh_host_says_at_once_that_no_host_runs_when_one_is_being_added_and_otherwise_waits() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("host");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("auth_token"), "host-token-7\n").unwrap();
    let port = free_port();
    let ssh_host = |original: &str| {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_huntaway-rs"))
            .args(["ssh-host", "--port", &port.to_string(), "--data-dir"])
            .arg(&dir)
            .env("SSH_ORIGINAL_COMMAND", original)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    };
    let refused = ssh_host("link").wait_with_output().await.unwrap();
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("no host is running on port"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );

    // Started before the host: it waits, and answers once the host is up.
    let waiting = ssh_host("ensure");
    let host = serve_with(&dir, "host-token-7", None, &[], None, port, |_| {});
    let printed = waiting.wait_with_output().await.unwrap();
    assert!(printed.status.success());
    let line: Value = serde_json::from_slice(&printed.stdout).unwrap();
    assert_eq!(
        (
            &line["token"],
            &line["started"],
            &line["port"],
            &line["info"]["host_id"]
        ),
        (
            &json!("host-token-7"),
            &json!(false),
            &json!(port),
            &json!(host.host_id)
        )
    );
}

//! huntaway-client against the Rust server end to end: `huntaway-rs` serves the TS demo board's database (rust/server's
//! fixtures) on a free port in this process, and the client follows its board over a real websocket, with the native
//! connector, timers and HTTP fallback. Stopping the server and starting it again on the same port is a new boot: the
//! client reconnects and takes a fresh snapshot.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use clap::Parser;
use futures::executor::LocalPool;
use futures::future::{Either, select};
use huntaway_client::client::{Client, ClientOptions};
use huntaway_client::native::{LocalRuntime, NativeConnector, NativeHttp};
use huntaway_client::runtime::HttpPost;
use huntaway_client::session::SessionState;
use huntaway_client::{Board, Observable};
use serde_json::{Value, json};

const DEMO: &str = include_str!("../../server/tests/fixtures/demo.sql");
/// The TS test server's board token and host id, which the fixture was captured with.
const TOKEN: &str = "156d0bd22874c9f84da2822e8afbeed2e77d6af3298c73f739dcb5afd5c97c84";
const HOST_ID: &str = "79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf";
/// How long a test waits for what it expects before it fails.
const PATIENCE: Duration = Duration::from_secs(20);

fn data_folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("huntaway-client-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    let db = rusqlite::Connection::open(dir.join("board.db")).unwrap();
    db.execute_batch(DEMO).unwrap();
    drop(db);
    std::fs::write(dir.join("host_id"), format!("{HOST_ID}\n")).unwrap();
    std::fs::write(dir.join("auth_token"), format!("{TOKEN}\n")).unwrap();
    std::fs::write(
        dir.join("ui/index.html"),
        "<!doctype html><title>Huntaway</title>",
    )
    .unwrap();
    dir
}

#[derive(Parser)]
struct Flags {
    #[command(flatten)]
    serve: huntaway_platform::config::ServeFlags,
}

/// huntaway-rs on its own runtime and thread, until dropped (which ends its connections too).
struct Served {
    port: u16,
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

fn serve(dir: &std::path::Path, port: u16) -> Served {
    use huntaway_platform::{
        DataDir, config::ServerConfig, db::Db, events::Events, identity::Identity,
    };
    use huntaway_server::{board::Board, http, rpc};
    let flags = Flags::parse_from([
        "huntaway-rs".into(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        port.to_string(),
        "--name".into(),
        "test".into(),
        "--no-agents".into(),
        "--no-discovery".into(),
        "--data-dir".into(),
        dir.display().to_string(),
        "--ui-dir".into(),
        dir.join("ui").display().to_string(),
    ]);
    let config = ServerConfig::from_flags(flags.serve).unwrap();
    let data = DataDir::open(&config.data_dir).unwrap();
    let identity = Identity::load(&data, &config).unwrap();
    let events = std::sync::Arc::new(Events::new());
    let db = match Db::open(&data, events.clone(), true, &mut |_| {}) {
        Ok((db, _)) => std::sync::Arc::new(db),
        Err(_) => panic!("the demo database opens"),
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
            port_tx.send(port).unwrap();
            let server = std::sync::Arc::new(rpc::Server::new(config, identity, db, board, events));
            // The links it dials, as the composition root starts them once it listens.
            let _hosts = server.hosts.start(&server.config, &server.identity, port);
            let app = http::router(server);
            tokio::select! {
                _ = axum::serve(listener, app) => {}
                _ = stopped => {}
            }
        });
        // Its open websockets go with it.
        runtime.shutdown_timeout(Duration::from_millis(100));
    });
    Served {
        port: port_rx.recv_timeout(PATIENCE).unwrap(),
        stop: Some(stop),
        thread: Some(thread),
    }
}

/// Runs the pool until `pick` picks something from the board, failing after a while.
fn until<R>(
    pool: &mut LocalPool,
    board: &Observable<Board>,
    what: &str,
    pick: impl FnMut(&Board) -> Option<R>,
) -> R {
    let wait = board.wait_until(pick);
    match pool.run_until(select(
        Box::pin(wait),
        Box::pin(async_io::Timer::after(PATIENCE)),
    )) {
        Either::Left((r, _)) => r,
        Either::Right(_) => panic!(
            "timed out waiting for {what}: {:#?}",
            board.with(|b| (b.connected, b.loaded, b.tasks.len()))
        ),
    }
}

fn client(pool: &LocalPool, port: u16) -> Client {
    let rt = Rc::new(LocalRuntime(pool.spawner()));
    Client::new(
        rt.clone(),
        Rc::new(NativeConnector { rt }),
        ClientOptions {
            server_url: format!("ws://127.0.0.1:{port}/api/rpc"),
            token: Some(TOKEN.into()),
            http: Some(Rc::new(NativeHttp)),
        },
    )
}

#[test]
fn follows_the_board_of_huntaway_rs_and_takes_a_fresh_one_after_it_restarts() {
    let dir = data_folder("board");
    let mut pool = LocalPool::new();
    let server = serve(&dir, 0);
    let port = server.port;
    let c = client(&pool, port);
    let board = c.board().clone();
    let tasks = until(&mut pool, &board, "the board", |b| {
        (b.loaded && b.connected).then(|| b.tasks.len())
    });
    let b = board.get();
    assert_eq!(b.authed, Some(true));
    assert_eq!(b.local_host_id.as_deref(), Some(HOST_ID));
    assert_eq!(b.hosts[0].name, "test");
    assert!(tasks > 0);
    assert_eq!(b.profiles[0].name, "Default");
    let boot = c.host_board(HOST_ID).get().unwrap().boot;
    // A call over the websocket.
    let any = b.tasks.values().next().unwrap().id.clone();
    let got = pool
        .run_until(c.call(HOST_ID, "tasks.get", json!({"id": any})))
        .unwrap();
    assert_eq!(got["id"], Value::String(any));

    // Stopped: the board stays as it was, offline.
    drop(server);
    until(&mut pool, &board, "the board to go offline", |b| {
        (!b.connected).then_some(())
    });
    assert_eq!(board.with(|b| (b.loaded, b.tasks.len())), (true, tasks));
    assert!(matches!(
        c.session_view(HOST_ID).state,
        SessionState::Offline { .. }
    ));

    // Started again on the same port and folder: a new boot, so a fresh snapshot rather than a replay.
    let _again = serve(&dir, port);
    until(&mut pool, &board, "the board to come back", |b| {
        b.connected.then_some(())
    });
    let hb = c.host_board(HOST_ID).clone();
    let fresh = {
        let wait = hb.wait_until(|h| {
            h.as_ref()
                .filter(|h| h.boot != boot)
                .map(|h| h.boot.clone())
        });
        match pool.run_until(select(
            Box::pin(wait),
            Box::pin(async_io::Timer::after(PATIENCE)),
        )) {
            Either::Left((b, _)) => b,
            Either::Right(_) => panic!("no new boot"),
        }
    };
    assert_ne!(fresh, boot);
    assert_eq!(board.with(|b| b.tasks.len()), tasks);
    drop(c);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn calls_huntaway_rs_over_http() {
    let dir = data_folder("http");
    let mut pool = LocalPool::new();
    let server = serve(&dir, 0);
    let line = format!(
        "{}\n",
        json!({"_tag": "Request", "id": 0, "tag": "host.info", "payload": null, "headers": [["authorization", format!("Bearer {TOKEN}")]]})
    );
    let body = pool
        .run_until(NativeHttp.post(&format!("http://127.0.0.1:{}/api/rpc", server.port), line))
        .unwrap();
    let exit: Value = serde_json::from_str(body.lines().next().unwrap()).unwrap();
    assert_eq!(exit["exit"]["value"]["host_id"], HOST_ID);
    drop(server);
    let _ = std::fs::remove_dir_all(dir);
}

/// A board of its own (an empty data folder, migrated on open) with `token` and `host_id`.
fn empty_folder(name: &str, token: &str, host_id: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("huntaway-client-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    std::fs::write(dir.join("host_id"), format!("{host_id}\n")).unwrap();
    std::fs::write(dir.join("auth_token"), format!("{token}\n")).unwrap();
    std::fs::write(
        dir.join("ui/index.html"),
        "<!doctype html><title>Huntaway</title>",
    )
    .unwrap();
    dir
}

#[test]
fn follows_a_linked_hosts_board_through_a_huntaway_rs_hubs_relay() {
    const HUB_TOKEN: &str = "a0aa0aa0aa0aa0aa0aa0aa0aa0aa0aa0aa0aa0aa0aa0aa0aa0aa0aa0aa0aa0aa0";
    const HUB_ID: &str = "b1bb1bb1bb1bb1bb1bb1bb1bb1bb1bb1bb1bb1bb1bb1bb1bb1bb1bb1bb1bb1bb";
    let host_dir = data_folder("relay-host");
    let hub_dir = empty_folder("relay-hub", HUB_TOKEN, HUB_ID);
    let mut pool = LocalPool::new();
    let host = serve(&host_dir, 0);
    let hub = serve(&hub_dir, 0);
    // The hub links the host by its URL and board token, as Settings → Hosts does.
    let line = format!(
        "{}\n",
        json!({"_tag": "Request", "id": 0, "tag": "hub.hosts.add",
            "payload": {"url": format!("http://127.0.0.1:{}", host.port), "token": TOKEN},
            "headers": [["authorization", format!("Bearer {HUB_TOKEN}")]]})
    );
    let body = pool
        .run_until(NativeHttp.post(&format!("http://127.0.0.1:{}/api/rpc", hub.port), line))
        .unwrap();
    let exit: Value = serde_json::from_str(body.lines().next().unwrap()).unwrap();
    assert_eq!(exit["exit"]["value"]["id"], HOST_ID, "{exit}");

    // A client of the hub: the hub's own board, and the host's through the hub's relay (a ticket per connection,
    // once the hub's directory says the host is connected).
    let rt = Rc::new(LocalRuntime(pool.spawner()));
    let c = Client::new(
        rt.clone(),
        Rc::new(NativeConnector { rt }),
        ClientOptions {
            server_url: format!("ws://127.0.0.1:{}/api/rpc", hub.port),
            token: Some(HUB_TOKEN.into()),
            http: Some(Rc::new(NativeHttp)),
        },
    );
    let board = c.board().clone();
    let tasks = until(
        &mut pool,
        &board,
        "the linked host's tasks on the merged board",
        |b| {
            (b.loaded
                && b.hosts.iter().any(|h| h.id == HOST_ID && h.connected)
                && !b.tasks.is_empty())
            .then(|| b.tasks.len())
        },
    );
    assert!(tasks > 0);
    let host_board = c
        .host_board(HOST_ID)
        .get()
        .expect("the host's board, relayed");
    assert_eq!(host_board.host_id, HOST_ID);
    // A call to the host goes through the relay, with the session the hub sealed for it.
    let any = host_board.tasks.values().next().unwrap().id.clone();
    let got = pool
        .run_until(c.call(HOST_ID, "tasks.get", json!({"id": any})))
        .unwrap();
    assert_eq!(got["id"], Value::String(any));
    let info = pool
        .run_until(c.call(HOST_ID, "host.info", Value::Null))
        .unwrap();
    assert_eq!(info["host_id"], HOST_ID);
    drop(c);
    drop(hub);
    drop(host);
    let _ = std::fs::remove_dir_all(host_dir);
    let _ = std::fs::remove_dir_all(hub_dir);
}

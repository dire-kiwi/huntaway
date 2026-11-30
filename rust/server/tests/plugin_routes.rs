//! R7.13: a plugin's HTTP route over the server's own HTTP edge (http.rs `plugin_route`), through the Node plugin host
//! with apps/plugin-host/tests/plugins.ts's `gate` plugin: public routes beside a board-only one. The server authorises
//! the route it matched, and that route alone answers: neither a `Host` header nor a path the plugin host's router reads
//! differently (`..`, an escaped `.`) reaches the board-only route without the board token.
//!
//! It needs Node and the plugin host's packages (`pnpm install`): without them it says so and passes, as the workspace's
//! plain `cargo test` runs where nothing of Node's is installed.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use futures_util::future::BoxFuture;
use huntaway_mcp::plugins::{BoardLinks, Failure, HostCommand, HostFacts, Plugins, Services};
use huntaway_mcp::servers::McpServers;
use huntaway_platform::DataDir;
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::identity::Identity;
use huntaway_server::board::Board;
use huntaway_server::{http, rpc};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TOKEN: &str = "plugin-routes-token";
const PATIENCE: Duration = Duration::from_secs(30);

struct Links;

impl BoardLinks for Links {
    fn board_url(&self) -> String {
        "http://127.0.0.1:1".into()
    }

    fn send_to_task(
        &self,
        _task: String,
        _text: String,
    ) -> BoxFuture<'static, Result<(), Failure>> {
        Box::pin(async { Err(Failure::new("unavailable", "no agents here")) })
    }
}

/// A server with the `gate` plugin on its own runtime and thread, until dropped.
struct Served {
    port: u16,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    _dir: tempfile::TempDir,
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

/// The server, or None where there's no plugin host to run.
fn serve() -> Option<Served> {
    let checkout = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let mut command = HostCommand::of_checkout(&checkout, false);
    if !command.installed()
        || std::process::Command::new(&command.node)
            .arg("--version")
            .output()
            .is_err()
    {
        eprintln!(
            "skipped: no plugin host here (Node, and pnpm install in {})",
            checkout.display()
        );
        return None;
    }
    command.args = vec![
        "--plugins".into(),
        "apps/plugin-host/tests/plugins.ts#gateOnly".into(),
    ];
    let dir = tempfile::tempdir().unwrap();
    let mut config = ServerConfig::test(dir.path());
    config.token = Some(TOKEN.into());
    config.no_agents = true;
    config.no_discovery = true;
    let data = DataDir::open(&config.data_dir).unwrap();
    let identity = Identity::load(&data, &config).unwrap();
    let events = Arc::new(Events::new());
    let db = match Db::open(&data, events.clone(), true, &mut |_| {}) {
        Ok((db, _)) => Arc::new(db),
        Err(_) => panic!("the database opens"),
    };
    let board = Board::new(db.clone(), Some(config.home.clone()));
    let facts = HostFacts {
        root: dir.path().to_path_buf(),
        host_id: identity.host_id.clone(),
        host_name: "test".into(),
    };
    let (port_tx, port_rx) = mpsc::channel();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let services = Arc::new(Services {
                db: db.clone(),
                events: events.clone(),
                links: Arc::new(Links),
            });
            let servers = Arc::new(McpServers::new("0.1.0"));
            let plugins = Plugins::start(&command, &facts, services, &servers).await;
            let server = Arc::new(rpc::Server::new(config, identity, db, board, events));
            server.set_plugins(plugins);
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                .await
                .unwrap();
            port_tx.send(listener.local_addr().unwrap().port()).unwrap();
            tokio::select! {
                _ = axum::serve(listener, http::router(server)) => {}
                _ = stopped => {}
            }
        });
        runtime.shutdown_timeout(Duration::from_millis(100));
    });
    Some(Served {
        port: port_rx.recv_timeout(PATIENCE).unwrap(),
        stop: Some(stop),
        thread: Some(thread),
        _dir: dir,
    })
}

/// Sends `request` as it is (a raw HTTP/1.1 request, so its path and `Host` are exactly what's written) and gives the
/// answer's status and body.
async fn raw(port: u16, request: &str) -> (u16, String) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    let answer = String::from_utf8_lossy(&answer).into_owned();
    let status = answer
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body = answer
        .split_once("\r\n\r\n")
        .map_or("", |(_, b)| b)
        .to_owned();
    (status, body)
}

fn post(path: &str, host: &str, token: Option<&str>) -> String {
    let auth = token.map_or(String::new(), |t| format!("Authorization: Bearer {t}\r\n"));
    format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\n{auth}Content-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_public_route_runs_itself_and_never_a_board_only_one() {
    let Some(s) = serve() else {
        return;
    };
    let here = format!("127.0.0.1:{}", s.port);
    // The routes as they are: the public one for anyone, the board's only with its token.
    assert_eq!(
        raw(s.port, &post("/plugins/gate/open/x", &here, None)).await,
        (200, "open x".into())
    );
    assert_eq!(
        raw(s.port, &post("/plugins/gate/secret", &here, None))
            .await
            .0,
        401
    );
    assert_eq!(
        raw(s.port, &post("/plugins/gate/secret", &here, Some(TOKEN))).await,
        (200, "secret".into())
    );
    // The reviewer's request: a public route's path, a Host naming the board-only route. The public route answers.
    let host = format!("127.0.0.1:{}/plugins/gate/secret#", s.port);
    assert_eq!(
        raw(s.port, &post("/plugins/gate/open/x", &host, None)).await,
        (200, "open x".into())
    );
    // Paths the server matches to the public wildcard and URL parsing makes the board-only route's: a 404.
    for path in [
        "/plugins/gate/files/../secret",
        "/plugins/gate/files/%2e%2e/secret",
        "/plugins/gate/files/%2E%2E/secret",
    ] {
        let (status, body) = raw(s.port, &post(path, &here, None)).await;
        assert_eq!(status, 404, "{path}");
        assert_ne!(body, "secret", "{path}");
    }
}

//! The `huntaway-rs` binary end to end: started on a free port over a data folder made from the TS demo board's
//! database (`fixtures/demo.sql`), with the TS test server's ids and token, then called over HTTP and over the
//! websocket as the TS clients call it. What it answers is compared with what the TS server answered on the same data
//! (`fixtures/ts-reads.jsonl`: `huntaway rpc`-style HTTP calls; `fixtures/ts-socket.jsonl`: a scripted websocket
//! session; `fixtures/ts-board-capture.jsonl`: the React UI's socket).

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message;

const DEMO: &str = include_str!("fixtures/demo.sql");
const READS: &str = include_str!("fixtures/ts-reads.jsonl");
const SOCKET: &str = include_str!("fixtures/ts-socket.jsonl");
const CAPTURE: &str = include_str!("fixtures/ts-board-capture.jsonl");
/// The TS test server's board token and host id, which the fixtures were captured with.
const TOKEN: &str = "156d0bd22874c9f84da2822e8afbeed2e77d6af3298c73f739dcb5afd5c97c84";
const HOST_ID: &str = "79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf";
/// How long a test waits for the server to be ready or to answer before it fails.
const PATIENCE: Duration = Duration::from_secs(20);

/// A running `huntaway-rs`, stopped when dropped.
struct Served {
    child: Child,
    url: String,
    dir: PathBuf,
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A data folder with the demo board and the TS server's identity, and a small built UI beside it.
fn data_folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("huntaway-rs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ui/assets")).unwrap();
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
    std::fs::write(dir.join("ui/assets/app.js"), "console.log(1)").unwrap();
    std::fs::write(dir.join("ui/assets/app.js.br"), "BROTLI").unwrap();
    // G6.3: the GPUI web build beside it, as a release has them.
    std::fs::create_dir_all(dir.join("web")).unwrap();
    std::fs::write(dir.join("web/index.html"), "<title>GPUI</title>").unwrap();
    std::fs::write(dir.join("web/huntaway_web.js"), "gpui()").unwrap();
    std::fs::write(dir.join("web/huntaway_web_bg.wasm"), "WASM").unwrap();
    std::fs::write(dir.join("web/huntaway_web_bg.wasm.br"), "BROTLI").unwrap();
    std::fs::write(dir.join("web/huntaway_web_bg.wasm.gz"), "GZIP").unwrap();
    dir
}

/// Starts the binary as scripts/test-server.sh does, and waits for its ready line.
fn serve(name: &str) -> Served {
    serve_in(data_folder(name))
}

/// [`serve`] over the data folder `dir`.
fn serve_in(dir: PathBuf) -> Served {
    serve_as(Command::new(env!("CARGO_BIN_EXE_huntaway-rs")), dir)
}

/// [`serve_in`] with the command that runs the binary.
fn serve_as(mut command: Command, dir: PathBuf) -> Served {
    let mut child = command
        .args([
            "serve",
            "--host",
            "127.0.0.1",
            "--port",
            "0",
            "--name",
            "test",
            "--no-discovery",
        ])
        .args(["--no-agents", "--open-token"])
        .arg("--data-dir")
        .arg(&dir)
        .arg("--ui-dir")
        .arg(dir.join("ui"))
        // A home of its own: no config folder of this machine's is read.
        .env("HOME", &dir)
        .env_remove("HUNTAWAY_TOKEN")
        // What runs it (an agent's own host, a release) is not this test's launcher: no build.json of another's.
        .env_remove("HUNTAWAY_EXE")
        .env_remove("HUNTAWAY_PORT")
        // It stops if this test process dies without stopping it (a failed assertion aborts it).
        .env("HUNTAWAY_SUPERVISOR_PID", std::process::id().to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("huntaway-rs starts");
    let stdout = child.stdout.take().unwrap();
    // What it says on stderr goes to the test's, without holding the test's own stderr open after it.
    let stderr = child.stderr.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            eprintln!("huntaway-rs: {line}");
        }
    });
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Some(ready) = line.strip_prefix("HUNTAWAY_READY ") {
                let _ = tx.send(ready.to_owned());
            }
        }
    });
    let ready: Value =
        serde_json::from_str(&rx.recv_timeout(PATIENCE).expect("the ready line")).unwrap();
    assert_eq!(
        ready["token"], TOKEN,
        "the ready line gives the data folder's token"
    );
    let port = ready["port"].as_u64().unwrap();
    Served {
        child,
        url: format!("http://127.0.0.1:{port}"),
        dir,
    }
}

fn request_line(id: &str, tag: &str, payload: &Value, token: Option<&str>) -> String {
    let headers = match token {
        Some(t) => serde_json::json!([["authorization", format!("Bearer {t}")]]),
        None => serde_json::json!([]),
    };
    format!(
        "{}\n",
        serde_json::json!({ "_tag": "Request", "id": id, "tag": tag, "payload": payload, "headers": headers })
    )
}

async fn post(
    client: &reqwest::Client,
    url: &str,
    body: String,
) -> (reqwest::StatusCode, String, String) {
    let response = client
        .post(format!("{url}/api/rpc"))
        .body(body)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let kind = response.headers()["content-type"]
        .to_str()
        .unwrap()
        .to_owned();
    (status, kind, response.text().await.unwrap())
}

/// Started with few open files allowed, as a login shell or systemd starts it, it raises the limit itself: clients that
/// hold connections open with no token don't keep the others out.
#[tokio::test(flavor = "multi_thread")]
async fn answers_with_more_connections_than_files_it_was_allowed() {
    let mut command = Command::new("sh");
    command
        .args(["-c", "ulimit -Sn 128 && exec \"$0\" \"$@\""])
        .arg(env!("CARGO_BIN_EXE_huntaway-rs"));
    let served = serve_as(command, data_folder("files"));
    let at = served.url.strip_prefix("http://").unwrap();
    let mut held = Vec::new();
    for _ in 0..300 {
        use tokio::io::AsyncWriteExt as _;
        let mut c = tokio::net::TcpStream::connect(at).await.unwrap();
        c.write_all(b"GET /api/health HTTP/1.1\r\nhost: x\r\nx-")
            .await
            .unwrap();
        held.push(c);
    }
    let health = huntaway_platform::http::client()
        .get(format!("{}/api/health", served.url))
        .timeout(PATIENCE)
        .send()
        .await
        .expect("it still answers");
    assert_eq!(health.status(), 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_rpc_over_http_as_the_ts_server() {
    let served = serve("http");
    let client = huntaway_platform::http::client();

    // Every read the TS server answered, byte for byte.
    for line in READS.lines() {
        let call: Value = serde_json::from_str(line).unwrap();
        let response: Value = serde_json::from_str(call["response"].as_str().unwrap()).unwrap();
        let body = request_line(
            response["requestId"].as_str().unwrap(),
            call["tag"].as_str().unwrap(),
            &call["payload"],
            Some(TOKEN),
        );
        let (status, kind, text) = post(&client, &served.url, body).await;
        assert_eq!(
            (status.as_u16(), kind.as_str()),
            (200, "application/x-ndjson")
        );
        assert_eq!(
            text.trim_end(),
            call["response"].as_str().unwrap().trim_end(),
            "{line}"
        );
    }

    // public.health needs no token; host.info does, and the token can come in the HTTP request's own header.
    let (_, _, text) = post(
        &client,
        &served.url,
        request_line("1", "public.health", &Value::Null, None),
    )
    .await;
    let health: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(health["exit"]["value"]["host_id"], HOST_ID);
    assert_eq!(health["exit"]["value"]["name"], "test");
    let (_, _, text) = post(
        &client,
        &served.url,
        request_line("2", "host.info", &Value::Null, None),
    )
    .await;
    assert_eq!(
        text,
        "{\"_tag\":\"Exit\",\"requestId\":\"2\",\"exit\":{\"_tag\":\"Failure\",\"cause\":[{\"_tag\":\"Fail\",\"error\":{\"_tag\":\"Unauthorized\"}}]}}\n"
    );
    let response = client
        .post(format!("{}/api/rpc/", served.url))
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(request_line("3", "host.info", &Value::Null, None))
        .send()
        .await
        .unwrap();
    let info: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
    assert_eq!(info["exit"]["value"]["host_id"], HOST_ID);
    assert_eq!(info["exit"]["value"]["agents"], false);
    // A token in both the HTTP header and the request's headers is joined, and refused.
    let response = client
        .post(format!("{}/api/rpc", served.url))
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(request_line("4", "host.info", &Value::Null, Some(TOKEN)))
        .send()
        .await
        .unwrap();
    assert!(response.text().await.unwrap().contains("Unauthorized"));

    // Several requests in one body, an unknown method among them: each answered, in order.
    let body = request_line("5", "public.health", &Value::Null, None)
        + &request_line("6", "nope.nothing", &Value::Null, None)
        + &request_line("7", "public.openToken", &Value::Null, None);
    let (_, _, text) = post(&client, &served.url, body).await;
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(
        lines[1]["exit"]["cause"][0]["defect"],
        "Unknown request tag: nope.nothing"
    );
    assert_eq!(lines[2]["exit"]["value"]["token"], TOKEN);

    // A stream over HTTP: board.watch's first chunk is hello and the snapshot, as the TS server's.
    let mut response = client
        .post(format!("{}/api/rpc", served.url))
        .body(request_line(
            "8",
            "board.watch",
            &serde_json::json!({}),
            Some(TOKEN),
        ))
        .send()
        .await
        .unwrap();
    let mut text = String::new();
    while !text.ends_with('\n') {
        let chunk = tokio::time::timeout(PATIENCE, response.chunk())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        text.push_str(std::str::from_utf8(&chunk).unwrap());
    }
    let chunk: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(chunk["_tag"], "Chunk");
    assert_eq!(chunk["values"][0]["type"], "hello");
    assert_eq!(chunk["values"][1].to_string(), ts_snapshot().to_string());
    drop(response);

    // A preview is asked for from here, through the host's SOCKS proxy unless it's on this machine.
    let own = format!("{}/api/health", served.url);
    for (tag, payload, value) in [
        (
            "host.updateSettings",
            serde_json::json!({ "patch": { "socks_proxy": "socks5://127.0.0.1:1" } }),
            None,
        ),
        (
            "board.previewStatus",
            serde_json::json!({ "url": own }),
            Some(r#"{"up":true,"status":200}"#),
        ),
        (
            "board.previewStatus",
            serde_json::json!({ "url": "http://preview.test/" }),
            Some(
                r#"{"up":false,"status":null,"error":"Transport error (GET http://preview.test/), through the SOCKS proxy socks5://127.0.0.1:1"}"#,
            ),
        ),
    ] {
        let body = request_line("9", tag, &payload, Some(TOKEN));
        let (_, _, text) = post(&client, &served.url, body).await;
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(answer["exit"]["_tag"], "Success", "{text}");
        if let Some(value) = value {
            assert_eq!(answer["exit"]["value"].to_string(), value);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn serves_the_http_edge_as_the_ts_server() {
    let served = serve("edge");
    let client = huntaway_platform::http::client();
    let get = |path: &str, headers: &[(&str, &str)]| {
        let mut r = client.get(format!("{}{path}", served.url));
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        r.send()
    };

    let health = get("/api/health", &[]).await.unwrap();
    assert_eq!(health.headers()["access-control-allow-origin"], "*");
    let text = health.text().await.unwrap();
    assert!(
        text.starts_with(&format!(
            "{{\"ok\":true,\"host_id\":\"{HOST_ID}\",\"name\":\"test\",\"version\":\"0.1.0\""
        )),
        "{text}"
    );

    let missing = get("/api/nope", &[]).await.unwrap();
    assert_eq!(missing.status().as_u16(), 404);
    assert_eq!(
        missing.text().await.unwrap(),
        r#"{"error":"no such API route: GET /api/nope"}"#
    );

    let preflight = client
        .request(reqwest::Method::OPTIONS, format!("{}/api/rpc", served.url))
        .header("origin", "http://example.com")
        .header("access-control-request-method", "POST")
        .header(
            "access-control-request-headers",
            "content-type, authorization",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(preflight.status().as_u16(), 204);
    assert_eq!(
        preflight.headers()["access-control-allow-methods"],
        "GET, HEAD, PUT, PATCH, POST, DELETE"
    );
    assert_eq!(
        preflight.headers()["access-control-allow-headers"],
        "content-type, authorization"
    );
    assert_eq!(preflight.headers()["access-control-max-age"], "86400");

    // G6.3: the GPUI build at `/` by default, the React app to a page whose `huntaway_ui` cookie asks for it, and each
    // build's files whichever the page asks for.
    let gpui = get("/settings", &[("accept", "text/html"), ("cookie", "a=1")])
        .await
        .unwrap();
    assert_eq!(gpui.headers()["vary"], "Cookie");
    // It talks to this host only, whatever its `?server=` says (routes.ts `webCsp`).
    let host = served
        .url
        .trim_start_matches("http://")
        .trim_end_matches('/');
    assert_eq!(
        gpui.headers()["content-security-policy"],
        format!("connect-src 'self' ws://{host} wss://{host}").as_str()
    );
    assert_eq!(gpui.text().await.unwrap(), "<title>GPUI</title>");
    let cookie = ("cookie", "a=1; huntaway_ui=react");
    let script = get("/huntaway_web.js", &[cookie]).await.unwrap();
    assert_eq!(script.text().await.unwrap(), "gpui()");
    // Its wasm goes compressed, as wasm: a browser compiles it as it comes only with this type.
    for (accepts, encoding, body) in [
        ("gzip, deflate, br", Some("br"), "BROTLI"),
        ("gzip, deflate", Some("gzip"), "GZIP"),
        ("identity", None, "WASM"),
    ] {
        let wasm = get("/huntaway_web_bg.wasm", &[("accept-encoding", accepts)])
            .await
            .unwrap();
        let sent = wasm.headers().get("content-encoding");
        assert_eq!(sent.map(|v| v.to_str().unwrap()), encoding);
        assert_eq!(wasm.headers()["content-type"], "application/wasm");
        assert_eq!(wasm.text().await.unwrap(), body);
    }
    let react_asset = get("/assets/app.js", &[]).await.unwrap();
    assert_eq!(react_asset.text().await.unwrap(), "console.log(1)");

    // The UI: the single-page fallback only for a browser and a path without an extension; assets immutable and
    // precompressed; nothing outside the folder.
    let page = get("/settings", &[("accept", "text/html"), cookie])
        .await
        .unwrap();
    assert_eq!(page.status().as_u16(), 200);
    assert_eq!(page.headers()["cache-control"], "no-cache");
    assert!(page.headers().get("content-security-policy").is_none());
    assert!(
        page.text()
            .await
            .unwrap()
            .contains("<title>Huntaway</title>")
    );
    let not_html = get("/settings", &[]).await.unwrap();
    assert_eq!(not_html.status().as_u16(), 404);
    assert_eq!(
        not_html.text().await.unwrap(),
        "RouteNotFound (GET /settings)"
    );
    let asset = get("/assets/app.js", &[("accept-encoding", "gzip, br")])
        .await
        .unwrap();
    assert_eq!(asset.headers()["content-encoding"], "br");
    assert_eq!(
        asset.headers()["content-type"],
        "text/javascript; charset=utf-8"
    );
    assert_eq!(
        asset.headers()["cache-control"],
        "public, max-age=31536000, immutable"
    );
    assert_eq!(asset.headers()["vary"], "Accept-Encoding, Cookie");
    let etag = asset.headers()["etag"].to_str().unwrap().to_owned();
    assert_eq!(asset.text().await.unwrap(), "BROTLI");
    let again = get(
        "/assets/app.js",
        &[("accept-encoding", "br"), ("if-none-match", &etag)],
    )
    .await
    .unwrap();
    assert_eq!(again.status().as_u16(), 304);
    let plain = get("/assets/app.js", &[]).await.unwrap();
    assert!(plain.headers().get("content-encoding").is_none());
    assert_eq!(plain.text().await.unwrap(), "console.log(1)");
    let escape = get("/../board.db", &[]).await.unwrap();
    assert_eq!(escape.status().as_u16(), 404);
    let escape = get("/%2e%2e/board.db", &[]).await.unwrap();
    assert_eq!(escape.status().as_u16(), 404);

    // The MCP servers (huntaway-mcp's routes, beside the RPC's): a run's own secret only, and a run whose launch
    // recorded its servers' settings.
    let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let mcp = |method: reqwest::Method, secret: &str| {
        client
            .request(method, format!("{}/api/mcp/r1/huntaway", served.url))
            .header("authorization", format!("Bearer {secret}"))
            .body(ping)
            .send()
    };
    let refused = mcp(reqwest::Method::POST, TOKEN).await.unwrap();
    assert_eq!(refused.status().as_u16(), 401);
    assert_eq!(refused.headers()["access-control-allow-origin"], "*");
    let secret = huntaway_store::datadir::identity::run_secret(TOKEN, "r1");
    let unknown = mcp(reqwest::Method::POST, &secret).await.unwrap();
    assert_eq!(unknown.status().as_u16(), 404);
    assert_eq!(unknown.text().await.unwrap(), r#"{"error":"unknown run"}"#);
    std::fs::create_dir_all(served.dir.join("runs/r1")).unwrap();
    std::fs::write(
        served.dir.join("runs/r1/mcp-run.json"),
        r#"{"cwd":"/tmp","github_account":null,"review":false,"in_process":false,"desktop":false}"#,
    )
    .unwrap();
    let pong = mcp(reqwest::Method::POST, &secret).await.unwrap();
    assert_eq!(pong.status().as_u16(), 200);
    assert_eq!(
        pong.text().await.unwrap(),
        r#"{"jsonrpc":"2.0","id":1,"result":{}}"#
    );
    let put = mcp(reqwest::Method::PUT, &secret).await.unwrap();
    assert_eq!(
        (put.status().as_u16(), put.text().await.unwrap()),
        (
            404,
            r#"{"error":"no such API route: PUT /api/mcp/r1/huntaway"}"#.to_owned()
        )
    );

    // A body over 16 MiB is refused.
    let big = client
        .post(format!("{}/api/rpc", served.url))
        .body(vec![b' '; 17 * 1024 * 1024])
        .send()
        .await
        .unwrap();
    assert_eq!(big.status().as_u16(), 413);
}

/// The snapshot the TS server sent the React UI.
fn ts_snapshot() -> Value {
    let frame = CAPTURE
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|l| l["kind"] == "s2c")
        .map(|l| serde_json::from_str::<Value>(l["data"].as_str().unwrap()).unwrap())
        .find(|m| m["values"][1]["type"] == "snapshot")
        .expect("a snapshot in the capture");
    frame["values"][1].clone()
}

/// What can differ between two servers on the same data: their boot, the commit they run, the fiber an interrupt
/// names, and the JSON parser's wording.
fn normalize(frame: &str) -> String {
    let mut v: Value = match serde_json::from_str(frame) {
        Ok(v) => v,
        Err(_) => return frame.to_owned(),
    };
    fn walk(v: &mut Value) {
        match v {
            Value::Object(map) => {
                for (k, x) in map.iter_mut() {
                    match k.as_str() {
                        "boot" | "commit" => *x = Value::from("…"),
                        "fiberId" => *x = Value::from(0),
                        _ => walk(x),
                    }
                }
                if map.get("name").and_then(Value::as_str) == Some("SyntaxError") {
                    map.insert("message".into(), Value::from("…"));
                }
            }
            Value::Array(xs) => xs.iter_mut().for_each(walk),
            _ => {}
        }
    }
    walk(&mut v);
    v.to_string()
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The next text frame.
async fn recv(socket: &mut Socket) -> String {
    let message = tokio::time::timeout(PATIENCE, socket.next())
        .await
        .expect("an answer")
        .unwrap()
        .unwrap();
    match message {
        Message::Text(t) => t.to_string(),
        other => panic!("not a text frame: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_the_websocket_session_the_ts_server_did() {
    let served = serve("socket");
    let url = format!("{}/api/rpc", served.url.replace("http", "ws"));
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    // Each step's lines, then as many frames as the TS server sent; where it sent none, a ping's pong must be the next
    // frame.
    for line in SOCKET.lines() {
        let step: Value = serde_json::from_str(line).unwrap();
        let name = step["step"].as_str().unwrap();
        for line in step["sent"].as_array().unwrap() {
            socket
                .send(Message::Text(
                    format!("{}\n", line.as_str().unwrap()).into(),
                ))
                .await
                .unwrap();
        }
        let expected = step["got"].as_array().unwrap();
        if expected.is_empty() {
            socket
                .send(Message::Text("{\"_tag\":\"Ping\"}\n".into()))
                .await
                .unwrap();
            assert_eq!(
                recv(&mut socket).await,
                "{\"_tag\":\"Pong\"}\n",
                "{name}: nothing before the pong"
            );
            continue;
        }
        for want in expected {
            let got = recv(&mut socket).await;
            assert!(got.ends_with('\n'), "{name}: a frame is one line");
            assert_eq!(normalize(&got), normalize(want.as_str().unwrap()), "{name}");
        }
    }

    // Resuming from this boot's number replays the events after it (none here) instead of a snapshot.
    let watch = |id: i64, payload: Value| {
        let line = serde_json::json!({ "_tag": "Request", "id": id, "tag": "board.watch", "payload": payload,
            "headers": [["authorization", format!("Bearer {TOKEN}")]] });
        Message::Text(format!("{line}\n").into())
    };
    socket.send(watch(20, serde_json::json!({}))).await.unwrap();
    let first: Value = serde_json::from_str(&recv(&mut socket).await).unwrap();
    let hello = first["values"][0].clone();
    assert_eq!(
        (hello["type"].as_str(), first["values"][1]["type"].as_str()),
        (Some("hello"), Some("snapshot"))
    );
    let since = serde_json::json!({ "since": { "boot": hello["boot"], "seq": hello["seq"] } });
    socket.send(watch(21, since)).await.unwrap();
    let resumed: Value = serde_json::from_str(&recv(&mut socket).await).unwrap();
    assert_eq!(resumed["requestId"], 21);
    assert_eq!(resumed["values"], serde_json::json!([hello]));
}

/// A request whose payload nests `levels` objects (`{"a":{"a":…1…}}`), with no token.
fn deep_request(id: &str, levels: usize) -> String {
    format!(
        "{{\"_tag\":\"Request\",\"id\":\"{id}\",\"tag\":\"host.info\",\"payload\":{}1{},\"headers\":[]}}\n",
        r#"{"a":"#.repeat(levels),
        "}".repeat(levels)
    )
}

/// The answer to a request nested past serde_json's 128 levels: the `Defect` a line that doesn't read gets (what
/// huntaway-rs answered before its lenient read, 688d36f7). The TypeScript host reads it (JSON.parse has no such limit)
/// and fails the request on its payload ("Expected null"); here it is never read deep enough for the recursive code
/// that handles a request to overflow a worker's stack, which aborted the whole host in a debug build.
#[track_caller]
fn refused_as_too_deep(answer: &str) {
    let answer: Value = serde_json::from_str(answer.trim_end()).unwrap();
    assert_eq!(answer["_tag"], "Defect", "{answer}");
    assert_eq!(answer["defect"]["name"], "NdjsonDecodeError", "{answer}");
    assert_eq!(answer["defect"]["cause"]["name"], "SyntaxError", "{answer}");
    let reason = answer["defect"]["cause"]["message"].as_str().unwrap();
    assert!(reason.starts_with("recursion limit exceeded"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_nested_too_deep_is_a_defect_and_the_host_goes_on() {
    let mut served = serve("deep");
    let client = huntaway_platform::http::client();
    let info = |id: &str| request_line(id, "host.info", &Value::Null, Some(TOKEN));
    for levels in [850, 1024] {
        let (status, _, text) = post(&client, &served.url, deep_request("1", levels)).await;
        assert_eq!(status.as_u16(), 200);
        refused_as_too_deep(&text);
        let (_, _, text) = post(&client, &served.url, info("2")).await;
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(answer["exit"]["_tag"], "Success", "{answer}");
    }

    // Over the websocket too, and the socket goes on.
    let url = format!("{}/api/rpc", served.url.replace("http", "ws"));
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    for levels in [850, 1024] {
        socket
            .send(Message::Text(deep_request("3", levels).into()))
            .await
            .unwrap();
        refused_as_too_deep(&recv(&mut socket).await);
        socket.send(Message::Text(info("4").into())).await.unwrap();
        let answer: Value = serde_json::from_str(&recv(&mut socket).await).unwrap();
        assert_eq!(
            (
                answer["requestId"].as_str(),
                answer["exit"]["_tag"].as_str()
            ),
            (Some("4"), Some("Success")),
            "{answer}"
        );
    }
    assert!(
        served.child.try_wait().unwrap().is_none(),
        "the host exited"
    );
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

fn repository(dir: &std::path::Path) {
    git(dir, &["init", "-q"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
}

/// The server reads what git says of its projects' folders again as they change outside the board (`gitSweeper`): every
/// project's as it starts (then every 5 minutes), and every 3 s those that want worktrees and weren't ready for them.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_becomes_a_repository_is_seen_and_its_tasks_get_worktrees() {
    let dir = data_folder("git-sweep");
    // The demo project wants no worktrees, so only the sweep of every project looks at its folder: a repository since
    // the server last ran.
    let demo = dir.join("demo");
    std::fs::create_dir_all(&demo).unwrap();
    repository(&demo);
    let db = rusqlite::Connection::open(dir.join("board.db")).unwrap();
    db.execute(
        "UPDATE projects SET repo_path = ?1, use_worktrees = 0, is_git = 0, has_commits = 0 WHERE key = 'DEMO'",
        [demo.to_str().unwrap()],
    )
    .unwrap();
    let (demo_id, profile): (String, String) = db
        .query_row(
            "SELECT id, profile_id FROM projects WHERE key = 'DEMO'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    drop(db);
    let served = serve_in(dir);
    let client = huntaway_platform::http::client();
    let call = async |tag: &str, payload: Value| -> Value {
        let body = request_line("1", tag, &payload, Some(TOKEN));
        let (_, _, text) = post(&client, &served.url, body).await;
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(answer["exit"]["_tag"], "Success", "{tag}: {text}");
        answer["exit"]["value"].clone()
    };

    let mut watch = client
        .post(format!("{}/api/rpc", served.url))
        .body(request_line(
            "watch",
            "board.watch",
            &serde_json::json!({}),
            Some(TOKEN),
        ))
        .send()
        .await
        .unwrap();
    let mut text = String::new();
    // Until the board's snapshot or an event of it has the project with a repository's facts.
    let mut ready = async |id: &str| {
        let has = |v: &Value| v["id"] == id && v["is_git"] == true && v["has_commits"] == true;
        loop {
            while let Some(end) = text.find('\n') {
                let line: String = text.drain(..=end).collect();
                let chunk: Value = serde_json::from_str(&line).unwrap();
                let seen = chunk["values"].as_array().unwrap().iter().any(|v| {
                    has(&v["project"])
                        || v["projects"]
                            .as_array()
                            .is_some_and(|all| all.iter().any(has))
                });
                if seen {
                    return;
                }
            }
            let chunk = tokio::time::timeout(PATIENCE, watch.chunk())
                .await
                .unwrap_or_else(|_| panic!("{id} never had its repository's facts"));
            text.push_str(std::str::from_utf8(&chunk.unwrap().unwrap()).unwrap());
        }
    };
    ready(&demo_id).await;

    let folder = served.dir.join("later");
    std::fs::create_dir_all(&folder).unwrap();
    let project = call(
        "projects.create",
        serde_json::json!({ "project": { "profile_id": profile, "name": "Later", "repo_path": folder } }),
    )
    .await;
    assert_eq!(
        (&project["is_git"], &project["has_commits"]),
        (&Value::Bool(false), &Value::Bool(false))
    );
    repository(&folder);
    ready(project["id"].as_str().unwrap()).await;
    let task = call(
        "tasks.create",
        serde_json::json!({ "task": { "project_id": project["id"], "title": "Build it" } }),
    )
    .await;
    assert_eq!(task["use_worktree"], true);
}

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

#[tokio::test]
async fn an_answer_is_read_as_json_parse_reads_it_and_one_that_cant_be_fails_its_question() {
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (their_read, mut their_write) = tokio::io::split(theirs);
    let (our_read, our_write) = tokio::io::split(ours);
    let peer = Peer::over(BufReader::new(our_read), our_write, Arc::new(Echo));
    let mut lines = BufReader::new(their_read).lines();
    let deep = format!(
        "{{\"id\":2,\"ok\":{}{}}}\n",
        "[".repeat(2000),
        "]".repeat(2000)
    );
    let cases: [(&[u8], Result<Value, &str>); 4] = [
        (
            b"{\"id\":0,\"ok\":\"cut \\ud83d\"}\n",
            Ok(json!("cut \u{fffd}")),
        ),
        (
            b"{\"id\":1,\"ok\":\"cut \xff\"}\n",
            Ok(json!("cut \u{fffd}")),
        ),
        (deep.as_bytes(), Err("can't be read")),
        (b"{\"id\":3,\"err\":\"no reason\"}\n", Err("can't be read")),
    ];
    for (answer, want) in cases {
        let asking = tokio::spawn({
            let peer = peer.clone();
            async move { peer.ask("page", json!({})).await }
        });
        lines.next_line().await.unwrap().unwrap();
        their_write.write_all(answer).await.unwrap();
        // A question has no time limit of its own: this one's is the test's.
        let got = tokio::time::timeout(std::time::Duration::from_secs(20), asking)
            .await
            .expect("an answer")
            .unwrap();
        match want {
            Ok(v) => assert_eq!(got, Ok(v)),
            Err(part) => {
                let why = got.unwrap_err().message;
                assert!(why.contains(part), "{why}");
            }
        }
    }
}

struct NoLinks;

impl BoardLinks for NoLinks {
    fn board_url(&self) -> String {
        "http://127.0.0.1:1".into()
    }

    fn send_to_task(&self, _: String, _: String) -> BoxFuture<'static, Result<(), Failure>> {
        Box::pin(async { Err(Failure::new("unavailable", "no agents here")) })
    }
}

/// A plugin host in a few lines of shell: it counts its starts in `<dir>/starts`, ends at once for the first `fails` of
/// them, says it runs `notes`, ends without an answer when `quit` is called, and answers any other call with how many
/// times it has been started.
const FAKE_HOST: &str = r#"#!/bin/sh
dir=$(dirname "$2")
echo x >> "$dir/starts"
n=$(grep -c x "$dir/starts")
[ "$n" -le "$3" ] && exit 1
while read -r line; do
  id=${line#*\"id\":}
  id=${id%%,*}
  case $line in
    *'"method":"start"'*) printf '{"id":%s,"ok":%s}\n' "$id" "$(cat "$dir/plugins.json")" ;;
    *'"method":"quit"'*) exit 3 ;;
    *) printf '{"id":%s,"ok":%s}\n' "$id" "$n" ;;
  esac
done
"#;

struct FakeHost {
    dir: tempfile::TempDir,
    servers: Arc<McpServers>,
    plugins: Arc<Plugins>,
}

impl FakeHost {
    async fn new(fails: usize) -> FakeHost {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        std::fs::create_dir_all(app.join("node_modules/effect")).unwrap();
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::write(app.join("src/main.ts"), "").unwrap();
        std::fs::write(
            app.join("src/plugins.json"),
            json!([{
                "info": {
                    "id": "notes", "name": "Notes", "version": "0.1.0", "description": "", "nav": null,
                    "settings": null, "task": false, "mcp": { "tools": ["add"] }, "error": null,
                },
                "pages": false,
                "mcp": {
                    "tools": [{ "name": "add", "description": "", "inputSchema": { "type": "object" }, "annotations": {} }],
                    "offers": [], "pre_approved": true, "max_request_bytes": 1024,
                },
                "calls": { "starts": "read", "quit": "read" },
            }])
            .to_string(),
        )
        .unwrap();
        let node = dir.path().join("node");
        huntaway_platform::proc::write_executable(&node, FAKE_HOST).unwrap();
        let events = Arc::new(huntaway_platform::events::Events::new());
        let services = Arc::new(Services {
            db: Arc::new(Db::memory(events.clone())),
            events,
            links: Arc::new(NoLinks),
        });
        let servers = Arc::new(McpServers::new("test"));
        let command = HostCommand {
            node,
            program: app.join("src/main.ts"),
            args: vec![fails.to_string()],
            cwd: dir.path().to_path_buf(),
        };
        let facts = HostFacts {
            root: dir.path().to_path_buf(),
            host_id: "h".into(),
            host_name: "H".into(),
        };
        let plugins = Plugins::start(&command, &facts, services, &servers).await;
        FakeHost {
            dir,
            servers,
            plugins,
        }
    }

    async fn call(&self, method: &str) -> Result<Value, Fail> {
        self.plugins
            .call("notes", method, Value::Null, &Session::board())
            .await
    }

    /// Calls `quit`, which the host ends without answering, and waits for the next one, the `nth`: how long that took.
    async fn quit(&self, nth: u64) -> std::time::Duration {
        let since = tokio::time::Instant::now();
        unavailable(self.call("quit").await);
        // Until the next one is up, a call fails at once.
        unavailable(self.call("starts").await);
        self.started(nth).await;
        assert_eq!(self.call("starts").await, Ok(json!(nth)));
        since.elapsed()
    }

    /// Waits until the `nth` plugin host is up. The test's clock is paused, so its limit is a thread's.
    async fn started(&self, nth: u64) {
        let (late, limit) = tokio::sync::oneshot::channel::<()>();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(30));
            drop(late);
        });
        tokio::select! {
            () = self.plugins.line().unwrap().started(nth) => {}
            _ = limit => panic!("plugin host {nth} didn't start"),
        }
    }

    fn starts(&self) -> usize {
        std::fs::read_to_string(self.dir.path().join("app/src/starts"))
            .unwrap()
            .lines()
            .count()
    }
}

fn unavailable(r: Result<Value, Fail>) {
    match r {
        Err(Fail::Error(RpcError::PluginFailed {
            reason: PluginFailedReason::Unavailable,
            message,
            ..
        })) => assert!(message.starts_with("the plugin host stopped"), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_plugin_host_that_stops_fails_what_it_was_asked_and_is_started_again() {
    let h = FakeHost::new(0).await;
    assert_eq!(h.call("starts").await, Ok(json!(1)));
    // Each time it stops soon after, it waits twice as long.
    let mut waits = vec![];
    for nth in 2..6 {
        waits.push(h.quit(nth).await.as_secs());
    }
    for (waited, least) in waits.iter().zip([1, 2, 4, 8]) {
        // At most a second of that is its ending's.
        assert!((least..least + 2).contains(waited), "{waits:?}");
    }
    // One that ran well is started again at once.
    tokio::time::advance(std::time::Duration::from_secs(61)).await;
    assert!(h.quit(6).await.as_secs() < 3);
    assert_eq!(h.starts(), 6);
    assert_eq!(h.plugins.list().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_plugin_host_that_keeps_dying_is_tried_less_and_less_often_until_it_starts() {
    let since = tokio::time::Instant::now();
    let h = FakeHost::new(5).await;
    assert!(h.plugins.list().is_empty());
    h.started(1).await;
    // After 1, 2, 4, 8 and 16 seconds.
    assert!((31..34).contains(&since.elapsed().as_secs()));
    assert_eq!(h.starts(), 6);
    assert_eq!(h.call("starts").await, Ok(json!(6)));
    // Its plugins are there as if it had started the first time, their servers too.
    assert_eq!(h.plugins.list()[0].id, "notes");
    assert_eq!(h.servers.defined().await[0].name, "notes");
}

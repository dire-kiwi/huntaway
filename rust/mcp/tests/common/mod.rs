//! What the MCP tests share (packages/testing's `TestMcp`, `TestTools`, `fakeAgent`): the MCP area on a database in
//! memory and a temp data folder, with the test tools on the board's server, standing in for the board's own:
//! `test_echo` reads (it may run again, and reviewers and plan mode may call it), `test_touch` changes something
//! (counted), `test_block` records its key and then blocks until the test lets it go, `wait` blocks the same way (it
//! is the name the dispatcher treats specially, and it may run again), and `submit_test_review` is offered to
//! reviewers only. A "restart" ([`TestMcp::restart`]) stops the dispatcher's calls and builds it again over the same
//! board.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use huntaway_mcp::calls::{CallInput, Parts, ToolCalls};
use huntaway_mcp::hooks::{McpHooks, NoHooks, NoRules, Rules};
use huntaway_mcp::params::Node;
use huntaway_mcp::servers::{McpServers, RegisteredTool, ToolDef};
use huntaway_mcp::tool::{ToolError, ToolResult};
use huntaway_mcp::transport::control::McpControl;
use huntaway_mcp::{Run, builtin};
use huntaway_platform::db::Db;
use huntaway_platform::events::Events as Bus;
use huntaway_prompts::tools::ToolMeta;
use huntaway_runs::dir::RunDir;
use huntaway_runs::repo::RunRepo;
use huntaway_runs::{NewRun, RunKind, RunPhase};
use serde_json::{Value, json};
use tokio::sync::watch;

pub const AT: &str = "2026-11-12T00:00:00.000Z";
pub const HOST_NAME: &str = "TestHost";

/// A test tool's gate: whether a call with its key is waiting, and whether it may go.
type Gate = (watch::Sender<bool>, watch::Sender<bool>);

/// The test tools' gates and what they did. Outlives a dispatcher (a "restart" builds a new one over the same).
#[derive(Default)]
pub struct TestTools {
    touched: Mutex<Vec<String>>,
    gates: Mutex<HashMap<String, Gate>>,
}

impl TestTools {
    fn gate(&self, key: &str) -> Gate {
        let mut all = self.gates.lock().unwrap();
        all.entry(key.to_owned())
            .or_insert_with(|| (watch::channel(false).0, watch::channel(false).0))
            .clone()
    }

    /// What `test_touch` (its labels) and `test_block` (`block:<key>`) recorded, in order.
    pub fn touched(&self) -> Vec<String> {
        self.touched.lock().unwrap().clone()
    }

    /// Done once a `test_block` or `wait` call with this key is waiting.
    pub async fn blocked(&self, key: &str) {
        let mut started = self.gate(key).0.subscribe();
        started.wait_for(|s| *s).await.unwrap();
    }

    /// Lets the `test_block` and `wait` calls with this key go.
    pub fn release(&self, key: &str) {
        self.gate(key).1.send_replace(true);
    }

    fn record(&self, label: &str) -> usize {
        let mut t = self.touched.lock().unwrap();
        t.push(label.to_owned());
        t.len()
    }

    async fn hold(&self, key: &str) {
        let (started, go) = self.gate(key);
        started.send_replace(true);
        let mut go = go.subscribe();
        go.wait_for(|g| *g).await.unwrap();
    }
}

fn meta(
    rerunnable: bool,
    for_reviewers: bool,
    reviewers_only: bool,
    for_planning: bool,
) -> ToolMeta {
    ToolMeta {
        rerunnable,
        for_reviewers,
        reviewers_only,
        learning_only: false,
        for_planning,
        approval_kind: None,
        read_only: false,
    }
}

fn string() -> Value {
    json!({"type": "string", "expected": "string"})
}

/// A struct's schema, as `scripts/fixtures.mjs` writes one: `(name, optional, schema)`.
fn object(props: &[(&str, bool, Value)]) -> Node {
    let props: Vec<Value> = props
        .iter()
        .map(|(name, optional, schema)| json!({"name": name, "optional": optional, "schema": schema}))
        .collect();
    serde_json::from_value(json!({"type": "object", "expected": "object", "props": props})).unwrap()
}

fn listed(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": required, "additionalProperties": false},
    })
}

/// The test tools, over `tools`.
pub fn test_tools(tools: Arc<TestTools>) -> Vec<RegisteredTool> {
    let keyed = || object(&[("key", false, string())]);
    let key_listing = || json!({"key": {"type": "string"}});
    let echo = ToolDef::new(
        listed(
            "test_echo",
            "Say text back, with who called.",
            json!({"text": {"type": "string"}, "n": {"type": "number"}}),
            &["text"],
        ),
        meta(true, true, false, true),
        Some(object(&[
            ("text", false, string()),
            (
                "n",
                true,
                json!({"type": "number", "expected": "number", "checks": [{"id": "isFinite", "expected": "a finite number"}]}),
            ),
        ])),
    );
    let touch = ToolDef::new(
        listed(
            "test_touch",
            "Record a label.",
            json!({"label": {"type": "string"}}),
            &["label"],
        ),
        meta(false, false, false, false),
        Some(object(&[("label", false, string())])),
    );
    let block = ToolDef::new(
        listed(
            "test_block",
            "Record the key, then wait until the test lets it go.",
            key_listing(),
            &["key"],
        ),
        meta(false, false, false, false),
        Some(keyed()),
    );
    let wait = ToolDef::new(
        listed(
            "wait",
            "Wait until the test lets it go.",
            key_listing(),
            &["key"],
        ),
        meta(true, true, false, true),
        Some(keyed()),
    );
    let review = ToolDef::new(
        listed("submit_test_review", "Report.", json!({}), &[]),
        meta(false, true, true, false),
        Some(object(&[])),
    );
    let (t1, t2, t3) = (tools.clone(), tools.clone(), tools.clone());
    vec![
        RegisteredTool::new(echo, |args, caller| async move {
            let text = args["text"].as_str().unwrap_or("").to_owned();
            if text == "die" {
                return Err(ToolError::defect("Error: the test tool died"));
            }
            let task = caller
                .task
                .as_ref()
                .map(|t| t.id.clone())
                .unwrap_or_default();
            Ok(
                json!({"text": text, "task": task, "profile": caller.profile.name, "mode": caller.mode}),
            )
        }),
        RegisteredTool::new(touch, move |args, _caller| {
            let tools = t1.clone();
            async move { Ok(json!({"count": tools.record(args["label"].as_str().unwrap_or(""))})) }
        }),
        RegisteredTool::new(block, move |args, _caller| {
            let tools = t2.clone();
            async move {
                let key = args["key"].as_str().unwrap_or("").to_owned();
                tools.record(&format!("block:{key}"));
                tools.hold(&key).await;
                Ok(json!({"key": key}))
            }
        }),
        RegisteredTool::new(wait, move |args, _caller| {
            let tools = t3.clone();
            async move {
                let key = args["key"].as_str().unwrap_or("").to_owned();
                tools.hold(&key).await;
                Ok(json!({"key": key}))
            }
        }),
        RegisteredTool::new(review, |_args, _caller| async { Ok(json!({"ok": true})) }),
    ]
}

pub struct TestMcp {
    pub tmp: tempfile::TempDir,
    pub db: Arc<Db>,
    pub dirs: Arc<RunDir>,
    pub runs: RunRepo,
    pub servers: Arc<McpServers>,
    pub tools: Arc<TestTools>,
    pub parts: Parts,
    pub calls: Arc<ToolCalls>,
    pub control: McpControl,
}

impl TestMcp {
    pub fn new() -> TestMcp {
        TestMcp::with(Arc::new(NoHooks), Arc::new(NoRules))
    }

    pub fn with(hooks: Arc<dyn McpHooks>, rules: Arc<dyn Rules>) -> TestMcp {
        let tmp = tempfile::tempdir().unwrap();
        let db = Arc::new(Db::memory(Arc::new(Bus::new())));
        let dirs = Arc::new(RunDir::with_boot(
            tmp.path().join("runs"),
            Some("boot".into()),
            "0.1.0",
        ));
        let servers = Arc::new(McpServers::new("0.1.0"));
        let tools = Arc::new(TestTools::default());
        builtin::register(&servers, db.clone());
        servers.add("huntaway", test_tools(tools.clone()));
        let parts = Parts {
            db: db.clone(),
            dirs: dirs.clone(),
            servers: servers.clone(),
            hooks,
            rules,
            host_id: "host-id".into(),
            host_name: HOST_NAME.into(),
        };
        let calls = Arc::new(ToolCalls::new(parts.clone()));
        TestMcp {
            control: McpControl::new(calls.clone()),
            runs: RunRepo::new(db.clone()),
            tmp,
            db,
            dirs,
            servers,
            tools,
            parts,
            calls,
        }
    }

    /// The server stops (its calls cut short where they are) and starts again over the same board.
    pub fn restart(&mut self) {
        self.calls.shutdown();
        self.calls = Arc::new(ToolCalls::new(self.parts.clone()));
        self.control = McpControl::new(self.calls.clone());
    }

    pub fn exec(&self, sql: &str, params: &[&dyn rusqlite::ToSql]) {
        self.db
            .tx(|tx| -> rusqlite::Result<()> {
                tx.execute(sql, params)?;
                Ok(())
            })
            .unwrap();
    }

    pub fn try_exec(&self, sql: &str) -> rusqlite::Result<()> {
        self.db.tx(|tx| -> rusqlite::Result<()> {
            tx.execute_batch(sql)?;
            Ok(())
        })
    }

    /// A call's row: (status, result, error, task_id).
    pub fn call_row(&self, id: &str) -> Option<(String, Option<String>, Option<String>, String)> {
        self.db
            .read(|c| -> rusqlite::Result<_> {
                use rusqlite::OptionalExtension;
                c.query_row(
                    "SELECT status, result, error, task_id FROM mcp_calls WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
            })
            .unwrap()
    }

    /// A running run of a new task (in no project) of profile "p": a `running` row and a folder taking input.
    pub fn fake_agent(&self) -> Run {
        let task = uuid::Uuid::new_v4().to_string();
        self.exec(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ?1)",
            &[&AT],
        );
        self.exec(
            "INSERT INTO tasks (id, profile_id, title, status, running, last_activity_at, created_at, updated_at)
             VALUES (?1, 'p', 'A task', 'in_progress', 1, ?2, ?2, ?2)",
            &[&task, &AT],
        );
        let run = self
            .runs
            .insert(&NewRun {
                id: uuid::Uuid::new_v4().to_string(),
                task_id: task,
                kind: RunKind::Prompt,
                hops: 0,
                created_at: AT.into(),
            })
            .unwrap();
        self.runs.set_phase(&run.id, RunPhase::Running).unwrap();
        let folder = self.dirs.folder(&run.id);
        folder.make().unwrap();
        folder.create_input().unwrap();
        self.runs.get(&run.id).unwrap().unwrap()
    }

    pub async fn call(&self, run: &Run, id: &str, tool: &str, args: Value) -> ToolResult {
        self.calls
            .call(CallInput {
                call_id: id.into(),
                run: run.id.clone(),
                server: "huntaway".into(),
                tool: tool.into(),
                args,
                answer: None,
            })
            .await
    }
}

/// The board token the tests' runs' secrets are made from.
pub const TOKEN: &str = "board-token";

/// The MCP routes on a real HTTP server on a free port of 127.0.0.1: its base URL.
pub async fn serve(calls: Arc<ToolCalls>) -> String {
    let router =
        huntaway_mcp::transport::http::router(Arc::new(huntaway_mcp::transport::http::Http {
            calls,
            token: TOKEN.into(),
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, router).await });
    format!("http://127.0.0.1:{port}")
}

/// A running run with its servers' settings (as its launch writes them), and its secret.
pub fn running(
    t: &TestMcp,
    settings: huntaway_store::datadir::run::McpRunSettings,
) -> (Run, String) {
    let run = t.fake_agent();
    t.dirs.folder(&run.id).write_mcp_run(&settings).unwrap();
    let secret = huntaway_store::datadir::identity::run_secret(TOKEN, &run.id);
    (run, secret)
}

pub fn settings() -> huntaway_store::datadir::run::McpRunSettings {
    huntaway_store::datadir::run::McpRunSettings {
        cwd: "/tmp".into(),
        ..Default::default()
    }
}

/// A server-sent event as a test reads it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Event {
    pub id: Option<String>,
    pub event: Option<String>,
    pub retry: Option<String>,
    pub data: String,
}

impl Event {
    pub fn message(&self) -> Value {
        serde_json::from_str(&self.data).unwrap()
    }
}

/// Server-sent events off a response, one at a time; dropping the receiver's task drops the connection.
pub struct Events {
    pub rx: tokio::sync::mpsc::UnboundedReceiver<Event>,
    reading: tokio::task::JoinHandle<()>,
}

impl Events {
    pub fn of(response: reqwest::Response) -> Events {
        use futures_util::StreamExt;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let reading = tokio::spawn(async move {
            let mut stream = response.bytes_stream();
            let mut buffer = String::new();
            let mut event: Option<Event> = None;
            while let Some(Ok(chunk)) = stream.next().await {
                buffer.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(at) = buffer.find('\n') {
                    let line: String = buffer.drain(..=at).collect();
                    let line = line.trim_end_matches('\n');
                    if line.is_empty() {
                        if let Some(e) = event.take() {
                            let _ = tx.send(e);
                        }
                        continue;
                    }
                    if line.starts_with(':') {
                        continue;
                    }
                    let (key, value) = match line.find(':') {
                        Some(i) => (
                            &line[..i],
                            line[i + 1..].strip_prefix(' ').unwrap_or(&line[i + 1..]),
                        ),
                        None => (line, ""),
                    };
                    let e = event.get_or_insert_with(Event::default);
                    match key {
                        "data" => e.data.push_str(value),
                        "id" => e.id = Some(value.into()),
                        "event" => e.event = Some(value.into()),
                        "retry" => e.retry = Some(value.into()),
                        _ => {}
                    }
                }
            }
        });
        Events { rx, reading }
    }

    pub async fn next(&mut self) -> Event {
        self.rx.recv().await.expect("another event")
    }

    /// The client drops the connection.
    pub fn close(self) {
        self.reading.abort();
    }
}

pub fn ok(result: ToolResult) -> Value {
    match result {
        ToolResult::Ok(v) => v,
        ToolResult::Err { message, .. } => panic!("it failed: {message}"),
    }
}

pub fn err(result: ToolResult) -> String {
    match result {
        ToolResult::Err { message, .. } => message,
        ToolResult::Ok(v) => panic!("it didn't fail: {v}"),
    }
}

//! The board's server in process for Claude runs (docs/plan/inventory/03-mcp.md 2.1): mcp/transport/control.test.ts's
//! cases, on the fake agent's files: the handshake answered on the input, a board call knowing its task from its run,
//! answered once however often it is read, taken up again after a restart, and not answered once Claude Code gives up
//! on it; and the `initialize` line. (Its case of the answer written before the call is recorded done needs a run
//! folder that watches its writes: the order is `Inner::execute_once`'s, answer then finish.)

mod common;

use std::sync::{Arc, Mutex};

use common::{TestMcp, err, ok};
use futures_util::future::BoxFuture;
use huntaway_mcp::Run;
use huntaway_mcp::calls::{CallInput, ControlAnswer, control_call_id};
use huntaway_mcp::hooks::{McpHooks, NoRules};
use huntaway_mcp::tool::{Audience, Caller, ToolError, ToolResult};
use huntaway_mcp::transport::control::{
    BOARD_TIMEOUT_MS, MANIFEST_PROTOCOL, McpControl, McpMessage,
};
use huntaway_shared::approval_rules::Rule;
use serde_json::{Value, json};

fn mcp_message(request_id: &str, message: Value) -> McpMessage {
    McpMessage {
        request_id: request_id.into(),
        server_name: json!("huntaway"),
        message,
    }
}

fn tool_call(request_id: &str, rpc_id: i64, name: &str, args: Value) -> McpMessage {
    mcp_message(
        request_id,
        json!({"jsonrpc": "2.0", "id": rpc_id, "method": "tools/call",
            "params": {"name": name, "arguments": args, "_meta": {"claudecode/toolUseId": format!("toolu_{request_id}"), "progressToken": rpc_id}}}),
    )
}

/// Claude Code gives up on the board call it sent with JSON-RPC id `rpc_id`, as it does: a notification to the server.
fn cancelled(request_id: &str, rpc_id: Value) -> McpMessage {
    mcp_message(
        request_id,
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": rpc_id, "reason": "AbortError: remote-cancel"}}),
    )
}

/// The control responses the agent has been sent, in order: their `response` objects.
fn responses(t: &TestMcp, run: &Run) -> Vec<Value> {
    t.dirs
        .folder(&run.id)
        .input()
        .lines()
        .map(|l| {
            let v: Value = serde_json::from_str(l).unwrap();
            assert_eq!(v["type"], "control_response");
            v["response"].clone()
        })
        .collect()
}

fn by_id(all: &[Value], id: &str) -> Value {
    all.iter()
        .find(|r| r["request_id"] == id)
        .map(|r| r["response"]["mcp_response"].clone())
        .unwrap_or(Value::Null)
}

fn said(response: &Value) -> (String, bool) {
    (
        response["result"]["content"][0]["text"]
            .as_str()
            .expect("a tool's result")
            .to_owned(),
        response["result"]["isError"] == json!(true),
    )
}

fn names(result: &Value) -> Vec<String> {
    result["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

fn status(t: &TestMcp, run: &Run, request: &str) -> Option<String> {
    t.call_row(&control_call_id(&run.id, request)).map(|r| r.0)
}

/// Waits until the board call of control request `request` is done here, as a second delivery does: its answer, if it
/// has one, is on the input by then.
async fn settled(
    t: &TestMcp,
    run: &Run,
    request: &str,
    rpc_id: i64,
    tool: &str,
    args: Value,
) -> ToolResult {
    t.calls
        .call(CallInput {
            call_id: control_call_id(&run.id, request),
            run: run.id.clone(),
            server: "huntaway".into(),
            tool: tool.into(),
            args,
            answer: Some(ControlAnswer {
                request_id: request.into(),
                rpc_id: json!(rpc_id),
                codex: false,
            }),
        })
        .await
}

/// What a server that stopped mid-call left: a board call on the run's output recorded executing.
fn left(t: &TestMcp, run: &Run, request: &str, rpc_id: i64, tool: &str, args: Value) {
    let saved = json!({"request_id": request, "rpc_id": rpc_id, "arguments": args}).to_string();
    t.exec(
        "INSERT INTO mcp_calls (id, run_id, task_id, tool, args, status, created_at) VALUES (?1, ?2, ?3, ?4, ?5, 'executing', '2026-11-06T00:00:00Z')",
        &[&control_call_id(&run.id, request), &run.id, &run.task_id, &tool, &saved],
    );
}

#[tokio::test]
async fn the_board_servers_handshake_is_answered_on_the_input() {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    for request in [
        mcp_message(
            "i1",
            json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}}}),
        ),
        mcp_message(
            "i2",
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        ),
        mcp_message(
            "i3",
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        ),
        mcp_message("i4", json!({"jsonrpc": "2.0", "id": 2, "method": "ping"})),
        McpMessage {
            request_id: "i5".into(),
            server_name: json!("other"),
            message: json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
        },
    ] {
        t.control.handle(&agent, request).await;
    }
    let all = responses(&t, &agent);
    let ids: Vec<(String, String)> = all
        .iter()
        .map(|r| {
            (
                r["request_id"].as_str().unwrap().into(),
                r["subtype"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        ids,
        ["i1", "i2", "i3", "i4", "i5"].map(|i| (i.to_owned(), "success".to_owned()))
    );
    let init = by_id(&all, "i1");
    assert_eq!(
        (
            init["id"].clone(),
            init["result"]["serverInfo"]["name"].clone(),
            init["result"]["protocolVersion"].clone()
        ),
        (json!(0), json!("huntaway"), json!("2025-11-25"))
    );
    assert!(
        init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("Huntaway board")
    );
    // A notification still gets its control response, which Claude Code waits for.
    assert_eq!(
        by_id(&all, "i2"),
        json!({"jsonrpc": "2.0", "id": 0, "result": {}})
    );
    let listed = names(&by_id(&all, "i3")["result"]);
    assert!(
        listed.contains(&"test_echo".into())
            && listed.contains(&"wait".into())
            && !listed.contains(&"submit_test_review".into()),
        "{listed:?}"
    );
    assert_eq!(
        by_id(&all, "i4"),
        json!({"jsonrpc": "2.0", "id": 2, "result": {}})
    );
    // Only the board's server is in process.
    assert_eq!(
        by_id(&all, "i5")["error"],
        json!({"code": -32601, "message": "there's no MCP server \"other\" in process"})
    );
    assert_eq!(
        t.db.read(|c| c.query_row("SELECT COUNT(*) FROM mcp_calls", [], |r| r.get::<_, i64>(0)))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn a_board_call_on_the_output_knows_its_task_and_is_recorded_with_what_answering_it_again_takes()
 {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    t.control
        .handle(
            &agent,
            tool_call("c1", 4, "test_echo", json!({"text": "hi"})),
        )
        .await;
    settled(&t, &agent, "c1", 4, "test_echo", json!({"text": "hi"})).await;
    let all = responses(&t, &agent);
    let r = &all[0];
    assert_eq!(
        (r["subtype"].clone(), r["request_id"].clone()),
        (json!("success"), json!("c1"))
    );
    let response = &r["response"]["mcp_response"];
    assert_eq!(
        (response["jsonrpc"].clone(), response["id"].clone()),
        (json!("2.0"), json!(4))
    );
    let (text, error) = said(response);
    assert!(!error, "{text}");
    assert!(text.contains(&agent.task_id));
    let row = t.call_row(&control_call_id(&agent.id, "c1")).unwrap();
    assert_eq!(row.0, "done");
    assert_eq!(row.3, agent.task_id);
    let args: String =
        t.db.read(|c| {
            c.query_row(
                "SELECT args FROM mcp_calls WHERE id = ?1",
                [control_call_id(&agent.id, "c1")],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(
        args,
        r#"{"request_id":"c1","rpc_id":4,"arguments":{"text":"hi"}}"#
    );

    // An error is the tool's result, as the HTTP server has it.
    t.control
        .handle(
            &agent,
            tool_call("c2", 5, "test_echo", json!({"task": "x"})),
        )
        .await;
    settled(&t, &agent, "c2", 5, "test_echo", json!({"task": "x"})).await;
    let (text, error) = said(&responses(&t, &agent)[1]["response"]["mcp_response"]);
    assert!(
        error && text.starts_with("Error: test_echo has no argument \"task\""),
        "{text}"
    );
}

#[tokio::test]
async fn a_reviewers_board_server_has_the_reviewers_tools_only_whatever_it_calls() {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    t.exec(
        "UPDATE tasks SET kind = 'review' WHERE id = ?1",
        &[&agent.task_id],
    );
    t.control
        .handle(
            &agent,
            mcp_message(
                "l1",
                json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
            ),
        )
        .await;
    let listed = names(&responses(&t, &agent)[0]["response"]["mcp_response"]["result"]);
    assert!(
        listed.contains(&"submit_test_review".into())
            && listed.contains(&"test_echo".into())
            && !listed.contains(&"test_touch".into()),
        "{listed:?}"
    );
    t.control
        .handle(
            &agent,
            tool_call("c1", 2, "test_touch", json!({"label": "x"})),
        )
        .await;
    settled(&t, &agent, "c1", 2, "test_touch", json!({"label": "x"})).await;
    let (text, error) = said(&responses(&t, &agent)[1]["response"]["mcp_response"]);
    assert!(
        error && text.contains("isn't available to reviewers"),
        "{text}"
    );
    assert!(t.tools.touched().is_empty());
}

#[tokio::test]
async fn a_board_call_read_again_runs_and_is_answered_once() {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    // Read again while it runs, and again after it is done (the server stopped before it saved how far it read).
    t.control
        .handle(
            &agent,
            tool_call("c1", 7, "test_block", json!({"key": "k"})),
        )
        .await;
    t.tools.blocked("k").await;
    t.control
        .handle(
            &agent,
            tool_call("c1", 7, "test_block", json!({"key": "k"})),
        )
        .await;
    t.tools.release("k");
    settled(&t, &agent, "c1", 7, "test_block", json!({"key": "k"})).await;
    t.control
        .handle(
            &agent,
            tool_call("c1", 7, "test_block", json!({"key": "k"})),
        )
        .await;
    settled(&t, &agent, "c1", 7, "test_block", json!({"key": "k"})).await;
    let ids: Vec<Value> = responses(&t, &agent)
        .iter()
        .map(|r| r["request_id"].clone())
        .collect();
    assert_eq!(ids, [json!("c1")]);
    assert_eq!(t.tools.touched(), ["block:k"]);
}

#[tokio::test]
async fn after_a_restart_a_board_call_cut_short_is_answered_once() {
    let mut t = TestMcp::new();
    let agent = t.fake_agent();
    left(&t, &agent, "c1", 11, "test_echo", json!({"text": "again"}));
    left(
        &t,
        &agent,
        "c2",
        12,
        "test_touch",
        json!({"label": "twice?"}),
    );
    t.calls.resume();
    settled(&t, &agent, "c1", 11, "test_echo", json!({"text": "again"})).await;
    settled(
        &t,
        &agent,
        "c2",
        12,
        "test_touch",
        json!({"label": "twice?"}),
    )
    .await;
    let all = responses(&t, &agent);
    // One that only reads runs again; one that may have taken effect says so, rather than run again or not answer.
    assert_eq!(by_id(&all, "c1")["id"], 11);
    assert!(said(&by_id(&all, "c1")).0.contains(&agent.task_id));
    assert_eq!(by_id(&all, "c2")["id"], 12);
    let (text, error) = said(&by_id(&all, "c2"));
    assert!(error && text.contains("was interrupted"), "{text}");
    assert!(t.tools.touched().is_empty());
    assert_eq!(
        (status(&t, &agent, "c1"), status(&t, &agent, "c2")),
        (Some("done".into()), Some("done".into()))
    );
    // Another restart answers neither again.
    t.restart();
    t.calls.resume();
    settled(&t, &agent, "c1", 11, "test_echo", json!({"text": "again"})).await;
    assert_eq!(responses(&t, &agent).len(), 2);
}

#[tokio::test]
async fn a_wait_carries_on_over_a_restart() {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    left(&t, &agent, "w1", 21, "wait", json!({"key": "w"}));
    t.calls.resume();
    t.tools.blocked("w").await;
    assert!(responses(&t, &agent).is_empty());
    t.tools.release("w");
    settled(&t, &agent, "w1", 21, "wait", json!({"key": "w"})).await;
    let all = responses(&t, &agent);
    assert_eq!(all[0]["response"]["mcp_response"]["id"], 21);
    assert!(!said(&all[0]["response"]["mcp_response"]).1);
    t.calls.resume();
    assert_eq!(responses(&t, &agent).len(), 1);
}

/// The calls given up on, and (`over:`) those of them that are over.
struct Seen(Mutex<Vec<String>>);

impl McpHooks for Seen {
    fn call_made<'a>(&'a self, _caller: &'a Caller) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    fn ask_rule<'a>(
        &'a self,
        _c: &'a Caller,
        _n: &'a str,
        input: &'a Value,
        _r: Option<&'a Rule>,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        Box::pin(async move { Ok(input.clone()) })
    }

    fn cancelled<'a>(&'a self, _run: &'a Run, call: &'a str) -> BoxFuture<'a, ()> {
        self.0.lock().unwrap().push(call.to_owned());
        Box::pin(async {})
    }

    fn cancelled_call_ended(&self, call: &str) {
        self.0.lock().unwrap().push(format!("over:{call}"));
    }
}

/// Claude Code gives up on a call on the line after it, before the call has begun: by its JSON-RPC id, by its control
/// request, and Codex by its request.
#[tokio::test]
async fn a_board_call_cancelled_before_it_begins_is_found() {
    let seen = Arc::new(Seen(Mutex::new(vec![])));
    let t = TestMcp::with(seen.clone(), Arc::new(NoRules));
    let agent = t.fake_agent();
    let args = json!({"key": "w"});
    let first = t
        .control
        .handle(&agent, tool_call("w1", 3, "wait", args.clone()));
    t.control.handle(&agent, cancelled("n1", json!(3))).await;
    let second = t
        .control
        .handle(&agent, tool_call("w2", 4, "wait", args.clone()));
    t.control.cancel(&agent, "w2").await;
    let third = huntaway_mcp::transport::codex::handle(
        &t.calls,
        &agent.id,
        &json!(9),
        "wait",
        args.clone(),
    );
    t.control.cancel(&agent, "codex:9").await;
    let calls = ["w1", "w2", "codex:9"].map(|r| control_call_id(&agent.id, r));
    assert_eq!(*seen.0.lock().unwrap(), calls);
    // None is answered, and each is let go once it is over.
    t.tools.release("w");
    first.await;
    second.await;
    third.await;
    settled(&t, &agent, "w1", 3, "wait", args.clone()).await;
    settled(&t, &agent, "w2", 4, "wait", args).await;
    let answered: Vec<Value> = responses(&t, &agent)
        .iter()
        .map(|r| r["request_id"].clone())
        .collect();
    assert_eq!(answered, [json!("n1")]);
    let mut over = seen.0.lock().unwrap().split_off(3);
    over.sort();
    let mut all = calls.map(|c| format!("over:{c}"));
    all.sort();
    assert_eq!(over, all);
}

#[tokio::test]
async fn a_board_call_claude_code_cancels_ends_unanswered() {
    let seen = Arc::new(Seen(Mutex::new(vec![])));
    let t = TestMcp::with(seen.clone(), Arc::new(NoRules));
    let agent = t.fake_agent();
    t.control
        .handle(&agent, tool_call("w1", 3, "wait", json!({"key": "w"})))
        .await;
    t.tools.blocked("w").await;
    // A cancel of another id (or of the same id as a string) leaves it; the notifications themselves are answered.
    t.control.handle(&agent, cancelled("n1", json!(4))).await;
    t.control.handle(&agent, cancelled("n2", json!("3"))).await;
    assert!(seen.0.lock().unwrap().is_empty());
    let answered: Vec<(Value, Value)> = responses(&t, &agent)
        .iter()
        .map(|r| {
            (
                r["request_id"].clone(),
                r["response"]["mcp_response"]["result"].clone(),
            )
        })
        .collect();
    assert_eq!(
        answered,
        [(json!("n1"), json!({})), (json!("n2"), json!({}))]
    );
    t.control.handle(&agent, cancelled("n3", json!(3))).await;
    assert_eq!(*seen.0.lock().unwrap(), [control_call_id(&agent.id, "w1")]);
    // The call itself isn't answered when it ends.
    t.tools.release("w");
    settled(&t, &agent, "w1", 3, "wait", json!({"key": "w"})).await;
    let ids: Vec<Value> = responses(&t, &agent)
        .iter()
        .map(|r| r["request_id"].clone())
        .collect();
    assert_eq!(ids, [json!("n1"), json!("n2"), json!("n3")]);
    assert_eq!(status(&t, &agent, "w1"), Some("done".into()));

    // Nor is one whose control request Claude Code cancels.
    t.control
        .handle(&agent, tool_call("w2", 5, "wait", json!({"key": "w2"})))
        .await;
    t.tools.blocked("w2").await;
    t.control.cancel(&agent, "w2").await;
    assert!(
        seen.0
            .lock()
            .unwrap()
            .contains(&control_call_id(&agent.id, "w2"))
    );
    t.tools.release("w2");
    settled(&t, &agent, "w2", 5, "wait", json!({"key": "w2"})).await;
    assert_eq!(responses(&t, &agent).len(), 3);
}

#[tokio::test]
async fn a_codex_dynamic_tools_call_is_answered_as_codex_takes_it() {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    huntaway_mcp::transport::codex::handle(
        &t.calls,
        &agent.id,
        &json!(9),
        "test_echo",
        json!({"text": "hi"}),
    )
    .await;
    let line = t.dirs.folder(&agent.id).input();
    let v: Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(
        (
            v["type"].clone(),
            v["id"].clone(),
            v["result"]["success"].clone()
        ),
        (json!("codex_response"), json!(9), json!(true))
    );
    assert!(
        v["result"]["contentItems"][0]["text"]
            .as_str()
            .unwrap()
            .contains("\"text\": \"hi\"")
    );
    let saved: String =
        t.db.read(|c| {
            c.query_row(
                "SELECT args FROM mcp_calls WHERE id = ?1",
                [control_call_id(&agent.id, "codex:9")],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(
        saved,
        r#"{"request_id":"codex:9","rpc_id":9,"arguments":{"text":"hi"},"codex":true}"#
    );
    // A string id is known as its JSON.
    assert_eq!(
        huntaway_mcp::transport::codex::request_id(&json!("a")),
        "codex:\"a\""
    );
    assert!(err(ToolResult::err("x")) == "x" && ok(ToolResult::Ok(json!(1))) == json!(1));
}

#[tokio::test]
async fn the_initialize_registers_the_board_server_with_its_handshake() {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    let line: Value =
        serde_json::from_str(&t.control.initialize_line(&agent.id, Audience::Thread)).unwrap();
    assert_eq!(
        (
            line["type"].clone(),
            line["request_id"].clone(),
            line["request"]["subtype"].clone(),
            line["request"]["sdkMcpServers"].clone()
        ),
        (
            json!("control_request"),
            json!(format!("huntaway-init-{}", agent.id)),
            json!("initialize"),
            json!(["huntaway"])
        )
    );
    assert_eq!(
        line["request"]["sdkMcpServerConfigs"]["huntaway"],
        json!({"timeout": BOARD_TIMEOUT_MS, "disableAutoBackground": true})
    );
    let manifest = &line["request"]["sdkMcpServerManifests"]["huntaway"];
    assert_eq!(
        manifest["initializeResult"]["protocolVersion"],
        MANIFEST_PROTOCOL
    );
    let tools = |a| names(&t.control.manifest(a)["toolsListResult"]);
    let own = tools(Audience::Thread);
    let reviewer = tools(Audience::Review);
    assert!(
        own.contains(&"test_touch".into()) && !own.contains(&"submit_test_review".into()),
        "{own:?}"
    );
    assert!(
        reviewer.contains(&"submit_test_review".into()) && !reviewer.contains(&"test_touch".into()),
        "{reviewer:?}"
    );
    // Claude Code's answer to it is told apart from the others.
    assert!(McpControl::is_initialize_response(&format!(
        "huntaway-init-{}",
        agent.id
    )));
    assert!(!McpControl::is_initialize_response("stop-1"));
}

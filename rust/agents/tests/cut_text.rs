//! Lines the agents and their CLIs write with a lone UTF-16 surrogate escape (`"\ud83d"`: text cut between the two
//! halves of an emoji, as a tool result cut by length is), which `JSON.parse` reads and serde_json refuses: each reader
//! takes them as the TypeScript's does, the half character read as U+FFFD. A JSON-RPC answer that still doesn't read
//! fails its request rather than leaving it waiting.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use huntaway_agents::acp::rpc::{AcpAgent, AcpAgentOptions, AgentMessage, message_of};
use huntaway_agents::acp::run::{Input, input_of};
use huntaway_agents::claude::lines::{
    ClaudeLine, ControlRequest, UserBlock, UserContent, decode_line,
};
use huntaway_agents::codex::lines::{CodexLine, decode_line as decode_codex};
use huntaway_agents::codex::rpc::{AppServer, AppServerOptions};
use huntaway_agents::tokens::calls::spent_from_claude_stream;
use huntaway_agents::tokens::count::count_claude;
use huntaway_agents::tokens::counts::by_model_of;
use serde_json::{Value, json};

const HALF: char = '\u{FFFD}';

/// The line serde_json refuses, as these tests give it.
fn refused(line: &str) -> &str {
    assert!(serde_json::from_str::<Value>(line).is_err(), "{line}");
    line
}

fn text_of(v: &impl serde::Serialize) -> String {
    serde_json::to_string(v).unwrap()
}

#[test]
fn claudes_result_user_assistant_and_permission_lines_read() {
    let result = refused(
        r#"{"type":"result","subtype":"success","is_error":false,"result":"Done \ud83d","session_id":"s1","duration_ms":1,"num_turns":1,"total_cost_usd":0,"modelUsage":{}}"#,
    );
    let Ok(ClaudeLine::Result(r)) = decode_line(result) else {
        panic!("not a result: {:?}", decode_line(result));
    };
    assert!(text_of(&r).contains(&format!("Done {HALF}")));

    let user = refused(
        r#"{"type":"user","session_id":"s1","parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"cut \ud83d"}]}}"#,
    );
    let Ok(ClaudeLine::User(u)) = decode_line(user) else {
        panic!("not a user line: {:?}", decode_line(user));
    };
    let UserContent::Blocks(blocks) = &u.message.content else {
        panic!("no blocks");
    };
    let [UserBlock::ToolResult(b)] = blocks.as_slice() else {
        panic!("not a tool result: {blocks:?}");
    };
    assert_eq!(b.content, Some(json!(format!("cut {HALF}"))));

    let assistant = refused(
        r#"{"type":"assistant","session_id":"s1","parent_tool_use_id":null,"message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"Look \ud83d"},{"type":"tool_use","id":"toolu_2","name":"Bash","input":{"command":"echo \ud83d"}}]}}"#,
    );
    let Ok(ClaudeLine::Assistant(a)) = decode_line(assistant) else {
        panic!("not an assistant line: {:?}", decode_line(assistant));
    };
    let blocks: Vec<&str> = a.message.content.iter().map(|b| b.kind()).collect();
    assert_eq!(blocks, ["text", "tool_use"]);

    let ask = refused(
        r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"echo \ud83d"},"tool_use_id":"toolu_2"}}"#,
    );
    let Ok(ClaudeLine::ControlRequest(c)) = decode_line(ask) else {
        panic!("not a control request: {:?}", decode_line(ask));
    };
    let ControlRequest::CanUseTool(p) = &c.request else {
        panic!("not can_use_tool: {:?}", c.request);
    };
    assert_eq!(p.input, Some(json!({ "command": format!("echo {HALF}") })));
}

#[test]
fn codexs_lines_read() {
    let line = refused(
        r#"{"method":"item/completed","params":{"threadId":"th1","item":{"type":"agentMessage","id":"m1","text":"cut \ud83d"}}}"#,
    );
    let Ok(CodexLine::Notification { params, .. }) = decode_codex(line) else {
        panic!("not a notification: {:?}", decode_codex(line));
    };
    assert_eq!(params["item"]["text"], json!(format!("cut {HALF}")));
}

#[test]
fn acp_messages_and_the_adapters_input_read_and_an_unreadable_answer_fails() {
    let update = refused(
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"text":"cut \ud83d"}}}"#,
    );
    assert_eq!(
        message_of(update),
        Some(AgentMessage::Notification {
            method: "session/update".into(),
            params: json!({ "update": { "text": format!("cut {HALF}") } }),
        })
    );
    let answer = refused(r#"{"jsonrpc":"2.0","id":3,"result":{"text":"\ud83d"}}"#);
    assert_eq!(
        message_of(answer),
        Some(AgentMessage::Response {
            id: 3.0,
            result: json!({ "text": HALF.to_string() }),
            error: None,
        })
    );
    // Not JSON at all: its request fails; a line that isn't a response is the stderr's, as before.
    let Some(AgentMessage::Response {
        id,
        result,
        error: Some((None, reason)),
    }) = message_of(r#"{"jsonrpc":"2.0","id":4,"result":{"a":1,}}"#)
    else {
        panic!("not a failed response");
    };
    assert_eq!((id, result), (4.0, Value::Null));
    assert!(
        reason.starts_with("its answer didn't read as JSON"),
        "{reason}"
    );
    assert_eq!(message_of(r#"{"method":"x","id":5,"params":{,}}"#), None);
    assert_eq!(message_of("plain text"), None);

    let user =
        refused(r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"hi \ud83d"}}"#);
    assert_eq!(
        input_of(user),
        Some(Input::User {
            id: "u1".into(),
            text: format!("hi {HALF}"),
        })
    );
}

#[test]
fn token_counts_read_a_cut_result() {
    let out = [
        r#"{"type":"system","subtype":"init","session_id":"s1","cwd":"/\ud83d"}"#,
        r#"{"type":"result","subtype":"success","result":"Done \ud83d","session_id":"s1","modelUsage":{"haiku":{"inputTokens":3,"outputTokens":2}}}"#,
    ];
    let spent = spent_from_claude_stream(&out.join("\n")).expect("its result");
    assert_eq!(spent.models["haiku"].input, 3.0);
    let counted = count_claude(out, &|_| None);
    assert_eq!(counted.session.as_deref(), Some("s1"));
    assert_eq!(counted.models["haiku"].output, 2.0);
    assert_eq!(
        by_model_of(r#"{"haiku \ud83d":{"input":1}}"#).map(|m| m.len()),
        Some(1)
    );
}

/// A stand-in program at `dir/name` that, for each line of its input, writes the lines of `answers` up to the next
/// `--`.
fn answering(dir: &Path, name: &str, answers: &str) -> String {
    let file = dir.join(format!("{name}.answers"));
    std::fs::write(&file, answers).unwrap();
    let path = dir.join(name);
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nexec 4<'{}'\nwhile read -r _; do\n  while read -r out <&4 && [ \"$out\" != -- ]; do printf '%s\\n' \"$out\"; done\ndone\n",
            file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_string_lossy().into_owned()
}

#[tokio::test]
async fn codexs_app_server_answers_read_and_one_that_doesnt_fails_its_request() {
    let dir = tempfile::tempdir().unwrap();
    let program = answering(
        dir.path(),
        "codex",
        concat!(
            r#"{"method":"note","params":{"text":"cut \ud83d"}}"#,
            "\n",
            r#"{"id":1,"result":{"text":"cut \ud83d"}}"#,
            "\n--\n",
            r#"{"id":2,"result":{"text":"x",}}"#,
            "\n--\n",
        ),
    );
    let server = AppServer::start(&AppServerOptions {
        program,
        cwd: dir.path().to_string_lossy().into_owned(),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        server.request("first", json!({})).await,
        Ok(json!({ "text": format!("cut {HALF}") }))
    );
    assert_eq!(
        server.next().await,
        Some(json!({ "method": "note", "params": { "text": format!("cut {HALF}") } }))
    );
    let failed = server.request("second", json!({})).await.unwrap_err();
    assert_eq!(failed.method, "second");
    assert!(
        failed.reason.starts_with("its answer didn't read as JSON"),
        "{}",
        failed.reason
    );
}

#[tokio::test]
async fn an_acp_agents_answers_read_and_one_that_doesnt_fails_its_request() {
    let dir = tempfile::tempdir().unwrap();
    let program = answering(
        dir.path(),
        "agent",
        concat!(
            r#"{"jsonrpc":"2.0","id":1,"result":{"text":"cut \ud83d"}}"#,
            "\n--\n",
            r#"{"jsonrpc":"2.0","id":2,"result":{"text":"x",}}"#,
            "\n--\n",
        ),
    );
    let mut agent = AcpAgent::start(AcpAgentOptions {
        program,
        args: vec![],
        cwd: dir.path().to_string_lossy().into_owned(),
        env: vec![],
        on_stderr: Arc::new(|_| {}),
    })
    .unwrap();
    let first = agent.send("first", json!({}));
    assert_eq!(
        agent.next().await,
        Some(AgentMessage::Response {
            id: first as f64,
            result: json!({ "text": format!("cut {HALF}") }),
            error: None,
        })
    );
    let second = agent.send("second", json!({}));
    let Some(AgentMessage::Response {
        id,
        error: Some((None, reason)),
        ..
    }) = agent.next().await
    else {
        panic!("not a failed response");
    };
    assert_eq!(id, second as f64);
    assert!(
        reason.starts_with("its answer didn't read as JSON"),
        "{reason}"
    );
    agent.close().await;
}

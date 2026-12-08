//! Agents' lines nested 1,000 objects deep (a tool's input as the model wrote it; the lenient read takes up to 1024
//! levels), decoded on a thread with a tokio worker's stack (2 MiB): a debug build's typed conversion of a line that deep
//! overflowed it and aborted the server. Each decoder reads, converts and drops on a grown stack
//! (`huntaway_protocol::json_text::from_str_then`).

use huntaway_agents::acp::js::stringify;
use huntaway_agents::acp::map::{initial_state, start_turn, update};
use huntaway_agents::acp::protocol::session_update;
use huntaway_agents::acp::rpc::{AgentMessage, message_of};
use huntaway_agents::claude::lines::{ClaudeLine, decode_line as claude_line};
use huntaway_agents::codex::lines::{CodexLine, decode_line as codex_line};
use huntaway_store::json_text::{depth_of, depth_of_text, on_stack_for};

const LEVELS: usize = 1000;

fn deep() -> String {
    format!("{}1{}", r#"{"a":"#.repeat(LEVELS), "}".repeat(LEVELS))
}

/// On a thread whose stack is a tokio worker's.
fn on_a_workers_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

/// A value that deep is dropped on a grown stack, as its holder must.
fn drop_deep<T>(value: T) {
    on_stack_for(LEVELS + 10, move || drop(value));
}

#[test]
fn a_claude_tool_input_a_thousand_objects_deep_decodes() {
    let line = format!(
        r#"{{"type":"assistant","session_id":"s","uuid":"u","parent_tool_use_id":null,"message":{{"id":"m","role":"assistant","model":"haiku","content":[{{"type":"tool_use","id":"t","name":"Bash","input":{}}}]}}}}"#,
        deep()
    );
    on_a_workers_stack(move || {
        let decoded = claude_line(&line).unwrap();
        assert!(matches!(decoded, ClaudeLine::Assistant(_)));
        drop_deep(decoded);
    });
}

#[test]
fn a_codex_notification_a_thousand_objects_deep_decodes() {
    let line = format!(
        r#"{{"method":"item/completed","params":{{"threadId":"th1","item":{{"type":"mcpToolCall","id":"t1","server":"docs","tool":"find","arguments":{},"status":"completed"}}}}}}"#,
        deep()
    );
    on_a_workers_stack(move || {
        let CodexLine::Notification { params, .. } = codex_line(&line).unwrap() else {
            panic!("not a notification");
        };
        assert_eq!(depth_of(&params), LEVELS + 2);
        drop_deep(params);
    });
}

#[test]
fn an_acp_tool_call_a_thousand_objects_deep_decodes_and_maps_to_codexs_lines() {
    // The ACP adapter reads the agent's line, maps its update to Codex's lines and writes them: the read on a grown
    // stack; the mapping and the write (huntaway-rs's adapter process runs them on its main thread) are checked here
    // on the grown stack a value this deep is handled on.
    let line = format!(
        r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"sess-1","update":{{"sessionUpdate":"tool_call","toolCallId":"c1","title":"Find","kind":"other","status":"pending","rawInput":{}}}}}}}"#,
        deep()
    );
    on_a_workers_stack(move || {
        let Some(AgentMessage::Notification { method, params }) = message_of(&line) else {
            panic!("not a notification");
        };
        assert_eq!(method, "session/update");
        assert_eq!(depth_of(&params), LEVELS + 2);
        let written = on_stack_for(depth_of(&params), move || {
            let mut state = initial_state("r1", "sess-1", vec![]);
            let _ = start_turn(&mut state);
            let u = session_update(&params["update"]).unwrap();
            update(&mut state, &u)
                .iter()
                .map(stringify)
                .collect::<Vec<String>>()
        });
        // A dynamic tool call whose arguments are the input, as deep.
        assert!(
            written
                .iter()
                .any(|l| l.contains(r#""type":"dynamicToolCall""#) && depth_of_text(l) > LEVELS),
            "no call as deep"
        );
    });
    // And what the board answers on its input, as deep.
    let input = format!(r#"{{"type":"codex_response","id":3,"result":{}}}"#, deep());
    on_a_workers_stack(move || {
        let read = huntaway_agents::acp::run::input_of(&input).unwrap();
        drop_deep(read);
    });
}

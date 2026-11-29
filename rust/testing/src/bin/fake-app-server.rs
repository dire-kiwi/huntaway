//! The fake `codex app-server` of apps/server/src/agents/codex/adapter/adapter.test.ts, ported to Rust (R9.5): the
//! old test's fake, which rust/agents/tests/codex_adapter.rs wrote out as a `.cjs` for Node. It records what it's sent
//! (a JSON line each, to `$FAKE_LOG`), starts a thread (`th1`, model `gpt-x`; with `$FAKE_NO_DYNAMIC_TOOLS`, a
//! `thread/start` with dynamic tools is refused), and for each turn asks for approval of a command (request 10) and a
//! dynamic tool call (request 11), then a third (request 12) it stops waiting for at once, and ends the turn with an
//! agent message of what it was answered once 10 and 11 are. A compaction asks for an approval (request 20), and its
//! answer ends it (`thread/compacted`). Unlike the Node one, a line that isn't JSON is skipped, not a crash.

use huntaway_testing::{log, parse_object, send};
use serde_json::{Map, Value, json};

/// The answers as `JSON.stringify` writes an object: its integer keys first, in ascending order, then the others.
fn in_js_order(answers: &Map<String, Value>) -> String {
    let mut keys: Vec<&String> = answers.keys().collect();
    keys.sort_by_key(|k| k.parse::<u32>().map_or((1, 0), |n| (0, n)));
    let ordered: Map<String, Value> = keys
        .into_iter()
        .map(|k| (k.clone(), answers[k].clone()))
        .collect();
    Value::Object(ordered).to_string()
}

fn main() {
    let no_dynamic_tools = std::env::var("FAKE_NO_DYNAMIC_TOOLS").is_ok_and(|v| !v.is_empty());
    let mut answers = Map::new();
    let mut turn = 0;
    let t = || json!({ "threadId": "th1" });
    let with = |extra: Value| {
        let mut p = t();
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            p[k] = v;
        }
        p
    };
    huntaway_testing::lines(|line| {
        let Some(m) = parse_object(line) else {
            return;
        };
        log("FAKE_LOG", &Value::Object(m.clone()));
        let id = m.get("id").cloned().unwrap_or(Value::Null);
        let method = m.get("method").and_then(Value::as_str);
        let params = m.get("params").cloned().unwrap_or(Value::Null);
        let dynamic = params.get("dynamicTools").is_some_and(|d| {
            !matches!(d, Value::Null | Value::Bool(false))
                && d.as_str() != Some("")
                && d.as_f64() != Some(0.0)
        });
        match method {
            Some("initialize") => send(&json!({ "id": id, "result": {} })),
            Some("thread/start") if dynamic && no_dynamic_tools => send(&json!({
                "id": id,
                "error": { "code": -32600, "message": "thread/start.dynamicTools requires experimentalApi capability" },
            })),
            Some("thread/start") => send(
                &json!({ "id": id, "result": { "thread": { "id": "th1" }, "model": "gpt-x" } }),
            ),
            Some("thread/compact/start") => {
                send(&json!({ "id": id, "result": {} }));
                send(
                    &json!({ "id": 20, "method": "item/commandExecution/requestApproval", "params": with(json!({ "itemId": "c0", "command": "ls" })) }),
                );
            }
            Some("turn/start") => {
                turn += 1;
                let turn_id = format!("turn{turn}");
                send(&json!({ "id": id, "result": { "turn": { "id": turn_id } } }));
                send(
                    &json!({ "method": "turn/started", "params": with(json!({ "turn": { "id": turn_id } })) }),
                );
                send(
                    &json!({ "method": "item/started", "params": with(json!({ "item": { "type": "commandExecution", "id": "c1", "command": "make" } })) }),
                );
                send(
                    &json!({ "id": 10, "method": "item/commandExecution/requestApproval", "params": with(json!({ "itemId": "c1", "command": "make" })) }),
                );
                send(
                    &json!({ "id": 11, "method": "item/tool/call", "params": with(json!({ "callId": "d1", "namespace": "huntaway", "tool": "get_task", "arguments": {} })) }),
                );
                send(
                    &json!({ "id": 12, "method": "item/tool/requestUserInput", "params": with(json!({ "itemId": "q1", "questions": [] })) }),
                );
                send(
                    &json!({ "method": "serverRequest/resolved", "params": with(json!({ "requestId": 12 })) }),
                );
            }
            None if m.contains_key("id") => {
                // `m.result ?? m.error`; undefined isn't kept (JSON.stringify leaves it out).
                let answer = match m.get("result") {
                    Some(r) if !r.is_null() => Some(r.clone()),
                    _ => m.get("error").cloned(),
                };
                if let Some(answer) = answer {
                    answers.insert(
                        id.as_str().map_or_else(|| id.to_string(), str::to_owned),
                        answer,
                    );
                }
                if id == json!(20) {
                    send(&json!({ "method": "thread/compacted", "params": t() }));
                    return;
                }
                let truthy = |k: &str| answers.get(k).is_some_and(|v| !v.is_null());
                if truthy("10") && truthy("11") {
                    send(
                        &json!({ "method": "serverRequest/resolved", "params": with(json!({ "requestId": 10 })) }),
                    );
                    send(
                        &json!({ "method": "item/completed", "params": with(json!({ "item": { "type": "agentMessage", "id": "m1", "text": in_js_order(&answers) } })) }),
                    );
                    send(
                        &json!({ "method": "turn/completed", "params": with(json!({ "turn": { "id": format!("turn{turn}"), "status": "completed" } })) }),
                    );
                }
            }
            _ => {}
        }
    });
}

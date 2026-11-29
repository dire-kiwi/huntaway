//! The Codex driver held to the TypeScript's (HE-141, R6.1): the TypeScript tests themselves were run with every call
//! they made of the modules they test recorded, with what it gave back (tests/fixtures/codex/<test file>.json,
//! recorded by rust/agents/scripts/record-codex.mjs), and here each call is made again of the Rust module, the answer
//! compared as JSON text, key order included:
//!
//! - fixtures.json: the 20 recorded Codex sessions (fixtures.test.ts), every line decoded and translated with the board's
//!   own writes taken in; and, before every translated line, a state rebuilt from the thread as it is then makes the
//!   same events and metas (compared as values: a rebuilt call's JSON is in the contract's order).
//! - translate.json: translate.test.ts's cases.
//! - acp-map.json: acp/map.test.ts's ACP lines, each read and translated as the Codex line handler does.
//! - launch.json, requests.json, servers.json, spec.json: launch.test.ts's, requests.test.ts's, servers.test.ts's and
//!   spec.test.ts's.
//!
//! What a decode refuses is compared by its tag and method only (the TypeScript's issue is Effect's text).

mod common;

use std::collections::HashMap;

use common::{Folded, fixture};
use huntaway_agents::claude::launch::mcp_run_json;
use huntaway_agents::codex::launch::{CodexLaunchInput, codex_launch};
use huntaway_agents::codex::lines::{CodexLine, LineProblem, decode_line, decode_value};
use huntaway_agents::codex::requests::{
    Classified, CodexRequest, board_tools, classify, codex_response, fitted, prompt_answer,
    request_id, tool_answer,
};
use huntaway_agents::codex::servers::{
    codex_policy, codex_server, mcp_server_config, needs_user_reviewer, own_tools,
};
use huntaway_agents::codex::spec::{
    is_claude_model, policy, spec_from_json, thread_params, uses_profile,
};
use huntaway_agents::codex::translate::{
    CodexState, LineContext, numbered, observe, state_from_items, translate,
};
use huntaway_protocol::thread::Item;
use huntaway_shared::approval_rules::Rules;
use huntaway_threads::NewEvent;
use serde_json::{Map, Value, json};

/// A TypeScript `CodexLine` (`{_tag, …}`) as the Rust one.
fn line_of(v: &Value) -> CodexLine {
    let s = |k: &str| v[k].as_str().map(str::to_owned);
    match v["_tag"].as_str().unwrap() {
        "Notification" => CodexLine::Notification {
            method: s("method").unwrap(),
            params: v["params"].clone(),
            emitted_at_ms: v["emittedAtMs"].as_f64(),
        },
        "Request" => CodexLine::Request(request_of(&v["request"])),
        "Resolved" => CodexLine::Resolved {
            request_id: Some(v["requestId"].clone()).filter(|r| !r.is_null()),
        },
        "Model" => CodexLine::Model {
            thread_id: s("threadId"),
            model: s("model").unwrap(),
        },
        "BoardTools" => CodexLine::BoardTools {
            dynamic: v["dynamic"].as_bool(),
        },
        "Echo" => CodexLine::Echo { uuid: s("uuid") },
        other => panic!("a line {other}"),
    }
}

fn request_of(v: &Value) -> CodexRequest {
    CodexRequest {
        id: v["id"].clone(),
        method: v["method"].as_str().unwrap().to_owned(),
        params: v.get("params").cloned().unwrap_or(Value::Null),
        item: v.get("item").cloned(),
    }
}

/// A Rust `CodexLine` as the TypeScript's.
fn line_json(l: &CodexLine) -> Value {
    match l {
        CodexLine::Notification {
            method,
            params,
            emitted_at_ms,
        } => {
            json!({"_tag": "Notification", "method": method, "params": params, "emittedAtMs": emitted_at_ms.map(huntaway_agents::json::js_value)})
        }
        CodexLine::Request(r) => {
            let mut req = Map::new();
            req.insert("id".into(), r.id.clone());
            req.insert("method".into(), r.method.clone().into());
            req.insert("params".into(), r.params.clone());
            if let Some(item) = &r.item {
                req.insert("item".into(), item.clone());
            }
            json!({"_tag": "Request", "request": req})
        }
        CodexLine::Resolved { request_id } => {
            json!({"_tag": "Resolved", "requestId": request_id})
        }
        CodexLine::Model { thread_id, model } => {
            json!({"_tag": "Model", "threadId": thread_id, "model": model})
        }
        CodexLine::BoardTools { dynamic } => json!({"_tag": "BoardTools", "dynamic": dynamic}),
        CodexLine::Echo { uuid } => json!({"_tag": "Echo", "uuid": uuid}),
    }
}

fn decoded_json(r: Result<CodexLine, LineProblem>) -> Value {
    match r {
        Ok(l) => json!({ "ok": line_json(&l) }),
        Err(LineProblem::NotJson) => json!({ "err": {"_tag": "NotJson"} }),
        Err(LineProblem::Ignored { method }) => {
            json!({ "err": {"_tag": "Ignored", "method": method} })
        }
        Err(LineProblem::Unknown { method }) => {
            json!({ "err": {"_tag": "Unknown", "method": method} })
        }
        Err(LineProblem::Malformed { method, .. }) => {
            json!({ "err": {"_tag": "Malformed", "method": method} })
        }
    }
}

/// A recorded problem without its issue (Effect's text).
fn without_issue(v: &Value) -> Value {
    let mut v = v.clone();
    if let Some(err) = v.get_mut("err").and_then(Value::as_object_mut) {
        err.remove("issue");
    }
    v
}

fn context_of(v: &Value) -> LineContext {
    LineContext {
        session: v["session"].as_str().map(str::to_owned),
        compact: v["compact"].as_bool().unwrap(),
        at: v["at"].as_str().unwrap().to_owned(),
        write_no: v["writeNo"].as_i64().unwrap(),
        stopping: v["stopping"].as_bool().unwrap(),
        saw_result: v["sawResult"].as_bool().unwrap(),
    }
}

fn text(v: &impl serde::Serialize) -> String {
    serde_json::to_string(v).unwrap()
}

#[track_caller]
fn same_text(ours: &Value, theirs: &Value, what: &str) {
    let (a, b) = (text(ours), text(theirs));
    assert!(a == b, "{what}\n ours: {a}\ntheirs: {b}");
}

fn classified_json(c: &Classified) -> Value {
    match c {
        Classified::Prompt {
            tool_name,
            input,
            tool_use_id,
            ask,
        } => {
            json!({"_tag": "Prompt", "tool_name": tool_name, "input": input, "tool_use_id": tool_use_id, "ask": ask})
        }
        Classified::Tool { tool, args } => json!({"_tag": "Tool", "tool": tool, "args": args}),
        Classified::Answer(a) => json!({"_tag": "Answer", "answer": a}),
    }
}

fn rules_of(v: &Value) -> Rules {
    serde_json::from_value(v.clone()).expect("rules")
}

fn policy_json(p: &(String, String, String)) -> Value {
    json!([p.0, p.1, p.2])
}

fn undefined() -> Value {
    json!({ "__undefined": true })
}

/// What a TypeScript launch spec is as JSON (`LaunchSpec` with `codex`).
fn launch_json(spec: &huntaway_agents::claude::launch::LaunchSpec) -> Value {
    let env: Vec<Value> = spec.env.iter().map(|(k, v)| json!([k, v])).collect();
    json!({
        "program": spec.program,
        "args": spec.args,
        "env": env,
        "cwd": spec.cwd,
        "configDir": spec.config_dir,
        "prompt": spec.prompt,
        "input": spec.input,
        "promptId": spec.prompt_id,
        "systemPrompt": spec.system_prompt,
        "mcpServers": spec.mcp_servers,
        "mcpRun": spec.mcp_run.as_ref().map(mcp_run_json),
        "codex": spec.codex,
    })
}

/// The translator's states a recording's calls make, by number, and the thread they fold into.
struct Replay {
    states: HashMap<i64, CodexState>,
    thread: Folded,
    rebuild: bool,
}

impl Replay {
    fn new(rebuild: bool) -> Replay {
        Replay {
            states: HashMap::from([(0, CodexState::default())]),
            thread: Folded::new("2026-11-01T00:00:00.000Z"),
            rebuild,
        }
    }

    fn state(&mut self, id: &Value) -> CodexState {
        let id = id.as_i64().unwrap();
        if id == 0 {
            // A new session starts from the empty state: and from an empty thread.
            self.thread = Folded::new("2026-11-01T00:00:00.000Z");
        }
        self.states[&id].clone()
    }

    fn call(&mut self, call: &Value, what: &str) -> bool {
        let fn_name = call["fn"].as_str().unwrap();
        let args = call["args"].as_array().cloned().unwrap_or_default();
        let out = &call["out"];
        let what = format!("{what}: {fn_name}");
        match fn_name {
            "translate.translate" => {
                let state = self.state(&args[0]);
                let line = line_of(&args[1]);
                let ctx = context_of(&args[2]);
                if self.rebuild {
                    let rebuilt = state_from_items(self.thread.items());
                    let again = translate(&rebuilt, &line, &ctx);
                    let events: Vec<Value> = again
                        .events
                        .iter()
                        .map(|e| serde_json::to_value(e).unwrap())
                        .collect();
                    assert_eq!(
                        json!(events),
                        out["events"],
                        "{what}: events from a rebuilt state"
                    );
                    let metas: Vec<Value> =
                        again.metas.iter().map(|(k, m)| json!([k, m])).collect();
                    assert_eq!(
                        json!(metas),
                        out["metas"],
                        "{what}: metas from a rebuilt state"
                    );
                }
                let t = translate(&state, &line, &ctx);
                same_text(&json!(t.events), &out["events"], &format!("{what}: events"));
                let metas: Vec<Value> = t.metas.iter().map(|(k, m)| json!([k, m])).collect();
                same_text(&json!(metas), &out["metas"], &format!("{what}: metas"));
                let effects: Vec<Value> = t.effects.iter().map(|e| e.to_json()).collect();
                same_text(
                    &json!(effects),
                    &out["effects"],
                    &format!("{what}: effects"),
                );
                assert!(t.warnings.is_empty(), "{what}: warnings");
                self.thread.append(&t.events);
                self.states.insert(out["state"].as_i64().unwrap(), t.state);
            }
            "translate.observe" => {
                let state = self.state(&args[0]);
                let events: Vec<NewEvent> = serde_json::from_value(args[1].clone()).unwrap();
                self.thread.append(&events);
                self.states
                    .insert(out.as_i64().unwrap(), observe(&state, &events));
            }
            "translate.stateFromItems" => {
                let items: Vec<Item> = serde_json::from_value(args[0].clone()).unwrap();
                self.states
                    .insert(out.as_i64().unwrap(), state_from_items(&items));
            }
            "translate.numbered" => {
                assert_eq!(json!(numbered(&line_of(&args[0]))), *out, "{what}");
            }
            "lines.decodeValue" => {
                same_text(
                    &decoded_json(decode_value(&args[0])),
                    &without_issue(out),
                    &what,
                );
            }
            "lines.decodeLine" => {
                same_text(
                    &decoded_json(decode_line(args[0].as_str().unwrap())),
                    &without_issue(out),
                    &what,
                );
            }
            "requests.classify" => {
                same_text(
                    &classified_json(&classify(&request_of(&args[0]))),
                    out,
                    &what,
                );
            }
            "requests.promptAnswer" => {
                let d = &args[1];
                let ours = prompt_answer(&args[0], d["behavior"] == "allow", d.get("updatedInput"));
                same_text(&ours, out, &what);
            }
            "requests.boardTools" => same_text(&board_tools(&args[0]), out, &what),
            "requests.fitted" => same_text(
                &json!(fitted(
                    args[0].as_str().unwrap(),
                    args[1].as_u64().unwrap() as usize
                )),
                out,
                &what,
            ),
            "requests.toolAnswer" => same_text(&tool_answer(&args[0]), out, &what),
            "requests.requestId" => same_text(&json!({ "ok": request_id(&args[0]) }), out, &what),
            "requests.codexResponse" => {
                let answer = args[1].as_object().unwrap();
                same_text(
                    &json!({ "ok": codex_response(&args[0], answer) }),
                    out,
                    &what,
                );
            }
            "servers.mcpServerConfig" => {
                let disabled: Vec<String> = serde_json::from_value(args[3].clone()).unwrap();
                let ours = mcp_server_config(
                    args[0].as_str().unwrap(),
                    &args[1],
                    args[2].as_bool().unwrap(),
                    &disabled,
                    args[4].as_bool().unwrap(),
                );
                same_text(&json!(ours), out, &what);
            }
            "servers.codexServer" => {
                let ours = codex_server(
                    &rules_of(&args[0]),
                    args[1].as_str().unwrap(),
                    args[2].as_object().unwrap(),
                );
                same_text(&json!(ours), out, &what);
            }
            "servers.codexPolicy" => {
                let rules = (!args[0].is_null()).then(|| rules_of(&args[0]));
                let mode: Vec<String> = serde_json::from_value(args[1].clone()).unwrap();
                let ours = match codex_policy(
                    rules.as_ref(),
                    (mode[0].clone(), mode[1].clone(), mode[2].clone()),
                ) {
                    Ok(p) => json!({ "policy": policy_json(&p) }),
                    Err(r) => json!({ "refused": r }),
                };
                same_text(&ours, out, &what);
            }
            "servers.ownTools" => {
                let ours = match own_tools(&rules_of(&args[0])) {
                    Ok(asks) => json!({ "asks": asks }),
                    Err(r) => json!({ "refused": r }),
                };
                same_text(&ours, out, &what);
            }
            "servers.needsUserReviewer" => {
                same_text(&json!(needs_user_reviewer(&rules_of(&args[0]))), out, &what);
            }
            "spec.policy" => same_text(
                &policy_json(&policy(
                    args[0].as_str().unwrap(),
                    args[1].as_bool().unwrap(),
                )),
                out,
                &what,
            ),
            "spec.isClaudeModel" => {
                same_text(
                    &json!(is_claude_model(args[0].as_str().unwrap())),
                    out,
                    &what,
                );
            }
            "spec.specFromJson" => {
                // As a value: the TypeScript reads `config_overrides` before `approval_rules`, and writes them (the
                // launch's `codex.json`, which is what the Rust struct's order is) the other way round.
                let ours = spec_from_json(&args[0]).map(|s| serde_json::to_value(s).unwrap());
                assert_eq!(json!(ours), *out, "{what}");
            }
            "spec.usesProfile" => {
                let spec = spec_from_json(&args[0]).expect("a spec");
                same_text(&json!(uses_profile(&spec)), out, &what);
            }
            "spec.threadParams" => {
                let spec = spec_from_json(&args[0]).expect("a spec");
                let ours = thread_params(
                    &spec,
                    args[1].as_str().unwrap(),
                    args[2].as_object().unwrap(),
                );
                same_text(&Value::Object(ours), out, &what);
            }
            "launch.codexLaunch" => {
                let input: CodexLaunchInput = serde_json::from_value(args[0].clone())
                    .unwrap_or_else(|e| panic!("{what}: input: {e}"));
                let ours = match codex_launch(&input) {
                    Ok(l) => json!({ "ok": {
                        "spec": launch_json(&l.spec),
                        "codex": serde_json::to_value(&l.codex).unwrap(),
                        "boardTools": l.board_tools,
                    } }),
                    Err(r) => json!({ "err": { "_tag": "LaunchRefused", "reason": r.0 } }),
                };
                same_text(&ours, out, &what);
            }
            // The TypeScript's own helpers (`defaultSpec`), and values: nothing to compare.
            _ => return false,
        }
        true
    }
}

fn replay(file: &str, rebuild: bool) -> (usize, Vec<String>) {
    let recorded = fixture(&format!("codex/{file}.json"));
    let mut made = 0;
    let mut skipped = vec![];
    for test in recorded.as_array().unwrap() {
        let name = test["test"].as_str().unwrap();
        let mut r = Replay::new(rebuild);
        for (i, call) in test["calls"].as_array().unwrap().iter().enumerate() {
            if call.get("out").is_none() || call["out"] == undefined() {
                continue;
            }
            if r.call(call, &format!("{file}: {name}: call {i}")) {
                made += 1;
            } else {
                skipped.push(call["fn"].as_str().unwrap().to_owned());
            }
        }
    }
    skipped.sort();
    skipped.dedup();
    (made, skipped)
}

#[test]
fn the_recorded_sessions_translate_as_the_typescript_does() {
    let (made, skipped) = replay("fixtures", false);
    assert!(made > 2000, "{made} calls");
    assert_eq!(skipped, Vec::<String>::new());
}

#[test]
fn a_state_rebuilt_from_the_thread_before_any_line_goes_on_as_the_live_one_does() {
    let (made, _) = replay("fixtures", true);
    assert!(made > 2000, "{made} calls");
}

#[test]
fn the_translators_cases() {
    let (made, skipped) = replay("translate", false);
    assert!(made > 300, "{made} calls");
    assert_eq!(skipped, Vec::<String>::new());
}

#[test]
fn an_acp_agents_lines_decode_and_translate_as_the_typescript_does() {
    let (made, skipped) = replay("acp-map", false);
    assert!(made > 300, "{made} calls");
    assert_eq!(skipped, Vec::<String>::new());
}

#[test]
fn the_launchs_cases() {
    let (made, skipped) = replay("launch", false);
    assert!(made >= 12, "{made} calls");
    assert_eq!(skipped, Vec::<String>::new());
}

#[test]
fn the_requests_cases() {
    let (made, skipped) = replay("requests", false);
    assert!(made > 40, "{made} calls");
    assert_eq!(skipped, Vec::<String>::new());
}

#[test]
fn the_servers_and_specs_cases() {
    let (a, skipped) = replay("servers", false);
    assert_eq!(skipped, Vec::<String>::new());
    let (b, skipped) = replay("spec", false);
    assert_eq!(skipped, vec!["spec.defaultSpec".to_owned()]);
    assert!(a + b > 60, "{} calls", a + b);
}

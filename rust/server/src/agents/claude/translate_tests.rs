use super::super::requests::{ASK_USER, EXIT_PLAN, Prompt, request_for};
use super::*;
use crate::testing::{Snapshot, plain, scenarios};

const AT: &str = "2026-11-01T00:00:00.000Z";

/// What a recorded session answered to a request, as the board has it.
fn resolution(request: &Value, response: &Value) -> Value {
    let allow = response["behavior"] == "allow";
    let mut out = json!({});
    give(&mut out, "message", response["message"].as_str().filter(|_| !allow));
    if request["type"] == "question" {
        if !allow {
            out["outcome"] = json!("cancel");
            return out;
        }
        let given = &response["updatedInput"]["answers"];
        let mut answers = json!({});
        for q in request["questions"].as_array().unwrap() {
            let found = given.get(text(q, "question")).or_else(|| given.get(text(q, "id")));
            if let Some(found) = found {
                answers[text(q, "id")] = if found.is_string() { json!([found]) } else { found.clone() };
            }
        }
        return json!({"outcome": "answer", "answers": answers});
    }
    if !allow {
        out["outcome"] = json!("deny");
        return out;
    }
    out["outcome"] = json!("allow");
    let mode = response["updatedPermissions"].as_array().into_iter().flatten().find(|u| u["type"] == "setMode").and_then(|u| u["mode"].as_str());
    let mode = mode.filter(|_| request["type"] == "plan");
    give(&mut out, "permission_mode", mode.map(|m| if m == "acceptEdits" { "accept_edits" } else { m }));
    out
}

struct Replay {
    snapshot: Snapshot,
    effects: Vec<Effect>,
    warnings: Vec<(&'static str, String)>,
}

fn replay(session: &[Value], asks_all: bool, rebuild_at: Option<usize>) -> Replay {
    let mut state = State::default();
    let mut out = Replay { snapshot: Snapshot::default(), effects: vec![], warnings: vec![] };
    let (mut write_no, mut turn, mut stopping) = (0, false, false);
    for (i, entry) in session.iter().enumerate() {
        if rebuild_at == Some(i) {
            let items: Vec<_> = out.snapshot.items.iter().map(|x| (x, out.snapshot.metas.get(text(x, "id")))).collect();
            state = State::from_items(&items, out.snapshot.requests.clone());
        }
        let msg = &entry["msg"];
        let board = |state: &mut State, event: Value, snapshot: &mut Snapshot| {
            state.observe([&event], &Default::default());
            snapshot.apply(&[event]);
        };
        match text(entry, "dir") {
            "spawn" => stopping &= entry["run"].as_i64().unwrap_or(1) <= 1,
            "in" if msg["type"] == "user" => {
                let said: String = blocks(msg).iter().filter_map(|b| b["text"].as_str()).collect();
                if said != "/compact" {
                    write_no += 1;
                    let mut item = json!({"id": format!("legacy:{write_no}"), "type": "user_message", "text": said, "created_at": AT});
                    give(&mut item, "steered", turn.then_some(true));
                    board(&mut state, json!({"type": "item.added", "item": item}), &mut out.snapshot);
                }
                turn = true;
            }
            "in" if msg["request"]["subtype"] == "interrupt" => stopping = true,
            "in" if msg["type"] == "control_response" => {
                let id = &msg["response"]["request_id"];
                let response = &msg["response"]["response"];
                if let Some(r) = out.snapshot.requests.iter().find(|r| r["id"] == *id).filter(|_| response["behavior"].is_string()).cloned() {
                    let event = json!({"type": "request.resolved", "request_id": id, "resolution": resolution(&r, response)});
                    board(&mut state, event, &mut out.snapshot);
                }
            }
            "out" => {
                let line = entry["line"].as_str().map_or_else(|| msg.to_string(), str::to_owned);
                let Ok(line) = decode(&line) else { continue };
                if line["request"]["subtype"] == "can_use_tool" {
                    let tool = text(&line["request"], "tool_name");
                    if !asks_all && tool != ASK_USER && tool != EXIT_PLAN {
                        continue;
                    }
                    write_no += 1;
                    let prompt = Prompt {
                        id: text(&line, "request_id").into(),
                        tool_name: tool.into(),
                        input: line["request"]["input"].clone(),
                        tool_use_id: string(&line["request"], "tool_use_id"),
                        created_at: Some(AT.into()),
                        ..Prompt::default()
                    };
                    let (request, warnings) = request_for(&mut state, &prompt);
                    out.warnings.extend(warnings);
                    if let Some(request) = request {
                        board(&mut state, json!({"type": "request.opened", "request": request}), &mut out.snapshot);
                    }
                    continue;
                }
                write_no += 1;
                let ends = line["type"] == "result";
                let made = translate(&mut state, &line, &Ctx { write_no, at: AT.into(), stopping: ends && stopping, ..Ctx::default() });
                out.snapshot.write(&made.written);
                out.effects.extend(made.effects);
                out.warnings.extend(made.warnings);
                if ends {
                    (turn, stopping) = (false, false);
                }
            }
            _ => {}
        }
    }
    out
}

#[test]
fn the_recorded_sessions_make_their_threads() {
    let all = scenarios("claude");
    assert_eq!(all.len(), 22);
    let code = |i: &Value| i["code"].as_str().filter(|_| i["type"] == "notice").map(str::to_owned);
    for s in all {
        let asks = s.fixture["permissions"] == "ask";
        let live = replay(&s.session, asks, None);
        let own = |c: &str| matches!(c, "session.new" | "rewind" | "hook" | "retry");
        let want: Vec<Value> = s
            .expected
            .items
            .iter()
            .filter(|i| !code(i).is_some_and(|c| own(&c)) && !(i["type"] == "user_message" && i["text"] == "/compact"))
            .map(plain)
            .collect();
        let got: Vec<Value> = live.snapshot.items.iter().filter(|i| code(i).is_none() || i["level"] == "warning").map(plain).collect();
        assert_eq!(got, want, "{}: items", s.name);
        let bare = |r: &Value| {
            let mut r = plain(r);
            r.as_object_mut().unwrap().remove("id");
            r
        };
        let requests = |all: &[Value]| all.iter().map(bare).collect::<Vec<_>>();
        assert_eq!(requests(&live.snapshot.requests), requests(&s.expected.requests), "{}: requests", s.name);
        assert_eq!(live.warnings, [], "{}: warnings", s.name);
        // Wherever the server starts again, the rest is read the same.
        for at in 0..s.session.len() {
            assert_eq!(replay(&s.session, asks, Some(at)).snapshot, live.snapshot, "{}@{at}", s.name);
        }
        if s.name == "plain-reply" {
            let told: String = live.effects.iter().filter_map(|e| if let Effect::PreviewText(t) = e { Some(t.as_str()) } else { None }).collect();
            let reply = live.snapshot.items.iter().find(|i| i["type"] == "assistant_message").unwrap();
            assert_eq!(told, text(reply, "text"));
            assert!(live.effects.contains(&Effect::TurnEnded { error: None, interrupted: false, usage_limit: false }));
        }
    }
}

fn run(lines: &[Value]) -> Replay {
    let session: Vec<Value> = lines.iter().map(|l| json!({"dir": "out", "msg": l})).collect();
    replay(&session, true, None)
}
fn said(blocks: Value) -> Value {
    json!({"type": "assistant", "session_id": "s", "message": {"content": blocks}})
}
fn answered(id: &str, content: &str) -> Value {
    json!({"type": "user", "session_id": "s", "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": content}]}})
}

#[test]
fn a_result_may_come_before_its_call() {
    let bash = said(json!([{"type": "tool_use", "id": "c", "name": "Bash", "input": {"command": "ls"}}]));
    let out = run(&[answered("c", "a.txt"), bash.clone(), bash]);
    let calls: Vec<_> = out.snapshot.items.iter().map(|i| (text(i, "id"), text(i, "status"))).collect();
    assert_eq!(calls, [("c", "completed"), ("legacy:3:0", "running")]);
    assert_eq!(out.snapshot.items[0]["result"]["content"], "a.txt");
    assert_eq!(out.warnings.iter().map(|w| w.0).collect::<Vec<_>>(), ["duplicate_call"]);
}

#[test]
fn a_prompt_finds_its_call_when_that_comes() {
    let ask = json!({"type": "control_request", "request_id": "r", "request": {"subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": "c", "input": {"command": "b"}}});
    let bash = |command: &str| said(json!([{"type": "tool_use", "id": "c", "name": "Bash", "input": {"command": command}}]));
    let out = run(&[bash("a"), answered("c", "done"), ask, bash("b")]);
    assert_eq!(out.snapshot.requests[0]["tool_call_id"], "legacy:4:0");
}

#[test]
fn a_background_agent_goes_on_after_its_call() {
    let task = |sub: &str, more: Value| {
        let mut line = json!({"type": "system", "subtype": sub, "task_id": "t", "tool_use_id": "c"});
        line.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        line
    };
    let call = said(json!([{"type": "tool_use", "id": "c", "name": "Agent", "input": {"description": "Look", "prompt": "p"}}]));
    let start = task("task_started", json!({"task_type": "local_agent", "is_backgrounded": true, "subagent_type": "Explore"}));
    let end = task("task_notification", json!({"status": "completed", "summary": "Found it", "usage": {"tool_uses": 3}}));
    let out = run(&[call, start.clone(), end.clone()]);
    let agent = &out.snapshot.items[0];
    let want = json!({"status": "completed", "background": true, "agent_type": "Explore", "tool_uses": 3, "summary": "Found it", "ended_at": AT});
    assert_eq!((text(agent, "status"), text(agent, "title"), &agent["subagent"]), ("completed", "Look", &want));
    assert_eq!(out.snapshot.metas["c"].subagent_task.as_deref(), Some("t"));
}

#[test]
fn a_turn_ends_with_what_it_came_to() {
    let failed = run(&[json!({"type": "result", "subtype": "error_during_execution", "is_error": true, "errors": ["no", "way"], "num_turns": 2})]);
    assert_eq!(failed.effects, [Effect::TurnEnded { error: Some("no\nway".into()), interrupted: false, usage_limit: false }]);
    let item = &failed.snapshot.items[0];
    assert_eq!((item["ok"].clone(), text(item, "error")), (json!(false), "error_during_execution"));
    let ended = json!({"type": "result", "subtype": "success", "result": "All done", "duration_ms": 12});
    let out = run(&[said(json!([{"type": "text", "text": "All done"}])), ended.clone(), ended]);
    let kinds: Vec<_> = out.snapshot.items.iter().map(|i| text(i, "type")).collect();
    assert_eq!(kinds, ["assistant_message", "turn_result", "assistant_message", "turn_result"]);
    assert!(is_foreign_result(&json!({"origin": {"kind": "task-notification"}, "num_turns": 0}), false, false));
    assert!(is_foreign_result(&json!({"user_message_uuids": ["x"]}), true, true) && !is_foreign_result(&json!({}), true, true));
    assert_eq!(turn_cost(&json!({"total_cost_usd": 0.5, "session_id": "s", "modelUsage": {"m": 1}})), Some((0.5, Some("s"), true)));
}

#[test]
fn lines_that_are_not_for_the_thread_are_told_apart() {
    assert_eq!(decode("hello"), Err(Problem::NotJson));
    // One with a text cut in the middle of an emoji still ends the turn.
    assert_eq!(decode(r#"{"type":"result","result":"cut \ud83d"}"#).unwrap()["result"], "cut \u{fffd}");
    assert_eq!(decode(r#"{"method":"x"}"#), Err(Problem::Codex));
    assert_eq!(decode(r#"{"type":"system","subtype":"status"}"#), Err(Problem::Ignored));
    assert_eq!(decode(r#"{"type":"system","subtype":"new"}"#), Err(Problem::Unknown("system/new".into())));
    assert_eq!(decode(r#"{"type":"assistant","message":{}}"#), Err(Problem::Malformed("assistant/".into())));
}

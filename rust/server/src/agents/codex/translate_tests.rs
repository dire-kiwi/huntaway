use std::collections::HashMap;

use super::super::items::display_command;
use super::super::requests::{Class, classify, request_id};
use super::*;
use crate::agents::claude::requests::{CODEX_QUESTIONS, Prompt, request_for};
use crate::agents::claude::state::State as Calls;
use crate::testing::{Scenario, Snapshot, scenarios};

const AT: &str = "2026-11-01T00:00:00.000Z";

enum Step {
    Spawn { compact: bool },
    User(String),
    Interrupt,
    Answer { id: String, result: Value },
    Request(Value),
    Line(Line),
}

fn steps(s: &Scenario) -> Vec<Step> {
    let mut items: HashMap<String, Value> = HashMap::new();
    let mut out = vec![];
    for (i, entry) in s.session.iter().enumerate() {
        let (dir, msg) = (text_of(entry, "dir"), &entry["msg"]);
        let method = msg["method"].as_str();
        match (dir, method) {
            ("spawn", _) => {
                let mut rest = s.session[i + 1..].iter();
                let starts =
                    |e: &&Value| e["dir"] == "spawn" || (e["dir"] == "in" && ["turn/start", "thread/compact/start"].contains(&text_of(&e["msg"], "method")));
                out.push(Step::Spawn { compact: rest.find(starts).is_some_and(|e| e["msg"]["method"] == "thread/compact/start") });
            }
            ("in", Some("turn/start" | "turn/steer")) => {
                out.push(Step::User(list(&msg["params"]["input"]).iter().map(|b| text_of(b, "text")).collect()));
            }
            ("in", Some("turn/interrupt")) => out.push(Step::Interrupt),
            ("in", None) if msg.get("id").is_some() => out.push(Step::Answer { id: request_id(&msg["id"]), result: msg["result"].clone() }),
            ("out", None) => {
                if let Some(id) = msg["result"]["thread"]["id"].as_str().filter(|_| !msg["result"]["turn"].is_object()) {
                    let params = json!({"thread": {"id": id}, "opened": true});
                    out.push(Step::Line(Line::Said { method: "thread/started".into(), params, at_ms: None }));
                }
            }
            ("out", Some(method)) => {
                let item = &msg["params"]["item"];
                if method == "item/started" {
                    items.insert(text_of(item, "id").into(), item.clone());
                }
                if msg.get("id").is_some() {
                    let mut asked = msg.clone();
                    asked["item"] = items.get(text_of(&msg["params"], "itemId")).cloned().unwrap_or_default();
                    out.push(Step::Request(asked));
                } else if let Ok(line) = decode(&msg.to_string()) {
                    out.push(Step::Line(line));
                }
            }
            _ => {}
        }
    }
    out
}

fn resolution(request: &Value, result: &Value) -> Value {
    let ok = result["decision"] == "accept" || !result["answers"].is_null();
    if request["type"] != "question" {
        return json!({"outcome": if ok { "allow" } else { "deny" }});
    }
    if !ok {
        return json!({"outcome": "cancel"});
    }
    let mut answers = json!({});
    for id in list(&request["questions"]).iter().map(|q| text_of(q, "id")) {
        answers[id] = list(&result["answers"][id]["answers"]).into();
    }
    json!({"outcome": "answer", "answers": answers})
}

/// What the board makes of a run's lines.
#[derive(Default)]
pub struct Replay {
    state: State,
    pub snapshot: Snapshot,
    pub effects: Vec<Effect>,
    ctx: Ctx,
    turn: bool,
}
impl Replay {
    fn board(&mut self, event: Value) {
        self.state.observe([&event]);
        self.snapshot.apply(&[event]);
    }
    fn number(&mut self) -> String {
        self.ctx.write_no += 1;
        write_id(self.ctx.write_no)
    }
    /// Takes in lines of an adapter's.
    pub fn said(&mut self, lines: &[Value]) {
        self.ctx.at = AT.into();
        lines.iter().for_each(|l| self.line(&decode(&l.to_string()).unwrap()));
    }
    fn line(&mut self, line: &Line) {
        if line.numbered() {
            self.ctx.write_no += 1;
        }
        let made = translate(&mut self.state, line, &self.ctx);
        self.snapshot.write(&made.written);
        for effect in made.effects {
            match &effect {
                Effect::SessionStarted(id) => self.ctx.session = Some(id.clone()),
                Effect::Notice { text, .. } => {
                    let item = json!({"id": self.number(), "type": "notice", "level": "warning", "text": text, "created_at": AT});
                    self.board(json!({"type": "item.added", "item": item}));
                }
                Effect::TurnEnded { .. } => (self.ctx.saw_result, self.ctx.stopping) = (true, false),
                _ => {}
            }
            self.effects.push(effect);
        }
    }
    fn take(&mut self, step: &Step, asks: bool) {
        match step {
            Step::Spawn { compact } => (self.ctx.compact, self.ctx.stopping, self.ctx.saw_result) = (*compact, false, false),
            Step::User(text) => {
                let mut item = json!({"id": self.number(), "type": "user_message", "text": text, "created_at": AT});
                give(&mut item, "steered", self.turn.then_some(true));
                self.board(json!({"type": "item.added", "item": item}));
                self.turn = true;
            }
            Step::Interrupt => self.ctx.stopping = true,
            Step::Answer { id, result } => {
                if let Some(request) = self.snapshot.requests.iter().find(|r| r["id"] == *id) {
                    let resolution = resolution(request, result);
                    self.board(json!({"type": "request.resolved", "request_id": id, "resolution": resolution}));
                }
            }
            Step::Request(asked) => {
                let Class::Prompt { tool, input, tool_use_id, .. } = classify(asked) else { return };
                if !(tool == CODEX_QUESTIONS || (asks && ["Bash", "ApplyPatch"].contains(&tool.as_str()))) {
                    return;
                }
                self.ctx.write_no += 1;
                let items: Vec<_> = self.snapshot.items.iter().map(|i| (i, None)).collect();
                let mut calls = Calls::from_items(&items, self.snapshot.requests.clone());
                let prompt = Prompt { id: request_id(&asked["id"]), tool_name: tool, input, tool_use_id, created_at: Some(AT.into()), ..Prompt::default() };
                if let (Some(request), _) = request_for(&mut calls, &prompt) {
                    self.board(json!({"type": "request.opened", "request": request}));
                }
            }
            Step::Line(line) => {
                if let Line::Said { method, params, .. } = line {
                    if params["opened"] == true && self.ctx.session.is_some() {
                        return;
                    }
                    if method == "turn/completed" && params["threadId"].as_str() == self.ctx.session.as_deref() {
                        self.turn = false;
                    }
                }
                self.line(line);
            }
        }
    }
}
fn replay(steps: &[Step], asks: bool, rebuild_at: Option<usize>) -> Replay {
    let mut out = Replay { ctx: Ctx { at: AT.into(), ..Ctx::default() }, ..Replay::default() };
    for (i, step) in steps.iter().enumerate() {
        if rebuild_at == Some(i) {
            out.state = State::from_items(&out.snapshot.items);
        }
        out.take(step, asks);
    }
    out
}

/// What of an item the recordings and a replay have in common.
fn shape(i: &Value) -> Value {
    let mut out = json!({"type": i["type"]});
    let mut also = |keys: &[&str]| keys.iter().for_each(|k| give(&mut out, k, i.get(*k).cloned()));
    match text_of(i, "type") {
        "user_message" => also(&["text", "steered"]),
        "assistant_message" | "reasoning" => also(&["text"]),
        "notice" => also(&["level"]),
        "turn_result" => also(&["ok", "interrupted"]),
        "compaction" => {}
        _ => {
            also(&["kind", "status", "command", "path", "query", "url", "server", "todos"]);
            if let Some(changes) = i["changes"].as_array() {
                out["changes"] = changes.iter().map(|c| format!("{} {}", text_of(c, "op"), text_of(c, "path"))).collect();
            }
            if i["kind"] != "edit" && i["status"] != "denied" {
                give(&mut out, "result", i["result"].get("content").cloned());
            }
            give(&mut out, "subagent", i["subagent"].get("status").cloned());
        }
    }
    give(&mut out, "child", (!i["parent_id"].is_null()).then_some(true));
    out
}
fn theirs(s: &Snapshot) -> Vec<Value> {
    let left_out = |i: &&Value| {
        (i["type"] == "notice" && ["session.new", "rewind"].contains(&text_of(i, "code")))
            || (i["type"] == "user_message" && i["text"] == "/compact")
            || (i["type"] == "tool_call" && i["name"] == CODEX_QUESTIONS)
    };
    let one = |i: &Value| {
        let mut out = shape(i);
        if i["kind"] == "app" {
            out["kind"] = json!("other");
        }
        if i["command"].is_string() {
            out["command"] = json!(display_command(text_of(&i["input"], "command")));
        }
        out
    };
    s.items.iter().filter(|i| !left_out(i)).map(one).collect()
}
fn ours(s: &Snapshot, plan: bool) -> Vec<Value> {
    const COLLAB: [&str; 7] = ["wait", "sendInput", "followupTask", "sendMessage", "resumeAgent", "closeAgent", "interruptAgent"];
    let last = s.items.len() - 1;
    let left_out = |n: usize, i: &Value| {
        (i["kind"] == "other" && COLLAB.contains(&text_of(i, "name")))
            || (plan && ((i["type"] == "user_message" && n > 0) || (i["type"] == "turn_result" && n < last)))
    };
    s.items.iter().enumerate().filter(|(n, i)| !left_out(*n, i)).map(|(_, i)| shape(i)).collect()
}

#[test]
fn the_recorded_sessions_make_their_threads() {
    let all = scenarios("codex");
    assert_eq!(all.len(), 20);
    for s in all {
        let (steps, asks) = (steps(&s), s.fixture["permissions"] == "ask");
        let live = replay(&steps, asks, None);
        assert_eq!(ours(&live.snapshot, s.name == "plan"), theirs(&s.expected), "{}: items", s.name);
        let bare = |r: &&Value| json!([r["type"], r["kind"], r["resolution"]["outcome"], r["resolution"]["answers"]]);
        let want: Vec<Value> = s.expected.requests.iter().filter(|r| r["type"] != "plan").map(|r| bare(&r)).collect();
        assert_eq!(live.snapshot.requests.iter().map(|r| bare(&r)).collect::<Vec<_>>(), want, "{}: requests", s.name);
        // Wherever the server starts again, the rest is read the same.
        for at in 0..steps.len() {
            assert_eq!(replay(&steps, asks, Some(at)).snapshot, live.snapshot, "{}@{at}", s.name);
        }
        let ended: Vec<&Effect> = live.effects.iter().filter(|e| matches!(e, Effect::TurnEnded { .. })).collect();
        if s.name == "plain-reply" {
            assert_eq!(ended, [&Effect::TurnEnded { error: None, interrupted: false, usage_limit: false }]);
            assert_eq!(live.effects.iter().filter(|e| matches!(e, Effect::SessionStarted(_))).count(), 1);
            assert!(live.effects.iter().any(|e| matches!(e, Effect::PreviewText(_))));
        }
        if s.name == "interrupt" {
            assert_eq!(ended, [&Effect::TurnEnded { error: Some("The turn was interrupted".into()), interrupted: true, usage_limit: false }]);
        }
    }
}

fn said(method: &str, params: Value) -> Line {
    decode(&json!({"method": method, "params": params}).to_string()).unwrap()
}
fn run(lines: &[Line]) -> Replay {
    let mut out = Replay { ctx: Ctx { at: AT.into(), session: Some("s".into()), ..Ctx::default() }, ..Replay::default() };
    lines.iter().for_each(|l| out.line(l));
    out
}

#[test]
fn a_subagent_has_a_card_of_its_own() {
    let spawn = json!({"id": "x", "type": "collabAgentToolCall", "tool": "spawnAgent", "status": "completed", "senderThreadId": "s",
        "receiverThreadIds": ["a"], "prompt": "Look around", "model": "m"});
    let says = json!({"id": "i", "type": "agentMessage", "text": "Here"});
    let out = run(&[
        said("item/completed", json!({"threadId": "s", "item": spawn})),
        said("item/completed", json!({"threadId": "a", "item": says})),
        said("turn/completed", json!({"threadId": "a", "turn": {"status": "failed", "error": {"message": "no"}}})),
    ]);
    let (card, inside) = (&out.snapshot.items[0], &out.snapshot.items[1]);
    assert_eq!((text_of(card, "id"), text_of(card, "status"), text_of(card, "title")), ("codex-agent-a", "completed", "Look around"));
    assert_eq!(card["subagent"], json!({"status": "failed", "background": true, "model": "m", "ended_at": AT, "summary": "no"}));
    assert_eq!((inside["parent_id"].clone(), out.snapshot.metas["codex-agent-a"].subagent_task.as_deref()), (json!("codex-agent-a"), Some("a")));
    let end = Effect::SubagentEnded { call: "codex-agent-a".into(), status: "failed", summary: Some("no".into()) };
    assert_eq!(out.effects, [end]);
}

#[test]
fn a_plan_is_one_todo_list_and_a_turns_end_cancels_what_runs() {
    let plan = |status: &str| said("turn/plan/updated", json!({"threadId": "s", "turnId": "t", "plan": [{"step": "One", "status": status}]}));
    let command = json!({"id": "c", "type": "commandExecution", "command": "ls"});
    let out = run(&[
        plan("inProgress"),
        plan("completed"),
        said("item/started", json!({"threadId": "s", "item": command})),
        said("turn/completed", json!({"threadId": "s", "turn": {"status": "failed", "error": {"codexErrorInfo": "usageLimitExceeded", "message": "out"}}})),
    ]);
    let seen: Vec<_> = out.snapshot.items.iter().map(|i| (text_of(i, "id"), i["todos"][0]["status"].as_str(), i["status"].as_str())).collect();
    assert_eq!(seen, [("plan-s-t", Some("completed"), Some("completed")), ("c", None, Some("cancelled")), ("legacy:1", None, None)]);
    assert_eq!(out.effects.last(), Some(&Effect::TurnEnded { error: Some("out".into()), interrupted: false, usage_limit: true }));
}

#[test]
fn lines_are_told_apart() {
    assert_eq!(decode("x"), Err(Problem::NotJson));
    let cut = decode(r#"{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"u","status":"failed","error":{"message":"cut \ud83d"}}}}"#);
    assert!(cut.unwrap().numbered());
    assert_eq!(decode(r#"{"id":1,"result":{}}"#), Err(Problem::Ignored));
    assert_eq!(decode(r#"{"method":"new/thing"}"#), Err(Problem::Unknown("new/thing".into())));
    assert_eq!(decode(r#"{"method":"serverRequest/resolved"}"#), Err(Problem::Malformed("serverRequest/resolved".into())));
    assert_eq!(decode(r#"{"type":"user","isReplay":true,"uuid":"u"}"#), Ok(Line::Echo(Some("u".into()))));
    assert_eq!(decode(r#"{"method":"huntaway/boardTools","params":{"dynamic":false}}"#), Ok(Line::BoardTools(Some(false))));
    assert!(matches!(decode(r#"{"id":"a","method":"item/tool/call"}"#), Ok(Line::Request(_))));
}

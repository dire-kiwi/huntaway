//! A stand-in `codex app-server` for test servers and tests (`HUNTAWAY_CODEX_BIN`, `--codex-bin`):
//! packages/testing/bin/fake-codex.ts ported to Rust (R9.5), the same lines on stdout and in its log, so the Rust host
//! is tested without Node. The TypeScript's comment at the top says what it does; in short:
//!
//! Started as `fake-codex [-c key=value …] app-server`, it speaks the app-server's JSON lines (no `jsonrpc` field) on
//! stdin and stdout, and exits when its stdin ends. It answers `initialize`, `skills/extraRoots/set`, `thread/start`
//! (`thread/started`), `thread/resume`, `thread/revert`, `turn/start`, `turn/steer`, `turn/interrupt`,
//! `thread/compact/start`, and the queries `model/list`, `skills/list`, `account/rateLimits/read` and `config/read`.
//! A turn's markers: `fake-ask-permission`, `fake-question`, `fake-board-call <tool> <JSON>`, `fake-until-interrupted`,
//! `fake-usage-limit`, `fake-commit` (or "Fix them, then commit"), and merges with `FAKE_CODEX_MERGE=pr` and
//! `FAKE_CODEX_GH`. Its knobs: `FAKE_CODEX_LOG`, `_TEXT`, `_MODEL`, `_MODELS`, `_SLEEP`, `_NO_DYNAMIC_TOOLS`.
//!
//! All of it is ported. Where Node's own words would show (a gh that can't be started), it says the error as Rust has
//! it.

use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use huntaway_testing::{
    Held, Loop, field, hex, log, number, parse, parse_object, pieces, send, str_of,
};
use regex::Regex;
use serde_json::{Map, Value, json};

const LOG: &str = "FAKE_CODEX_LOG";

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn cwd() -> String {
    std::env::current_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_default()
}

/// The answer the fake waits for, by request id.
enum Slot {
    Waiting,
    Answered(Value),
    /// The turn was interrupted first.
    Dropped,
}

struct Turn {
    id: String,
    steered: Vec<String>,
    interrupted: bool,
}

#[derive(Default)]
struct State {
    thread: String,
    next_request: i64,
    waiting: Vec<(i64, Slot)>,
    turn: Option<Turn>,
    turns: u64,
}

impl State {
    fn interrupted(&self) -> bool {
        self.turn.as_ref().is_some_and(|t| t.interrupted)
    }
}

type L = Loop<State>;

fn model() -> String {
    env("FAKE_CODEX_MODEL").unwrap_or_else(|| "gpt-fake".into())
}

fn models() -> Value {
    if let Some(file) = env("FAKE_CODEX_MODELS") {
        let text = std::fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("fake-codex: FAKE_CODEX_MODELS {file}: {e}"));
        return parse(&text)
            .unwrap_or_else(|| panic!("fake-codex: FAKE_CODEX_MODELS {file} isn't JSON"));
    }
    let efforts: Vec<Value> = ["low", "medium", "high"]
        .iter()
        .map(|e| json!({ "reasoningEffort": e, "description": e }))
        .collect();
    json!([
        {
            "id": "gpt-fake",
            "model": "gpt-fake",
            "displayName": "GPT Fake",
            "description": "Most capable model for hard work.",
            "isDefault": true,
            "hidden": false,
            "supportedReasoningEfforts": efforts,
            "defaultReasoningEffort": "medium",
        },
        {
            "id": "gpt-fake-mini",
            "model": "gpt-fake-mini",
            "displayName": "GPT Fake Mini",
            "description": "Fast and affordable model for easier tasks.",
            "isDefault": false,
            "hidden": false,
            "supportedReasoningEfforts": efforts,
            "defaultReasoningEffort": "low",
        },
    ])
}

/// `{ ...a, ...b }`: b's members over a's, a member a has keeping its place.
fn spread(a: &Value, b: Value) -> Value {
    let mut out = a.as_object().cloned().unwrap_or_default();
    if let Value::Object(b) = b {
        for (k, v) in b {
            out.insert(k, v);
        }
    }
    Value::Object(out)
}

/// `{ threadId, turnId: turn?.id, item }`, the turn's id left out with no turn.
fn item(st: &State, method: &str, it: &Value) {
    let mut params = Map::new();
    params.insert("threadId".into(), json!(st.thread));
    if let Some(t) = &st.turn {
        params.insert("turnId".into(), json!(t.id));
    }
    params.insert("item".into(), it.clone());
    send(&json!({ "method": method, "params": params }));
}

/// Asks the adapter `method` and waits for its answer, or for the turn's interruption (None).
fn ask<'a>(
    l: &'a L,
    mut held: Held<'a, State>,
    method: &str,
    params: Value,
) -> (Held<'a, State>, Option<Value>) {
    let id = 1000 + held.next_request;
    held.next_request += 1;
    held.waiting.push((id, Slot::Waiting));
    send(&json!({ "id": id, "method": method, "params": params }));
    loop {
        let at = held.waiting.iter().position(|(i, _)| *i == id);
        match at.map(|at| &held.waiting[at].1) {
            Some(Slot::Waiting) => held = l.wait(held, None),
            Some(_) => {
                let (_, slot) = held.waiting.remove(at.unwrap_or_default());
                return (
                    held,
                    if let Slot::Answered(v) = slot {
                        Some(v)
                    } else {
                        None
                    },
                );
            }
            None => return (held, None),
        }
    }
}

/// Waits `seconds`, or until the turn is interrupted.
fn pause<'a>(l: &'a L, mut held: Held<'a, State>, seconds: f64) -> Held<'a, State> {
    let due = Instant::now() + Duration::from_secs_f64(seconds.max(0.0));
    loop {
        if held.interrupted() {
            return held;
        }
        let left = due.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return held;
        }
        held = l.wait(held, Some(left));
    }
}

fn contents_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::Array(items)) => items
            .iter()
            .map(|c| str_of(field(Some(c), "text")))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn run_turn<'a>(l: &'a Arc<L>, mut held: Held<'a, State>, id: String, text: String) {
    held.turn = Some(Turn {
        id: id.clone(),
        steered: vec![],
        interrupted: false,
    });
    let thread = held.thread.clone();
    let p = json!({ "threadId": thread });
    send(
        &json!({ "method": "turn/started", "params": spread(&p, json!({ "turn": { "id": id, "status": "inProgress", "items": [] } })) }),
    );
    let mut said: Vec<String> = vec![];
    if text.contains("fake-ask-permission") {
        let cmd = json!({ "type": "commandExecution", "id": format!("cmd-{}", hex()), "command": "/bin/bash -lc 'echo fake'", "cwd": cwd(), "status": "inProgress" });
        item(&held, "item/started", &cmd);
        let (h, a) = ask(
            l,
            held,
            "item/commandExecution/requestApproval",
            spread(
                &p,
                json!({ "turnId": id, "itemId": cmd["id"], "command": cmd["command"], "cwd": cmd["cwd"] }),
            ),
        );
        held = h;
        let mut decision = str_of(field(field(a.as_ref(), "result"), "decision"));
        if decision.is_empty() {
            decision = "cancel".into();
        }
        said.push(format!("permission Bash: {decision}"));
        let ok = decision == "accept" || decision == "acceptForSession";
        if !held.interrupted() {
            let done = spread(
                &cmd,
                json!({ "status": if ok { "completed" } else { "declined" }, "aggregatedOutput": if ok { "fake\n" } else { "" }, "exitCode": if ok { json!(0) } else { Value::Null } }),
            );
            item(&held, "item/completed", &done);
        }
    }
    if text.contains("fake-question") && !held.interrupted() {
        let questions = json!([{ "id": "q1", "header": "Pick", "question": "Which one?", "isOther": false, "isSecret": false, "options": [{ "label": "A" }, { "label": "B" }] }]);
        let (h, a) = ask(
            l,
            held,
            "item/tool/requestUserInput",
            spread(
                &p,
                json!({ "turnId": id, "itemId": format!("q-{}", hex()), "questions": questions }),
            ),
        );
        held = h;
        let answers = field(field(a.as_ref(), "result"), "answers")
            .cloned()
            .unwrap_or(Value::Null);
        said.push(format!("question: {answers}"));
    }
    let call_line = Regex::new(r"fake-board-call (\S+)(?: (.*))?$").expect("the pattern");
    for line in text.split('\n') {
        let Some(m) = call_line.captures(line.trim()) else {
            continue;
        };
        if held.interrupted() {
            continue;
        }
        let tool = m.get(1).map_or("", |g| g.as_str()).to_owned();
        let args = match parse(m.get(2).map_or("{}", |g| g.as_str())) {
            None | Some(Value::Null) => json!({}),
            Some(v) => v,
        };
        let call = json!({ "type": "dynamicToolCall", "id": format!("call-{}", hex()), "namespace": "huntaway", "tool": tool, "arguments": args, "status": "inProgress" });
        item(&held, "item/started", &call);
        let (h, a) = ask(
            l,
            held,
            "item/tool/call",
            spread(
                &p,
                json!({ "turnId": id, "callId": call["id"], "namespace": "huntaway", "tool": tool, "arguments": args }),
            ),
        );
        held = h;
        let result = field(a.as_ref(), "result");
        let content = field(result, "contentItems");
        said.push(format!("board {tool}: {}", contents_text(content)));
        if !held.interrupted() {
            let success = field(result, "success") != Some(&Value::Bool(false));
            let done = spread(
                &call,
                json!({ "status": "completed", "contentItems": content.cloned().unwrap_or(json!([])), "success": success }),
            );
            item(&held, "item/completed", &done);
        }
    }
    if (text.contains("fake-commit") || text.contains("Fix them, then commit"))
        && !held.interrupted()
    {
        let made = Command::new("git")
            .args([
                "-c",
                "user.name=fake",
                "-c",
                "user.email=fake@example.com",
                "commit",
                "-q",
                "--allow-empty",
                "--no-verify",
                "-m",
                "fake work",
            ])
            .output();
        said.push(match made {
            Ok(o) if o.status.success() => "committed fake work".into(),
            Ok(o) => format!(
                "couldn't commit: {}",
                String::from_utf8_lossy(&o.stderr)
                    .trim()
                    .chars()
                    .take(200)
                    .collect::<String>()
            ),
            Err(e) => format!(
                "couldn't commit: {}",
                e.to_string().chars().take(200).collect::<String>()
            ),
        });
    }
    let merging = Regex::new(r"Merge branch `([^`]+)` into")
        .expect("the pattern")
        .captures(&text)
        .and_then(|c| c.get(1))
        .map(|g| g.as_str().to_owned());
    if let Some(branch) = merging.filter(|_| {
        env("FAKE_CODEX_MERGE").as_deref() == Some("pr")
            && text.contains("The user moved this task to \"Ready for merge\".")
            && !text.contains("Do not merge yet")
    }) {
        let gh = env("FAKE_CODEX_GH").filter(|g| !g.is_empty());
        let merged = gh.map(|gh| {
            Command::new(gh)
                .args(["pr", "merge", &branch, "--squash"])
                .output()
        });
        let ok = matches!(&merged, Some(Ok(o)) if o.status.success());
        said.push(match &merged {
            None => "couldn't merge: no fake gh".into(),
            Some(Ok(o)) if o.status.success() => format!("merged {branch}"),
            Some(Ok(o)) => format!("couldn't merge: {}", String::from_utf8_lossy(&o.stderr)),
            Some(Err(e)) => format!("couldn't merge: {e}"),
        });
        if let Some(task) = env("HUNTAWAY_TASK_ID").filter(|_| ok && !held.interrupted()) {
            let args = json!({ "task_id": task, "status": "done" });
            let call = json!({ "type": "dynamicToolCall", "id": format!("call-{}", hex()), "namespace": "huntaway", "tool": "update_task", "arguments": args, "status": "inProgress" });
            item(&held, "item/started", &call);
            let (h, a) = ask(
                l,
                held,
                "item/tool/call",
                spread(
                    &p,
                    json!({ "turnId": id, "callId": call["id"], "namespace": "huntaway", "tool": "update_task", "arguments": args }),
                ),
            );
            held = h;
            if !held.interrupted() {
                let content = field(field(a.as_ref(), "result"), "contentItems")
                    .cloned()
                    .unwrap_or(json!([]));
                let done = spread(
                    &call,
                    json!({ "status": "completed", "contentItems": content, "success": true }),
                );
                item(&held, "item/completed", &done);
            }
        }
    }
    if text.contains("fake-until-interrupted") {
        while !held.interrupted() {
            held = pause(l, held, 3600.0);
        }
    }
    let sleep = number(&env("FAKE_CODEX_SLEEP").unwrap_or_else(|| "0".into()));
    if sleep > 0.0 && !held.interrupted() {
        held = pause(l, held, sleep);
    }
    let interrupted = held.interrupted();
    if !interrupted && !text.contains("fake-usage-limit") {
        let steered = held
            .turn
            .as_ref()
            .map(|t| t.steered.clone())
            .unwrap_or_default();
        let mut lines = vec![env("FAKE_CODEX_TEXT").unwrap_or_else(|| "Done.".into())];
        lines.extend(steered.iter().map(|s| format!("steered: {s}")));
        lines.extend(said);
        let reply = lines.join("\n");
        let msg = json!({ "type": "agentMessage", "id": format!("msg-{}", hex()), "text": "" });
        item(&held, "item/started", &msg);
        for delta in pieces(&reply) {
            send(
                &json!({ "method": "item/agentMessage/delta", "params": spread(&p, json!({ "turnId": id, "itemId": msg["id"], "delta": delta })) }),
            );
        }
        item(
            &held,
            "item/completed",
            &spread(&msg, json!({ "text": reply })),
        );
    }
    let total = json!({ "totalTokens": 1200, "inputTokens": 1000, "cachedInputTokens": 0, "outputTokens": 200, "reasoningOutputTokens": 0 });
    send(
        &json!({ "method": "thread/tokenUsage/updated", "params": spread(&p, json!({ "turnId": id, "tokenUsage": { "total": total, "last": total, "modelContextWindow": 200000 } })) }),
    );
    let status = if interrupted {
        "interrupted"
    } else if text.contains("fake-usage-limit") {
        "failed"
    } else {
        "completed"
    };
    let error = if status == "failed" {
        json!({ "message": "You've hit your usage limit.", "codexErrorInfo": "usageLimitExceeded" })
    } else {
        Value::Null
    };
    held.turn = None;
    send(
        &json!({ "method": "turn/completed", "params": spread(&p, json!({ "turn": { "id": id, "status": status, "items": [], "error": error } })) }),
    );
    l.end(held);
}

fn compact(st: &mut State) {
    st.turns += 1;
    let id = format!("turn-{}", st.turns);
    let p = json!({ "threadId": st.thread });
    send(
        &json!({ "method": "turn/started", "params": spread(&p, json!({ "turn": { "id": id, "status": "inProgress", "items": [] } })) }),
    );
    let it = json!({ "type": "contextCompaction", "id": format!("compact-{}", hex()) });
    send(
        &json!({ "method": "item/started", "params": spread(&p, json!({ "turnId": id, "item": it })) }),
    );
    send(
        &json!({ "method": "item/completed", "params": spread(&p, json!({ "turnId": id, "item": it })) }),
    );
    send(
        &json!({ "method": "turn/completed", "params": spread(&p, json!({ "turn": { "id": id, "status": "completed", "items": [], "error": null } })) }),
    );
    send(&json!({ "method": "thread/compacted", "params": spread(&p, json!({ "turnId": id })) }));
}

fn text_of(params: Option<&Value>) -> String {
    match field(params, "input") {
        Some(Value::Array(blocks)) => blocks
            .iter()
            .map(|b| str_of(field(Some(b), "text")))
            .collect(),
        _ => String::new(),
    }
}

fn handle<'a>(l: &'a Arc<L>, mut held: Held<'a, State>, m: Map<String, Value>) -> Held<'a, State> {
    let id = m.get("id").cloned();
    let method = str_of(m.get("method"));
    let params = m.get("params");
    let result = |r: Value| send(&json!({ "id": id, "result": r }));
    let error = |message: String, code: i64| {
        send(&json!({ "id": id, "error": { "code": code, "message": message } }))
    };
    if method.is_empty() && id.as_ref().is_some_and(Value::is_number) {
        let n = id.as_ref().and_then(Value::as_i64);
        if let Some((_, slot)) = held.waiting.iter_mut().find(|(i, _)| Some(*i) == n) {
            *slot = Slot::Answered(Value::Object(m.clone()));
            return l.wake(held);
        }
        return held;
    }
    if id.is_none() {
        return held; // A notification (`initialized`).
    }
    match method.as_str() {
        "initialize" => result(json!({ "userAgent": "fake-codex/0.0.0" })),
        "skills/extraRoots/set" | "thread/revert" => result(json!({})),
        "thread/start" => {
            if field(params, "dynamicTools").is_some()
                && env("FAKE_CODEX_NO_DYNAMIC_TOOLS").as_deref() == Some("1")
            {
                error(
                    "thread/start.dynamicTools requires experimentalApi capability".into(),
                    -32600,
                );
                return held;
            }
            held.thread = format!("thread-{}", hex());
            let mut model_name = str_of(field(params, "model"));
            if model_name.is_empty() {
                model_name = model();
            }
            result(json!({ "thread": { "id": held.thread }, "model": model_name }));
            send(
                &json!({ "method": "thread/started", "params": { "thread": { "id": held.thread, "preview": "" } } }),
            );
        }
        "thread/resume" => {
            held.thread = str_of(field(params, "threadId"));
            let mut model_name = str_of(field(params, "model"));
            if model_name.is_empty() {
                model_name = model();
            }
            result(json!({ "thread": { "id": held.thread }, "model": model_name }));
        }
        "turn/start" => {
            held.turns += 1;
            let turn_id = format!("turn-{}", held.turns);
            result(json!({ "turn": { "id": turn_id, "status": "inProgress", "items": [] } }));
            let text = text_of(params);
            return l.start_turn(held, move |l, held| run_turn(l, held, turn_id, text));
        }
        "turn/steer" => {
            let expected = field(params, "expectedTurnId").cloned();
            let text = text_of(params);
            match held.turn.as_mut() {
                Some(t) if expected.as_ref() == Some(&json!(t.id)) => {
                    t.steered.push(text);
                    let turn_id = t.id.clone();
                    result(json!({ "turnId": turn_id }));
                }
                _ => error("no active turn to steer".into(), -32600),
            }
        }
        "turn/interrupt" => {
            result(json!({}));
            if held.turn.is_some() {
                if let Some(t) = held.turn.as_mut() {
                    t.interrupted = true;
                }
                let thread = held.thread.clone();
                for (request, slot) in held.waiting.iter_mut() {
                    if matches!(slot, Slot::Waiting) {
                        send(
                            &json!({ "method": "serverRequest/resolved", "params": { "threadId": thread, "requestId": request } }),
                        );
                        *slot = Slot::Dropped;
                    }
                }
                return l.wake(held);
            }
        }
        "thread/compact/start" => {
            result(json!({}));
            compact(&mut held);
        }
        "model/list" => result(json!({ "data": models(), "nextCursor": null })),
        "skills/list" => result(json!({
            "data": [{ "cwd": cwd(), "skills": [{ "name": "fake-skill", "description": "A skill.", "shortDescription": "Fake", "enabled": true }], "errors": [] }],
        })),
        "account/rateLimits/read" => result(json!({
            "rateLimits": {
                "primary": { "usedPercent": 12, "windowDurationMins": 300, "resetsAt": 1_800_000_000_i64 },
                "secondary": { "usedPercent": 40, "windowDurationMins": 10080, "resetsAt": 1_800_400_000_i64 },
                "planType": "plus",
            },
        })),
        "config/read" => result(json!({ "config": { "mcp_servers": {} }, "origins": {} })),
        _ => error(format!("unknown method {method}"), -32601),
    }
    held
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    log(
        LOG,
        &json!({ "start": { "args": args, "cwd": cwd(), "codex_home": env("CODEX_HOME") } }),
    );
    let l = Loop::new(State::default());
    huntaway_testing::lines(|line| {
        let Some(m) = parse_object(line) else {
            return;
        };
        log(LOG, &Value::Object(m.clone()));
        let held = l.hold();
        drop(handle(&l, held, m));
    });
    // Its stdin ended: it exits, once what it wrote is out.
    huntaway_testing::exit(0)
}

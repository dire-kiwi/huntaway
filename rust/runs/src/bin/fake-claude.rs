//! A stand-in `claude` for tests: packages/testing/bin/fake-claude.ts ported to Rust (HE-141, R3.1), line for line in
//! what it prints, so the Rust host's tests drive runs without a model or Node. Its comment at the top says what it
//! does; in short:
//!
//! An agent run (`-p --output-format stream-json`) reads its first prompt, prints a system init, one assistant message
//! and a `result`. With stream-json input it then waits, as Claude Code does, for more: each further user message is
//! echoed (`isReplay`) and answered by a turn of its own, and it exits once its input ends. With text input it exits
//! after the result. Title generation (`--output-format json` / `text`) prints the title. Each call appends a JSON line
//! to `$HUNTAWAY_FAKE_CLAUDE_LOG`, if set. The knobs are the TypeScript's `HUNTAWAY_FAKE_CLAUDE_*` (SLEEP, TEXT, RESULT,
//! EXIT, TITLE, LIMIT, USAGE, WINDOW, COST, LOGIN, SESSIONS, STREAM_SLEEP, MERGE, GH), and so are the prompt markers:
//! `fake-ask-permission`, `-question`, `-plan`, `-mail`, `-event`, `-sign-ins` (with `--permission-prompt-tool
//! stdio`), `fake-board-call <tool> <JSON>` (through an `initialize` that registered the in-process "huntaway" server),
//! reviews (`fake-review-fixes`, `-once`), `fake-commit`, merges, `/compact`, `fake-subagent`, `fake-skill-fork`,
//! `fake-until-interrupted`, `fake-dev-server` (with `stop_task`), `out-of-usage`, `on-extra-usage` and `fake-a2ui`
//! (`-choice`, `-modal`, and a click's `a2ui-action`).
//!
//! Not ported: `fake-quiz` (HE-128's learning quiz, fake-quiz.ts), which comes with the learning area. A Google tool's
//! MCP call (`fake-ask-mail`, `-event`) has no 30-second timeout here.

use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use serde_json::{Map, Value, json};

/// A JSON number as JavaScript writes it: whole numbers without a fraction, NaN and the infinities as null.
fn num(n: f64) -> Value {
    if !n.is_finite() {
        Value::Null
    } else if n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15 {
        json!(n as i64)
    } else {
        json!(n)
    }
}

/// JavaScript's `Number(text)`: trimmed, "" is 0, anything else that isn't a number is NaN.
fn number(text: &str) -> f64 {
    let t = text.trim();
    if t.is_empty() {
        return 0.0;
    }
    t.parse().unwrap_or(f64::NAN)
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn hex(n: usize) -> String {
    uuid::Uuid::new_v4().simple().to_string()[..n].to_owned()
}

fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn field<'a>(v: Option<&'a Value>, name: &str) -> Option<&'a Value> {
    v?.as_object()?.get(name)
}

fn str_of(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").to_owned()
}

/// JavaScript's `String(value)` for a JSON value (`undefined` for none).
fn js_string(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(_)) => "[object Object]".into(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| match x {
                Value::Null => String::new(),
                other => js_string(Some(other)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(other) => other.to_string(),
    }
}

/// `JSON.stringify(value ?? null)`.
fn stringify(v: Option<&Value>) -> String {
    v.cloned().unwrap_or(Value::Null).to_string()
}

fn parse(line: &str) -> Option<Value> {
    serde_json::from_str(line.trim()).ok()
}

fn take_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn emit(v: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

fn exit(code: i32) -> ! {
    let _ = std::io::stdout().flush();
    std::process::exit(code)
}

fn sleep_secs(seconds: f64) {
    if seconds.is_finite() && seconds > 0.0 {
        std::thread::sleep(Duration::from_secs_f64(seconds));
    }
}

/// stdin as lines, read as they arrive (on a thread of its own).
struct Input {
    rx: Receiver<Option<String>>,
    lines: VecDeque<String>,
    ended: bool,
}

impl Input {
    fn new() -> Input {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin().lock();
            loop {
                let mut line = String::new();
                match stdin.read_line(&mut line) {
                    Ok(0) | Err(_) => {
                        let _ = tx.send(None);
                        return;
                    }
                    Ok(_) => {
                        if tx.send(Some(line)).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        Input {
            rx,
            lines: VecDeque::new(),
            ended: false,
        }
    }

    fn got(&mut self, m: Option<String>) {
        match m {
            Some(line) => self.lines.push_back(line),
            None => self.ended = true,
        }
    }

    /// Whether anything is waiting within `seconds`.
    fn ready(&mut self, seconds: f64) -> bool {
        if !self.lines.is_empty() || self.ended {
            return true;
        }
        match self.rx.recv_timeout(Duration::from_secs_f64(seconds)) {
            Ok(m) => self.got(m),
            Err(RecvTimeoutError::Disconnected) => self.ended = true,
            Err(RecvTimeoutError::Timeout) => {}
        }
        !self.lines.is_empty() || self.ended
    }

    /// The next line (with its newline), "" at the end of input.
    fn line(&mut self) -> String {
        while self.lines.is_empty() && !self.ended {
            match self.rx.recv() {
                Ok(m) => self.got(m),
                Err(_) => self.ended = true,
            }
        }
        self.lines.pop_front().unwrap_or_default()
    }

    /// The lines already here, without waiting for more.
    fn waiting(&mut self) -> Vec<String> {
        while let Ok(m) = self.rx.try_recv() {
            self.got(m);
        }
        self.lines.drain(..).collect()
    }

    /// Everything up to the end of input.
    fn all(&mut self) -> String {
        while !self.ended {
            match self.rx.recv() {
                Ok(m) => self.got(m),
                Err(_) => self.ended = true,
            }
        }
        self.lines.drain(..).collect()
    }
}

/// The pids of the background shells (`fake-dev-server`), for the SIGTERM handler; 0 is a free slot.
static SHELL_PIDS: [AtomicI32; 16] = [const { AtomicI32::new(0) }; 16];

extern "C" fn on_term(_: libc::c_int) {
    // Claude Code stops its background shells as it exits on a TERM.
    for slot in &SHELL_PIDS {
        let pid = slot.load(Ordering::Relaxed);
        if pid > 0 {
            // SAFETY: kill and _exit are async-signal-safe.
            unsafe { libc::kill(-pid, libc::SIGTERM) };
        }
    }
    unsafe { libc::_exit(143) };
}

/// A user message's text.
fn text_of(m: &Value) -> String {
    match field(field(Some(m), "message"), "content") {
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| b.is_object())
            .map(|b| str_of(b.get("text")))
            .collect::<Vec<_>>()
            .join("\n"),
        other => js_string(other),
    }
}

/// `{...m, isReplay: true, session_id}`.
fn replay(m: &Value, session: &str) -> Value {
    let mut o = m.as_object().cloned().unwrap_or_default();
    o.insert("isReplay".into(), json!(true));
    o.insert("session_id".into(), json!(session));
    Value::Object(o)
}

const SIGN_INS_ASK: &str = r#"{"space":"a1b2c3d4e5","space_name":"Research","browser":"chromium","browser_label":"Chromium","profile":"Default","profile_label":"Work","sites":["github.com","figma.com"],"offered":[{"site":"github.com","cookie_count":9,"storage_count":2,"identity_provider":false},{"site":"figma.com","cookie_count":4,"storage_count":0,"identity_provider":false},{"site":"google.com","cookie_count":6,"storage_count":3,"identity_provider":true}],"not_found":["nothere.com"]}"#;

fn google_ask(marker: &str) -> Option<(&'static str, Value)> {
    match marker {
        "fake-ask-mail" => Some((
            "send_gmail_message",
            json!({"to": "kim@example.com", "subject": "Invoice 4411",
                   "body": "Hi Kim,\n\nInvoice 4411 is paid: the money went out this morning.\n\nThanks",
                   "body_format": "plain"}),
        )),
        "fake-ask-event" => Some((
            "manage_event",
            json!({"action": "create", "summary": "1:1 with Sam", "start_time": "2026-11-16T14:00:00",
                   "end_time": "2026-11-16T14:30:00", "timezone": "Pacific/Auckland",
                   "attendees": ["sam@example.com"], "location": "Queen St",
                   "description": "Catch up on the budget."}),
        )),
        _ => None,
    }
}

const FAKE_A2UI_FORM: &str = "Here's a form:\n<a2ui>\nsurface(\"fake-form\")\n$/form/title = \"A title\"\nsave = Button(Text(\"Save\"), variant=\"primary\", action=Event(\"save\", {title: $/form/title}))\nskip = Button(Text(\"Skip\"), action=Event(\"skip\"))\nroot = Card(Column([Text(\"**Name the task**\"), TextField(\"Title\", $/form/title), Row([save, skip])]))\n</a2ui>\nPick one.";
const FAKE_A2UI_CHOICE: &str = "Which way?\n<a2ui>\nsurface(\"fake-choice\")\nroot = Choice(\"Which approach should I take?\", [{label: \"Small change\", value: \"small\"}, {label: \"Rewrite\", value: \"rewrite\"}], event=\"approach\")\n</a2ui>";
const FAKE_A2UI_MODAL: &str = "Open it:\n<a2ui>\nsurface(\"fake-modal\")\n$/note = \"\"\nopen = Button(Text(\"Details\"), action=Event(\"open\"))\nsave = Button(Text(\"Save note\"), variant=\"primary\", action=Event(\"note\", {note: $/note}))\nroot = Modal(open, Column([TextField(\"Note\", $/note), save]))\n</a2ui>";

fn fake_a2ui_reply(text: &str) -> String {
    if text.contains("fake-a2ui-choice") {
        FAKE_A2UI_CHOICE.into()
    } else if text.contains("fake-a2ui-modal") {
        FAKE_A2UI_MODAL.into()
    } else {
        FAKE_A2UI_FORM.into()
    }
}

fn fake_a2ui_done(action: &str) -> String {
    let parsed: Value = serde_json::from_str(action).unwrap_or(json!({}));
    let surface = parsed
        .get("surfaceId")
        .and_then(Value::as_str)
        .unwrap_or("fake-form");
    // `JSON.stringify({ name, context })`, an undefined one left out.
    let mut o = Map::new();
    for key in ["name", "context"] {
        if let Some(v) = parsed.get(key) {
            o.insert(key.into(), v.clone());
        }
    }
    let said = Value::Object(o)
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!(
        "Done.\n<a2ui>\nsurface({}, update=true)\nroot = Card(Text(\"Got {said}\"))\n</a2ui>",
        json!(surface)
    )
}

/// The line after the first "```a2ui-action\n" that is followed by "\n```" (`/```a2ui-action\n(.*)\n```/`).
fn clicked(text: &str) -> Option<String> {
    const MARK: &str = "```a2ui-action\n";
    let mut from = 0;
    while let Some(at) = text[from..].find(MARK) {
        let start = from + at + MARK.len();
        let rest = &text[start..];
        let end = rest.find('\n').unwrap_or(rest.len());
        if rest[end..].starts_with("\n```") {
            return Some(rest[..end].to_owned());
        }
        from = from + at + 1;
    }
    None
}

/// `/Merge branch `([^`]+)` into `([^`]+)`/`.
fn merge_asked(text: &str) -> Option<(String, String)> {
    const MARK: &str = "Merge branch `";
    let mut from = 0;
    while let Some(at) = text[from..].find(MARK) {
        let start = from + at + MARK.len();
        let rest = &text[start..];
        if let Some(b) = rest.find('`')
            && b > 0
            && let Some(after) = rest[b..].strip_prefix("` into `")
            && let Some(e) = after.find('`')
            && e > 0
        {
            return Some((rest[..b].to_owned(), after[..e].to_owned()));
        }
        from = from + at + 1;
    }
    None
}

/// "6:30pm", as Claude Code says when a limit resets.
fn clock(seconds: i64) -> String {
    use chrono::{Local, TimeZone, Timelike};
    let Some(d) = Local.timestamp_opt(seconds, 0).single() else {
        return String::new();
    };
    let h = d.hour();
    let hours = if h % 12 == 0 { 12 } else { h % 12 };
    format!(
        "{hours}:{:02}{}",
        d.minute(),
        if h < 12 { "am" } else { "pm" }
    )
}

fn now() -> f64 {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    ms as f64 / 1000.0
}

fn read_json_file(path: &std::path::Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

struct Fake {
    args: Vec<String>,
    stdin: Input,
    stream_input: bool,
    sdk_servers: Vec<String>,
    session: String,
    model: String,
    steered: Vec<String>,
    answers: Vec<String>,
    slept: VecDeque<Value>,
    rpc: i64,
    /// Background shells by task id, each leading a session of its own.
    shells: Vec<(String, i32)>,
    log: Option<String>,
}

impl Fake {
    fn opt(&self, name: &str) -> Option<String> {
        let at = self.args.iter().position(|a| a == name)?;
        self.args.get(at + 1).cloned()
    }

    fn beside(&self, name: &str) -> std::path::PathBuf {
        let base = match &self.log {
            Some(log) => std::path::PathBuf::from(log),
            None => std::env::current_dir().unwrap_or_default().join("x"),
        };
        base.parent()
            .unwrap_or(std::path::Path::new("."))
            .join(name)
    }

    fn read_prompt(&mut self) -> String {
        // stream-json input is one JSON line per message; text input is all of stdin.
        if !self.stdin.ready(10.0) {
            return String::new();
        }
        if !self.stream_input {
            return self.stdin.all();
        }
        let mut line = self.stdin.line();
        let mut m = parse(&line);
        // An `initialize` ahead of the prompt, answered as Claude Code does.
        while field(m.as_ref(), "type").and_then(Value::as_str) == Some("control_request") {
            let req = field(m.as_ref(), "request");
            let request_id = field(m.as_ref(), "request_id")
                .cloned()
                .unwrap_or(Value::Null);
            if field(req, "subtype").and_then(Value::as_str) == Some("initialize") {
                if let Some(Value::Array(servers)) = field(req, "sdkMcpServers") {
                    self.sdk_servers
                        .extend(servers.iter().map(|s| js_string(Some(s))));
                }
                emit(
                    json!({"type": "control_response", "response": {"subtype": "success", "request_id": request_id, "response": {"commands": []}}}),
                );
            } else {
                emit(
                    json!({"type": "control_response", "response": {"subtype": "error", "request_id": request_id, "error": "unsupported"}}),
                );
            }
            line = self.stdin.line();
            m = parse(&line);
        }
        match (&m, field(field(m.as_ref(), "message"), "content")) {
            (Some(m), Some(_)) => text_of(m),
            _ => line.trim().to_owned(),
        }
    }

    /// A user message taken in: echoed back as Claude Code does, and answered in the reply.
    fn take_in(&mut self, m: &Value) {
        emit(replay(m, &self.session));
        let text = match field(field(Some(m), "message"), "content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(blocks)) => blocks
                .iter()
                .filter(|b| b.is_object())
                .map(|b| str_of(b.get("text")))
                .collect::<Vec<_>>()
                .join(" "),
            _ => String::new(),
        };
        self.steered.push(text);
    }

    /// The control response to our request `ask`, taking in messages sent meanwhile; an interrupt cancels it and ends
    /// the turn.
    fn await_response(&mut self, ask: &str) -> Value {
        loop {
            let line = self.stdin.line();
            if line.is_empty() {
                exit(1);
            }
            let Some(m) = parse(&line).filter(Value::is_object) else {
                continue;
            };
            let kind = m.get("type").and_then(Value::as_str);
            let response = m.get("response");
            if kind == Some("control_response")
                && field(response, "request_id").and_then(Value::as_str) == Some(ask)
                && response.is_some_and(Value::is_object)
            {
                return response.cloned().unwrap_or(Value::Null);
            }
            if kind == Some("control_request")
                && field(m.get("request"), "subtype").and_then(Value::as_str) == Some("interrupt")
            {
                emit(json!({"type": "control_cancel_request", "request_id": ask}));
                emit(
                    json!({"type": "control_response", "response": {"subtype": "success", "request_id": m.get("request_id").cloned().unwrap_or(Value::Null), "response": {}}}),
                );
                emit(
                    json!({"type": "result", "subtype": "error_during_execution", "is_error": true, "result": "interrupted",
                            "session_id": self.session, "duration_ms": 1, "num_turns": 1, "total_cost_usd": 0}),
                );
                // Read to the end of the input.
                while !self.stdin.line().is_empty() {}
                exit(0);
            }
            if kind == Some("user") {
                self.take_in(&m);
            }
        }
    }

    fn say(&self, content: Value, parent: Option<&str>) {
        emit(
            json!({"type": "assistant", "session_id": self.session, "uuid": uuid(), "parent_tool_use_id": parent,
                    "message": {"id": format!("msg_{}", hex(32)), "role": "assistant", "model": self.model, "content": content}}),
        );
    }

    fn tool_result(&self, id: &str, content: &str, parent: Option<&str>, is_error: Option<bool>) {
        let mut block = json!({"type": "tool_result", "tool_use_id": id, "content": content});
        if let Some(e) = is_error {
            block["is_error"] = json!(e);
        }
        emit(
            json!({"type": "user", "session_id": self.session, "uuid": uuid(), "parent_tool_use_id": parent,
                    "message": {"role": "user", "content": [block]}}),
        );
    }

    /// Runs `tool` of MCP server `server` with `input`, as Claude Code runs a tool once it's allowed: the server as the
    /// run's --mcp-config gives it, over stdio, its answer's text. None when the config has no such server.
    fn call_mcp(&self, server: &str, tool: &str, input: &Value) -> Option<String> {
        let path = self.opt("--mcp-config")?;
        let config = parse(&std::fs::read_to_string(path).ok()?);
        let s = field(field(config.as_ref(), "mcpServers"), server);
        let command = str_of(field(s, "command"));
        if command.is_empty() {
            return None;
        }
        let lines = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                   "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "fake-claude", "version": "0"}}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": tool, "arguments": input}}),
        ];
        let args: Vec<String> = match field(s, "args") {
            Some(Value::Array(a)) => a.iter().map(|v| str_of(Some(v))).collect(),
            _ => vec![],
        };
        let mut cmd = Command::new(&command);
        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(Value::Object(own)) = field(s, "env") {
            for (k, v) in own {
                cmd.env(k, str_of(Some(v)));
            }
        }
        let mut child = cmd.spawn().ok()?;
        if let Some(mut pipe) = child.stdin.take() {
            let text: String = lines
                .iter()
                .map(|l| l.to_string())
                .collect::<Vec<_>>()
                .join("\n")
                + "\n";
            let _ = pipe.write_all(text.as_bytes());
        }
        let out = child.wait_with_output().ok()?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let answer = stdout
            .split('\n')
            .filter_map(parse)
            .find(|m| m.get("id") == Some(&json!(2)));
        if let Some(error) = field(answer.as_ref(), "error") {
            return Some(format!("error: {}", str_of(error.get("message"))));
        }
        let content = match field(field(answer.as_ref(), "result"), "content") {
            Some(Value::Array(a)) => a.iter().map(|c| str_of(c.get("text"))).collect::<Vec<_>>(),
            _ => vec![],
        };
        Some(content.join("\n"))
    }

    fn ask_permissions(&mut self, text: &str) {
        let markers: Vec<&str> = if self.opt("--permission-prompt-tool").as_deref() == Some("stdio")
        {
            [
                "fake-ask-permission",
                "fake-ask-question",
                "fake-ask-plan",
                "fake-ask-sign-ins",
                "fake-ask-mail",
                "fake-ask-event",
            ]
            .into_iter()
            .filter(|m| text.contains(m))
            .collect()
        } else {
            vec![]
        };
        for marker in markers {
            // Asked as Claude Code asks with --permission-prompt-tool stdio: the call, then a control request for it.
            let mut name = "Bash".to_owned();
            let mut tool_input = json!({"command": "echo fake", "description": "Say fake"});
            match marker {
                "fake-ask-question" => {
                    name = "AskUserQuestion".into();
                    tool_input = json!({"questions": [{"question": "Which one?", "header": "Pick", "multiSelect": false,
                                                        "options": [{"label": "a"}, {"label": "b"}]}]});
                }
                "fake-ask-plan" => {
                    name = "ExitPlanMode".into();
                    tool_input = json!({"plan": "# Plan: fake things\n\n1. Do a fake thing"});
                }
                "fake-ask-sign-ins" => {
                    name = "mcp__spaces__space_request_sign_ins".into();
                    tool_input = serde_json::from_str(SIGN_INS_ASK).unwrap_or(Value::Null);
                }
                _ => {}
            }
            let google = google_ask(marker);
            if let Some((tool, input)) = &google {
                name = format!("mcp__google__{tool}");
                tool_input = input.clone();
            }
            let tool = format!("toolu_{}", hex(12));
            let ask = uuid();
            self.say(
                json!([{"type": "tool_use", "id": tool, "name": name, "input": tool_input}]),
                None,
            );
            emit(json!({"type": "control_request", "request_id": ask,
                        "request": {"subtype": "can_use_tool", "tool_name": name, "input": tool_input, "tool_use_id": tool, "permission_suggestions": []}}));
            let r = self.await_response(&ask);
            let answer = match r.get("response") {
                Some(v @ Value::Object(_)) => v.clone(),
                _ => {
                    json!({"behavior": "deny", "message": r.get("error").cloned().unwrap_or(json!("error"))})
                }
            };
            let allowed = answer.get("behavior") == Some(&json!("allow"));
            let mut said = format!(
                "permission {name}: {}",
                if allowed {
                    "allow".to_owned()
                } else {
                    format!("deny: {}", js_string(answer.get("message")))
                }
            );
            if allowed && name == "AskUserQuestion" {
                said += &format!(
                    " {}",
                    stringify(field(answer.get("updatedInput"), "answers"))
                );
            }
            if allowed
                && let Some(p) = answer.get("updatedPermissions")
                && !p.is_null()
            {
                said += &format!(" {p}");
            }
            // A Google tool runs with the input it was allowed with.
            let updated = answer.get("updatedInput").cloned();
            let ran = match (&google, allowed) {
                (Some((tool, _)), true) => {
                    self.call_mcp("google", tool, updated.as_ref().unwrap_or(&tool_input))
                }
                _ => None,
            };
            if allowed && google.is_some() {
                said += &format!(
                    " {}{}",
                    stringify(updated.as_ref()),
                    ran.as_ref().map(|r| format!(" → {r}")).unwrap_or_default()
                );
            }
            if allowed && marker == "fake-ask-sign-ins" {
                said += &format!(" sites={}", stringify(field(updated.as_ref(), "sites")));
            }
            self.answers.push(said);
            let content = if allowed {
                ran.unwrap_or_else(|| "fake".into())
            } else {
                js_string(answer.get("message"))
            };
            self.tool_result(&tool, &content, None, Some(!allowed));
        }
    }

    fn call_board(&mut self, text: &str) {
        // Board tool calls, through the in-process server the run registered: "fake-board-call <tool> <JSON>" lines.
        for raw in text.split('\n') {
            let line = raw.strip_suffix('\r').unwrap_or(raw).trim();
            let Some(after) = line.strip_prefix("fake-board-call ") else {
                continue;
            };
            let after = after.trim();
            let (name, rest) = match after.find(char::is_whitespace) {
                None => (after, ""),
                Some(i) => (&after[..i], after[i..].trim()),
            };
            let args = if rest.is_empty() {
                Some(json!({}))
            } else {
                parse(rest)
            };
            self.call_tool(name, args);
        }
    }

    /// A reviewer's verdict: `submit_review` before it replies.
    fn review(&mut self, text: &str) {
        if !text.starts_with("Review the work on task") {
            return;
        }
        let recheck = text.contains("The previous review found these serious issues");
        let fixes = if text.contains("fake-review-fixes-once") {
            !recheck
        } else {
            text.contains("fake-review-fixes")
        };
        let args = if fixes {
            json!({"verdict": "needs_fixes", "summary": "Fake review: one thing to fix.",
                   "serious_issues": ["fake issue: the fake reviewer wants a fix (fake-review-fixes)"], "minor_issues": []})
        } else {
            json!({"verdict": "pass",
                   "summary": if recheck { "Fake review: the issues are fixed." } else { "Fake review: looks good." },
                   "serious_issues": [], "minor_issues": []})
        };
        self.call_tool("submit_review", Some(args));
    }

    /// An empty commit in the working directory, for a task's run asked to make one or to fix a review's issues.
    fn commit(&mut self, text: &str) {
        if text.starts_with("Review the work on task")
            || text.starts_with("Summarise the changes made")
        {
            return;
        }
        if !text.contains("fake-commit") && !text.contains("Fix them, then commit") {
            return;
        }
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
            .stdin(Stdio::null())
            .output();
        self.answers.push(match made {
            Ok(o) if o.status.success() => "committed fake work".into(),
            Ok(o) => format!(
                "couldn't commit: {}",
                take_chars(String::from_utf8_lossy(&o.stderr).trim(), 200)
            ),
            Err(e) => format!("couldn't commit: {e}"),
        });
    }

    /// git in the run's folder: whether it worked, and what it printed.
    fn git_in(args: &[&str]) -> (bool, String) {
        let r = Command::new("git")
            .args(["-c", "user.name=fake", "-c", "user.email=fake@example.com"])
            .args(args)
            .stdin(Stdio::null())
            .output();
        match r {
            Ok(o) => {
                let out = format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                );
                (o.status.success(), take_chars(out.trim(), 300))
            }
            Err(e) => (false, e.to_string()),
        }
    }

    /// The merge: asked to merge (not the summary for an approval), the branch is merged into its base as
    /// `HUNTAWAY_FAKE_CLAUDE_MERGE` says, then `update_task` says it's done.
    fn merge(&mut self, text: &str) {
        let how = env("HUNTAWAY_FAKE_CLAUDE_MERGE").unwrap_or_default();
        if how.is_empty()
            || !text.starts_with("The user moved this task to \"Ready for merge\".")
            || text.contains("Do not merge yet")
        {
            return;
        }
        let asked = merge_asked(text);
        let Some((branch, base)) = asked.filter(|_| how != "refuse") else {
            self.answers.push("not merged (fake)".into());
            return;
        };
        let merged = if how == "pr" {
            // The fake GitHub's pull request of the branch, with the fake gh; never the machine's gh.
            let fake_gh = env("HUNTAWAY_FAKE_CLAUDE_GH").unwrap_or_default();
            if fake_gh.is_empty() {
                (false, "no fake gh (HUNTAWAY_FAKE_CLAUDE_GH)".to_owned())
            } else {
                match Command::new(&fake_gh)
                    .args(["pr", "merge", &branch, "--squash"])
                    .stdin(Stdio::null())
                    .output()
                {
                    Ok(o) => (
                        o.status.success(),
                        take_chars(
                            format!(
                                "{}{}",
                                String::from_utf8_lossy(&o.stdout),
                                String::from_utf8_lossy(&o.stderr)
                            )
                            .trim(),
                            300,
                        ),
                    ),
                    Err(e) => (false, e.to_string()),
                }
            }
        } else {
            // Its base moved on to the branch (a fast-forward), in the repository and, with a remote, there too.
            let remote = Self::git_in(&["config", &format!("branch.{base}.remote")]).1;
            let to = if remote.is_empty() { "." } else { &remote };
            Self::git_in(&[
                "push",
                "--quiet",
                "--no-verify",
                to,
                &format!("HEAD:refs/heads/{base}"),
            ])
        };
        self.answers.push(if merged.0 {
            format!("merged {branch} into {base}")
        } else {
            format!("couldn't merge: {}", merged.1)
        });
        if merged.0
            && let Some(task) = env("HUNTAWAY_TASK_ID")
        {
            self.call_tool(
                "update_task",
                Some(json!({"task_id": task, "status": "done"})),
            );
        }
    }

    /// Calls a tool of the in-process board server, waiting for its answer: what it returned goes in the reply.
    fn call_tool(&mut self, name: &str, args: Option<Value>) {
        if !self.sdk_servers.iter().any(|s| s == "huntaway") {
            self.answers
                .push(format!("board {name}: no in-process board server"));
            return;
        }
        let tool = format!("toolu_{}", hex(12));
        let ask = uuid();
        self.rpc += 1;
        let mut call =
            json!({"type": "tool_use", "id": tool, "name": format!("mcp__huntaway__{name}")});
        let mut params = json!({"name": name});
        if let Some(a) = &args {
            call["input"] = a.clone();
            params["arguments"] = a.clone();
        }
        params["_meta"] = json!({"claudecode/toolUseId": tool, "progressToken": self.rpc});
        self.say(json!([call]), None);
        emit(json!({"type": "control_request", "request_id": ask,
                    "request": {"subtype": "mcp_message", "server_name": "huntaway",
                                "message": {"jsonrpc": "2.0", "id": self.rpc, "method": "tools/call", "params": params}}}));
        let response = self.await_response(&ask);
        let r = field(field(Some(&response), "response"), "mcp_response");
        let res = field(r, "result");
        let said = if field(r, "id") == Some(&json!(self.rpc)) {
            match field(res, "content") {
                Some(Value::Array(a)) => a
                    .iter()
                    .filter(|c| c.is_object())
                    .map(|c| str_of(c.get("text")))
                    .collect::<Vec<_>>()
                    .join(" "),
                _ => String::new(),
            }
        } else {
            format!("wrong JSON-RPC id {}", stringify(field(r, "id")))
        };
        let words = said.split_whitespace().collect::<Vec<_>>().join(" ");
        self.answers
            .push(format!("board {name}: {}", take_chars(&words, 300)));
        let is_error = field(res, "isError") == Some(&json!(true));
        self.tool_result(&tool, &said, None, Some(is_error));
    }

    fn subagent(&self) {
        // A subagent (the Task tool), which reads a file, then ends; its call's result is what it found.
        let call = format!("toolu_{}", hex(12));
        let read = format!("toolu_{}", hex(12));
        self.say(
            json!([{"type": "tool_use", "id": call, "name": "Task",
                    "input": {"description": "Look around", "prompt": "Read the README", "subagent_type": "general-purpose"}}]),
            None,
        );
        emit(
            json!({"type": "system", "subtype": "task_started", "task_id": format!("job_{call}"), "tool_use_id": call,
                    "description": "Look around", "session_id": self.session}),
        );
        self.say(
            json!([{"type": "tool_use", "id": read, "name": "Read", "input": {"file_path": "README.md"}}]),
            Some(&call),
        );
        self.tool_result(&read, "# Readme", Some(&call), None);
        emit(
            json!({"type": "system", "subtype": "task_notification", "task_id": format!("job_{call}"), "tool_use_id": call,
                    "status": "completed", "session_id": self.session}),
        );
        self.tool_result(&call, "It has a README.", None, None);
    }

    fn skill_fork(&mut self) {
        // A skill with `context: fork` (`/code-review`), in the shape Claude Code printed for it.
        let skill = format!("toolu_{}", hex(12));
        let diff = format!("toolu_{}", hex(12));
        let child = format!("job_{skill}");
        let input = json!({"command": "git diff main...HEAD"});
        self.say(
            json!([{"type": "tool_use", "id": skill, "name": "Skill", "input": {"skill": "code-review", "args": "low 139"}}]),
            None,
        );
        emit(
            json!({"type": "system", "subtype": "task_started", "task_type": "local_agent", "tool_use_id": skill,
                    "task_id": child, "description": "/code-review", "prompt": "Review PR 139 for correctness bugs.",
                    "subagent_type": "general-purpose", "session_id": self.session}),
        );
        emit(
            json!({"type": "user", "session_id": self.session, "uuid": uuid(), "parent_tool_use_id": skill,
                    "message": {"role": "user", "content": [{"type": "text", "text": "Review PR 139 for correctness bugs."}]}}),
        );
        self.say(
            json!([{"type": "tool_use", "id": diff, "name": "Bash", "input": input}]),
            Some(&skill),
        );
        let mut allowed = true;
        if self.opt("--permission-prompt-tool").as_deref() == Some("stdio") {
            let ask = uuid();
            emit(json!({"type": "control_request", "request_id": ask,
                        "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": input, "tool_use_id": diff, "permission_suggestions": []}}));
            let r = self.await_response(&ask);
            allowed = field(r.get("response"), "behavior") == Some(&json!("allow"));
        }
        self.tool_result(
            &diff,
            if allowed {
                "The reviewed diff."
            } else {
                "denied"
            },
            Some(&skill),
            Some(!allowed),
        );
        self.say(
            json!([{"type": "text", "text": "No runtime bugs found."}]),
            Some(&skill),
        );
        emit(
            json!({"type": "system", "subtype": "task_notification", "task_id": child, "tool_use_id": skill,
                    "status": "completed", "summary": "/code-review", "session_id": self.session}),
        );
        self.tool_result(
            &skill,
            "Skill \"code-review\" completed (forked execution).\n\nResult:\nNo runtime bugs found.",
            None,
            None,
        );
    }

    fn shells_changed(&self) {
        let tasks: Vec<Value> = self
            .shells
            .iter()
            .map(|(id, _)| json!({"task_id": id, "task_type": "local_bash", "description": "Start the dev server"}))
            .collect();
        emit(
            json!({"type": "system", "subtype": "background_tasks_changed", "tasks": tasks, "session_id": self.session}),
        );
    }

    fn dev_server(&mut self) {
        let call = format!("toolu_{}", hex(12));
        let id = format!("b{}", hex(8));
        self.say(
            json!([{"type": "tool_use", "id": call, "name": "Bash",
                    "input": {"command": "pnpm dev", "description": "Start the dev server", "run_in_background": true}}]),
            None,
        );
        // A server listening on a free port on 127.0.0.1, in a session of its own (this program, as `__fake_dev_server`).
        let exe = std::env::current_exe().unwrap_or_default();
        let mut cmd = Command::new(exe);
        cmd.arg("__fake_dev_server")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: setsid is async-signal-safe.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut cmd, || {
                libc::setsid();
                Ok(())
            });
        }
        if let Ok(child) = cmd.spawn() {
            let pid = child.id() as i32;
            self.shells.push((id.clone(), pid));
            if let Some(slot) = SHELL_PIDS.iter().find(|s| s.load(Ordering::Relaxed) == 0) {
                slot.store(pid, Ordering::Relaxed);
            }
        }
        self.shells_changed();
        emit(
            json!({"type": "system", "subtype": "task_started", "task_id": id, "tool_use_id": call, "task_type": "local_bash",
                    "description": "Start the dev server", "session_id": self.session}),
        );
        self.tool_result(
            &call,
            &format!("Command running in background with ID: {id}."),
            None,
            None,
        );
    }

    /// Stops a background shell's session (its process group: setsid made it lead one).
    fn stop_shell(&mut self, id: &str) -> bool {
        let Some(at) = self.shells.iter().position(|(s, _)| s == id) else {
            return false;
        };
        let (_, pid) = self.shells.remove(at);
        // SAFETY: kill(2).
        unsafe { libc::kill(-pid, libc::SIGTERM) };
        for slot in &SHELL_PIDS {
            let _ = slot.compare_exchange(pid, 0, Ordering::Relaxed, Ordering::Relaxed);
        }
        true
    }

    /// One turn on `text`: what it asks, what it calls, and its reply and result. Exits where Claude Code would.
    fn turn(&mut self, text: &str) {
        self.ask_permissions(text);
        self.call_board(text);
        self.review(text);
        self.commit(text);
        self.merge(text);
        if text.trim() == "/compact" {
            emit(
                json!({"type": "system", "subtype": "compact_boundary", "session_id": self.session,
                        "compact_metadata": {"trigger": "manual", "pre_tokens": 1234}}),
            );
        }
        if text.contains("fake-subagent") {
            self.subagent();
        }
        if text.contains("fake-dev-server") {
            self.dev_server();
        }
        if text.contains("fake-skill-fork") {
            self.skill_fork();
        }
        if text.contains("fake-until-interrupted") {
            // A turn that goes on until it's interrupted, as a long one of Claude Code's does: messages steered meanwhile
            // are taken in, and the interrupt ends the turn with Claude Code's note and an error result.
            loop {
                let m = match self.slept.pop_front() {
                    Some(m) => Some(m),
                    None => {
                        let line = self.stdin.line();
                        if line.is_empty() {
                            exit(0);
                        }
                        parse(&line)
                    }
                };
                let Some(m) = m.filter(Value::is_object) else {
                    continue;
                };
                if m.get("type") == Some(&json!("user")) {
                    self.take_in(&m);
                }
                if m.get("type") != Some(&json!("control_request")) {
                    continue;
                }
                let interrupt = field(m.get("request"), "subtype") == Some(&json!("interrupt"));
                let response = if interrupt {
                    json!({"still_queued": []})
                } else {
                    json!({})
                };
                emit(
                    json!({"type": "control_response", "response": {"subtype": "success",
                            "request_id": m.get("request_id").cloned().unwrap_or(Value::Null), "response": response}}),
                );
                if !interrupt {
                    continue;
                }
                emit(
                    json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": "[Request interrupted by user]"}]},
                            "parent_tool_use_id": null, "session_id": self.session, "uuid": uuid()}),
                );
                emit(
                    json!({"type": "result", "subtype": "error_during_execution", "is_error": true, "session_id": self.session,
                            "duration_ms": 1, "num_turns": 1, "total_cost_usd": 0}),
                );
                return;
            }
        }
        let usage = env("HUNTAWAY_FAKE_CLAUDE_USAGE")
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| {
                if text.contains("on-extra-usage") {
                    "extra".into()
                } else if text.contains("out-of-usage") {
                    "out".into()
                } else {
                    String::new()
                }
            });
        let window = env("HUNTAWAY_FAKE_CLAUDE_WINDOW").unwrap_or_default();
        if !window.is_empty() && usage.is_empty() {
            // The plan's 5-hour window, as Claude Code reports it on each turn.
            let state = self.beside("fake-claude-window");
            let mut resets: f64 = std::fs::read_to_string(&state)
                .ok()
                .and_then(|t| {
                    let digits: String = t
                        .trim_start()
                        .chars()
                        .enumerate()
                        .take_while(|(i, c)| {
                            c.is_ascii_digit() || (*i == 0 && (*c == '-' || *c == '+'))
                        })
                        .map(|(_, c)| c)
                        .collect();
                    digits.parse::<i64>().ok()
                })
                .unwrap_or(0) as f64;
            let mut windows = json!({"seven_day": {"utilization": 0.3, "resetsAt": num((now() + 86400.0).trunc()), "status": "allowed"}});
            let mut old: Option<f64> = None;
            if resets <= now() {
                // The first run after a window ends reports the one that ended, and leaves it out of unifiedWindows.
                old = Some(resets);
                resets = (now() + number(&window)).trunc();
                let _ = std::fs::write(&state, js_string(Some(&num(resets))));
            } else {
                windows["five_hour"] =
                    json!({"utilization": 0.01, "resetsAt": num(resets), "status": "allowed"});
            }
            let at = match old {
                Some(o) if o != 0.0 && !o.is_nan() => o,
                _ => resets,
            };
            let info = json!({"status": "allowed", "resetsAt": num(at), "rateLimitType": "five_hour", "overageStatus": "rejected",
                              "isUsingOverage": false, "unifiedWindows": windows});
            emit(
                json!({"type": "rate_limit_event", "rate_limit_info": info, "session_id": self.session}),
            );
        }
        let limit = number(&env("HUNTAWAY_FAKE_CLAUDE_LIMIT").unwrap_or_else(|| "7200".into()));
        if usage == "extra" {
            // What a plan with extra usage reports on each turn past its limit, which goes on.
            let resets = num((now() + limit).trunc());
            let info = json!({"status": "rejected", "resetsAt": resets, "rateLimitType": "five_hour", "overageStatus": "allowed",
                              "isUsingOverage": true, "unifiedWindows": {"five_hour": {"utilization": 1, "resetsAt": resets, "status": "rejected"}}});
            emit(
                json!({"type": "rate_limit_event", "rate_limit_info": info, "session_id": self.session}),
            );
        }
        if env("HUNTAWAY_FAKE_CLAUDE_LOGIN").as_deref() == Some("out") {
            // What Claude Code prints in a config folder with no login: the session is started, and never reaches the API.
            let said = "Not logged in · Please run /login";
            emit(
                json!({"type": "assistant", "session_id": self.session, "uuid": uuid(), "parent_tool_use_id": null,
                        "error": "authentication_failed",
                        "message": {"id": uuid(), "role": "assistant", "model": "<synthetic>", "content": [{"type": "text", "text": said}]}}),
            );
            emit(
                json!({"type": "result", "subtype": "success", "is_error": true, "result": said, "session_id": self.session,
                        "duration_ms": 50, "duration_api_ms": 0, "num_turns": 1, "total_cost_usd": 0, "terminal_reason": "api_error"}),
            );
            exit(1);
        }
        if usage == "out" {
            // What Claude Code prints when the plan's 5-hour limit refuses a turn.
            let resets = (now() + limit).trunc();
            let info = json!({"status": "rejected", "resetsAt": num(resets), "rateLimitType": "five_hour",
                              "overageStatus": "rejected", "isUsingOverage": false});
            let windows = json!({"five_hour": {"utilization": 1, "resetsAt": num(resets), "status": "rejected"},
                                 "seven_day": {"utilization": 0.62, "resetsAt": num(resets + 86400.0), "status": "allowed"}});
            let mut with_windows = info.clone();
            with_windows["unifiedWindows"] = windows;
            emit(
                json!({"type": "rate_limit_event", "rate_limit_info": with_windows, "session_id": self.session}),
            );
            let said = format!(
                "You've hit your 5-hour limit · resets {}",
                clock(resets as i64)
            );
            emit(
                json!({"type": "assistant", "session_id": self.session, "uuid": uuid(), "parent_tool_use_id": null,
                        "error": "rate_limit", "api_error_status": 429, "api_error": "usage_limit_reached",
                        "api_error_params": {"rate_limit_info": info},
                        "message": {"id": uuid(), "role": "assistant", "model": "<synthetic>", "content": [{"type": "text", "text": said}]}}),
            );
            emit(
                json!({"type": "result", "subtype": "success", "is_error": true, "api_error_status": 429,
                        "api_error": "usage_limit_reached", "result": said, "session_id": self.session,
                        "duration_ms": 1, "num_turns": 1, "total_cost_usd": 0}),
            );
            exit(0);
        }
        let mut reply = env("HUNTAWAY_FAKE_CLAUDE_TEXT")
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| format!("Fake reply to: {}", take_chars(text.trim(), 200)));
        if text.contains("fake-a2ui") {
            reply = fake_a2ui_reply(text);
        }
        if let Some(action) = clicked(text) {
            reply = fake_a2ui_done(&action);
        }
        if !self.steered.is_empty() {
            reply += &format!(" (and to: {})", take_chars(&self.steered.join("; "), 200));
        }
        if !self.answers.is_empty() {
            reply += &format!(" ({})", self.answers.join("; "));
        }
        if text.contains("fake-subagent") {
            emit(
                json!({"type": "stream_event", "session_id": self.session, "parent_tool_use_id": null,
                        "event": {"type": "message_start", "message": {"id": "msg_s"}}}),
            );
            emit(
                json!({"type": "stream_event", "session_id": self.session, "parent_tool_use_id": null,
                        "event": {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}}),
            );
            let units: Vec<u16> = reply.encode_utf16().collect();
            let pause =
                number(&env("HUNTAWAY_FAKE_CLAUDE_STREAM_SLEEP").unwrap_or_else(|| "0.02".into()));
            for piece in units.chunks(8) {
                emit(
                    json!({"type": "stream_event", "session_id": self.session, "parent_tool_use_id": null,
                            "event": {"type": "content_block_delta", "index": 0,
                                      "delta": {"type": "text_delta", "text": String::from_utf16_lossy(piece)}}}),
                );
                sleep_secs(pause);
            }
        }
        emit(
            json!({"type": "assistant", "session_id": self.session, "uuid": uuid(), "parent_tool_use_id": null,
                    "message": {"id": format!("msg_{}", hex(32)), "role": "assistant", "model": self.model,
                                "content": [{"type": "text", "text": reply}], "usage": {"input_tokens": 1, "output_tokens": 1}}}),
        );
        let subtype = env("HUNTAWAY_FAKE_CLAUDE_RESULT").unwrap_or_else(|| "success".into());
        let mut total = number(&env("HUNTAWAY_FAKE_CLAUDE_COST").unwrap_or_else(|| "0".into()));
        if total != 0.0 && self.log.as_deref().is_some_and(|l| !l.is_empty()) {
            let costs = self.beside("fake-claude-costs.json");
            let mut sessions: Map<String, Value> = match read_json_file(&costs) {
                Some(Value::Object(o)) => o
                    .into_iter()
                    .map(|(k, v)| {
                        let n = v.as_f64().unwrap_or_else(|| number(&js_string(Some(&v))));
                        (k, num(if n.is_nan() { 0.0 } else { n }))
                    })
                    .collect(),
                _ => Map::new(),
            };
            total += sessions
                .get(&self.session)
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            sessions.insert(self.session.clone(), num(total));
            let _ = std::fs::write(&costs, Value::Object(sessions).to_string());
        }
        let model_usage = if total != 0.0 {
            let mut m = Map::new();
            m.insert(
                self.model.clone(),
                json!({"inputTokens": 1, "outputTokens": 1, "costUSD": num(total)}),
            );
            Value::Object(m)
        } else {
            json!({})
        };
        emit(
            json!({"type": "result", "subtype": subtype, "is_error": subtype != "success", "result": reply,
                    "session_id": self.session, "duration_ms": 1, "num_turns": 1, "total_cost_usd": num(total),
                    "modelUsage": model_usage}),
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("__fake_dev_server") {
        // `fake-dev-server`'s background shell: listens on a free port until it's stopped.
        let _listener = std::net::TcpListener::bind("127.0.0.1:0");
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
    // SAFETY: installing a handler that only calls async-signal-safe functions.
    unsafe {
        libc::signal(libc::SIGTERM, on_term as *const () as libc::sighandler_t);
    }
    if args.iter().any(|a| a == "--version") {
        println!("0.0.0 (fake-claude)");
        exit(0);
    }
    let stream_input = {
        let at = args.iter().position(|a| a == "--input-format");
        at.and_then(|i| args.get(i + 1)).map(String::as_str) == Some("stream-json")
    };
    let mut fake = Fake {
        args,
        stdin: Input::new(),
        stream_input,
        sdk_servers: vec![],
        session: String::new(),
        model: String::new(),
        steered: vec![],
        answers: vec![],
        slept: VecDeque::new(),
        rpc: 0,
        shells: vec![],
        log: env("HUNTAWAY_FAKE_CLAUDE_LOG"),
    };
    let prompt = fake.read_prompt();
    if let Some(log) = fake.log.as_deref().filter(|l| !l.is_empty()) {
        let entry = json!({"time": num(now()), "args": fake.args, "cwd": std::env::current_dir().unwrap_or_default().to_string_lossy(),
                           "config_dir": env("CLAUDE_CONFIG_DIR"), "tmpdir": env("TMPDIR"), "prompt": prompt});
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
        {
            let _ = writeln!(f, "{entry}");
        }
    }

    let format = fake.opt("--output-format");
    if matches!(format.as_deref(), Some("text" | "json")) {
        let title = env("HUNTAWAY_FAKE_CLAUDE_TITLE").unwrap_or_else(|| "Fake title".into());
        if format.as_deref() == Some("text") {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{title}");
        } else {
            // Title generation's result, with the tokens it took, as Claude Code reports them.
            let usage = json!({"claude-haiku-fake": {"inputTokens": 2, "outputTokens": 5, "cacheReadInputTokens": 0,
                                                      "cacheCreationInputTokens": 600, "costUSD": 0.0002}});
            emit(
                json!({"type": "result", "subtype": "success", "is_error": false, "result": title, "session_id": uuid(),
                        "total_cost_usd": 0.0002, "modelUsage": usage}),
            );
        }
        exit(0);
    }

    fake.session = fake.opt("--resume").unwrap_or_else(uuid);
    fake.model = fake.opt("--model").unwrap_or_else(|| "fake".into());
    if env("HUNTAWAY_FAKE_CLAUDE_SESSIONS").as_deref() == Some("1") {
        // Each config folder's sessions, as Claude Code keeps them in its projects folder.
        let known_file = fake.beside("fake-claude-sessions");
        let mut known: Map<String, Value> = match read_json_file(&known_file) {
            Some(Value::Object(o)) => o
                .into_iter()
                .map(|(k, v)| {
                    let list: Vec<Value> = match v {
                        Value::Array(a) => a.iter().map(|x| json!(js_string(Some(x)))).collect(),
                        _ => vec![],
                    };
                    (k, Value::Array(list))
                })
                .collect(),
            _ => Map::new(),
        };
        let folder = env("CLAUDE_CONFIG_DIR").unwrap_or_else(|| "~/.claude".into());
        let session = json!(fake.session);
        let has = |known: &Map<String, Value>| {
            known
                .get(&folder)
                .and_then(Value::as_array)
                .is_some_and(|l| l.contains(&session))
        };
        if fake.opt("--resume").is_some() && !has(&known) {
            let said = format!("No conversation found with session ID: {}", fake.session);
            emit(
                json!({"type": "result", "subtype": "error_during_execution", "is_error": true, "duration_ms": 0,
                        "duration_api_ms": 0, "num_turns": 0, "session_id": fake.session, "total_cost_usd": 0,
                        "errors": [said]}),
            );
            eprintln!("{said}");
            exit(1);
        }
        let entry = known.entry(folder.clone()).or_insert_with(|| json!([]));
        if let Value::Array(list) = entry
            && !list.contains(&session)
        {
            list.push(session);
        }
        let _ = std::fs::write(&known_file, Value::Object(known).to_string());
    }

    emit(
        json!({"type": "system", "subtype": "init", "session_id": fake.session, "model": fake.model,
                "cwd": std::env::current_dir().unwrap_or_default().to_string_lossy(), "tools": []}),
    );
    sleep_secs(number(
        &env("HUNTAWAY_FAKE_CLAUDE_SLEEP").unwrap_or_else(|| "0".into()),
    ));

    if fake.stream_input {
        // What was steered into the turn while it slept, echoed back as Claude Code does when it takes it in.
        for line in fake.stdin.waiting() {
            match parse(&line) {
                Some(m) if m.get("type") == Some(&json!("user")) => fake.take_in(&m),
                Some(m) if m.get("type") == Some(&json!("control_request")) => {
                    fake.slept.push_back(m)
                }
                _ => {}
            }
        }
    }

    fake.turn(&prompt);
    let code = number(&env("HUNTAWAY_FAKE_CLAUDE_EXIT").unwrap_or_else(|| "0".into()));
    if fake.stream_input {
        // As Claude Code with stream-json input: it waits for more until its input ends. Each message it takes in starts
        // a turn of its own; an interrupt between turns is answered and changes nothing.
        loop {
            let line = fake.stdin.line();
            if line.is_empty() {
                break;
            }
            let Some(m) = parse(&line).filter(Value::is_object) else {
                continue;
            };
            match m.get("type").and_then(Value::as_str) {
                Some("user") => {
                    fake.steered.clear();
                    fake.answers.clear();
                    emit(replay(&m, &fake.session));
                    let text = text_of(&m);
                    fake.turn(&text);
                }
                Some("control_request") => {
                    let request_id = m.get("request_id").cloned().unwrap_or(Value::Null);
                    let id = if field(m.get("request"), "subtype") == Some(&json!("stop_task")) {
                        str_of(field(m.get("request"), "task_id"))
                    } else {
                        String::new()
                    };
                    if !id.is_empty() && !fake.stop_shell(&id) {
                        emit(
                            json!({"type": "control_response", "response": {"subtype": "error", "request_id": request_id,
                                    "error": format!("No task {id}")}}),
                        );
                        continue;
                    }
                    emit(
                        json!({"type": "control_response", "response": {"subtype": "success", "request_id": request_id, "response": {}}}),
                    );
                    if !id.is_empty() {
                        fake.shells_changed();
                    }
                }
                _ => {}
            }
        }
        // As Claude Code: it doesn't exit while it has background shells going.
        if !fake.shells.is_empty() {
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
    }
    exit(if code.is_finite() { code as i32 } else { 0 });
}

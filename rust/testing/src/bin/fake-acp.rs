//! A stand-in ACP agent (Agent Client Protocol: JSON-RPC 2.0, a message a line, on stdin and stdout) playing Google's
//! Antigravity (`agy acp`): packages/testing/bin/fake-acp.ts ported to Rust (R9.5), the same lines on stdout and in its
//! log, so the ACP adapter and the hosts' model listing are tested without Node. The TypeScript's comment at the top
//! says what it does; in short:
//!
//! It prints a line that isn't JSON-RPC first, then answers `initialize`, `session/new`, `session/resume`,
//! `session/load` (replaying a short history), `session/set_config_option`, `session/set_mode`, `session/set_model`,
//! `session/prompt` (a turn) and the notification `session/cancel`; anything else is -32601. A turn's markers:
//! `fake-ask-permission`, `fake-edit`, `fake-question`, `fake-board-call <tool> <JSON>` (over the session's `huntaway`
//! MCP server, stdio or http), `fake-plan`, `fake-think`, `fake-usage`, `fake-until-interrupted`, `fake-child` and
//! `fake-crash`. Its knobs: `FAKE_ACP_LOG`, `_TEXT`, `_MODELS`, `_HTTP_MCP`, `_SIGNED_OUT`, `_NO_RESUME`, `_NO_LOAD`,
//! `_IGNORE_CANCEL`, `_CANCEL_ERROR`, `_RESUME_ERROR`, `_RESUME_MODE`, `_NO_MODES`, `_SET_MODE_ERROR`. It logs
//! `{"closed": true}` when its stdin ends, before it exits.
//!
//! All of it is ported. An http MCP server is spoken to with HTTP/1.1 over a plain socket (`http://` only, as the
//! board's are); a failure to reach it is said as Node's fetch says it, "TypeError: fetch failed".

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::sync::Arc;

use huntaway_testing::{
    Held, Loop, field, hex, log, parse, parse_object, pieces, send as send_line, str_of,
};
use regex::Regex;
use serde_json::{Map, Value, json};

const LOG: &str = "FAKE_ACP_LOG";

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn on(name: &str) -> bool {
    env(name).as_deref() == Some("1")
}

fn cwd() -> String {
    std::env::current_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_default()
}

/// `{ jsonrpc: "2.0", ...v }`.
fn send(v: Value) {
    let mut out = Map::new();
    out.insert("jsonrpc".into(), json!("2.0"));
    if let Value::Object(v) = v {
        out.extend(v);
    }
    send_line(&Value::Object(out));
}

/// `{ ...a, ...b }`.
fn spread(a: Value, b: Value) -> Value {
    let mut out = a.as_object().cloned().unwrap_or_default();
    if let Value::Object(b) = b {
        for (k, v) in b {
            out.insert(k, v);
        }
    }
    Value::Object(out)
}

enum Slot {
    Waiting,
    Answered(Value),
    Dropped,
}

struct Config {
    model: String,
    thinking: String,
    mode: String,
}

struct State {
    session: String,
    mcp_servers: Vec<Value>,
    next_request: i64,
    waiting: Vec<(i64, Slot)>,
    /// The turn going: whether it was cancelled.
    turn: Option<bool>,
    config: Config,
    models: Vec<String>,
}

impl State {
    fn cancelled(&self) -> bool {
        self.turn == Some(true)
    }
}

type L = Loop<State>;

/// `m.replace(/^fake-/u, "Fake ").replace(/\b\w/gu, (c) => c.toUpperCase())`.
fn model_name(m: &str) -> String {
    let m = m
        .strip_prefix("fake-")
        .map_or_else(|| m.to_owned(), |rest| format!("Fake {rest}"));
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut before = None;
    for c in m.chars() {
        let starts = word(c) && !before.is_some_and(word);
        out.push(if starts { c.to_ascii_uppercase() } else { c });
        before = Some(c);
    }
    out
}

fn config_options(st: &State) -> Value {
    let options: Vec<Value> = st
        .models
        .iter()
        .map(|m| json!({ "value": m, "name": model_name(m), "description": format!("The {m} model.") }))
        .collect();
    json!([
        { "id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": st.config.model, "options": options },
        {
            "id": "thinking", "name": "Thinking", "category": "thought_level", "type": "select", "currentValue": st.config.thinking,
            "options": [{ "value": "low", "name": "Low" }, { "value": "high", "name": "High" }],
        },
    ])
}

fn session_answer(st: &State, session: Option<&str>) -> Value {
    let mut out = Map::new();
    if let Some(s) = session {
        out.insert("sessionId".into(), json!(s));
    }
    if !on("FAKE_ACP_NO_MODES") {
        out.insert(
            "modes".into(),
            json!({
                "currentModeId": st.config.mode,
                "availableModes": [
                    { "id": "default", "name": "Default" },
                    { "id": "auto_edit", "name": "Auto edit" },
                    { "id": "yolo", "name": "YOLO" },
                ],
            }),
        );
    }
    out.insert("configOptions".into(), config_options(st));
    Value::Object(out)
}

fn update(st: &State, u: Value) {
    send(json!({ "method": "session/update", "params": { "sessionId": st.session, "update": u } }));
}

/// Sends the client `method`; None if the turn is cancelled first.
fn ask_only(held: &mut Held<'_, State>, method: &str, params: Value) -> i64 {
    let id = 1000 + held.next_request;
    held.next_request += 1;
    held.waiting.push((id, Slot::Waiting));
    send(json!({ "id": id, "method": method, "params": params }));
    id
}

/// Asks the client `method`; its answer, or None if the turn is cancelled first.
fn ask<'a>(
    l: &'a L,
    mut held: Held<'a, State>,
    method: &str,
    params: Value,
) -> (Held<'a, State>, Option<Value>) {
    let id = ask_only(&mut held, method, params);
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

fn permissions() -> Value {
    json!([
        { "optionId": "allow-once", "name": "Allow once", "kind": "allow_once" },
        { "optionId": "allow-always", "name": "Allow always", "kind": "allow_always" },
        { "optionId": "reject-once", "name": "Deny", "kind": "reject_once" },
        { "optionId": "reject-always", "name": "Deny always", "kind": "reject_always" },
    ])
}

/// The option the client chose, or "cancelled".
fn chosen(a: Option<&Value>) -> String {
    let outcome = field(field(a, "result"), "outcome");
    if field(outcome, "outcome").and_then(Value::as_str) == Some("selected") {
        str_of(field(outcome, "optionId"))
    } else {
        "cancelled".into()
    }
}

/// A permission-asked tool call, completed or failed as the answer says; the option chosen.
fn permitted<'a>(
    l: &'a L,
    held: Held<'a, State>,
    call: Value,
    done: Value,
) -> (Held<'a, State>, String) {
    update(
        &held,
        spread(
            spread(json!({ "sessionUpdate": "tool_call" }), call.clone()),
            json!({ "status": "pending" }),
        ),
    );
    let session = held.session.clone();
    let (held, a) = ask(
        l,
        held,
        "session/request_permission",
        json!({
            "sessionId": session,
            "toolCall": { "toolCallId": call["toolCallId"], "title": call["title"], "kind": call["kind"] },
            "options": permissions(),
        }),
    );
    let option = chosen(a.as_ref());
    if held.cancelled() {
        return (held, option);
    }
    let ok = option.starts_with("allow");
    let u = json!({ "sessionUpdate": "tool_call_update", "toolCallId": call["toolCallId"], "status": if ok { "completed" } else { "failed" } });
    update(&held, if ok { spread(u, done) } else { u });
    (held, option)
}

fn result_text(m: Option<&Value>) -> String {
    if let Some(error) = field(m, "error") {
        return format!("error: {}", str_of(field(Some(error), "message")));
    }
    match field(field(m, "result"), "content") {
        Some(Value::Array(c)) => c
            .iter()
            .map(|c| str_of(field(Some(c), "text")))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn pairs(list: Option<&Value>) -> Vec<(String, String)> {
    match list {
        Some(Value::Array(l)) => l
            .iter()
            .map(|e| {
                (
                    str_of(field(Some(e), "name")),
                    str_of(field(Some(e), "value")),
                )
            })
            .collect(),
        _ => vec![],
    }
}

/// MCP over a server's stdio: initialize, initialized, the call; its result's text.
fn call_stdio(server: &Value, tool: &str, args: &Value) -> String {
    let command = str_of(server.get("command"));
    let argv: Vec<String> = match server.get("args") {
        Some(Value::Array(a)) => a.iter().map(|a| str_of(Some(a))).collect(),
        _ => vec![],
    };
    let mut child = match Command::new(&command)
        .args(&argv)
        .envs(pairs(server.get("env")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return format!("couldn't start the MCP server: spawn {command} ENOENT");
        }
        Err(e) => return format!("couldn't start the MCP server: {e}"),
    };
    let mut stdin = child.stdin.take();
    let mut write = |m: Value| {
        if let Some(w) = stdin.as_mut() {
            let _ = writeln!(w, "{}", spread(json!({ "jsonrpc": "2.0" }), m));
            let _ = w.flush();
        }
    };
    write(
        json!({ "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "fake-acp", "version": "0.0.0" } } }),
    );
    let Some(stdout) = child.stdout.take() else {
        return "the MCP server exited (null)".into();
    };
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        let m = parse(&line);
        match field(m.as_ref(), "id").and_then(Value::as_f64) {
            Some(1.0) => {
                write(json!({ "method": "notifications/initialized" }));
                write(
                    json!({ "id": 2, "method": "tools/call", "params": { "name": tool, "arguments": args } }),
                );
            }
            Some(2.0) => {
                drop(stdin.take());
                return result_text(m.as_ref());
            }
            _ => {}
        }
    }
    drop(stdin.take());
    let code = child
        .wait()
        .ok()
        .and_then(|s| s.code())
        .map_or_else(|| "null".to_owned(), |c| c.to_string());
    format!("the MCP server exited ({code})")
}

/// A POST of `body` to an `http://` URL with `headers`: the response's content type and body.
fn post(url: &str, headers: &[(String, String)], body: &str) -> Result<(String, String), ()> {
    let rest = url.strip_prefix("http://").ok_or(())?;
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let path = if path.is_empty() { "/" } else { path };
    let address = if authority.contains(':') {
        authority.to_owned()
    } else {
        format!("{authority}:80")
    };
    let mut stream = TcpStream::connect(address).map_err(|_| ())?;
    let mut request = format!("POST {path} HTTP/1.1\r\nhost: {authority}\r\n");
    for (k, v) in headers {
        request.push_str(&format!("{k}: {v}\r\n"));
    }
    request.push_str(&format!(
        "content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    ));
    stream.write_all(request.as_bytes()).map_err(|_| ())?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|_| ())?;
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or(())?;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut rest = raw[split + 4..].to_vec();
    let header = |name: &str| {
        head.lines()
            .skip(1)
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.trim().eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_owned())
    };
    if header("transfer-encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
        let mut out = Vec::new();
        let mut at = 0;
        while let Some(end) = rest
            .get(at..)
            .and_then(|r| r.windows(2).position(|w| w == b"\r\n"))
        {
            let size = usize::from_str_radix(
                String::from_utf8_lossy(&rest[at..at + end])
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim(),
                16,
            )
            .map_err(|_| ())?;
            at += end + 2;
            if size == 0 || at + size > rest.len() {
                break;
            }
            out.extend_from_slice(&rest[at..at + size]);
            at += size + 2;
        }
        rest = out;
    } else if let Some(n) = header("content-length").and_then(|n| n.parse::<usize>().ok()) {
        rest.truncate(n);
    }
    Ok((
        header("content-type").unwrap_or_default(),
        String::from_utf8_lossy(&rest).into_owned(),
    ))
}

/// MCP over HTTP: the call POSTed, its answer read from JSON or an event stream.
fn call_http(server: &Value, tool: &str, args: &Value) -> String {
    let mut headers: Vec<(String, String)> = pairs(server.get("headers"))
        .into_iter()
        .filter(|(k, _)| {
            !k.eq_ignore_ascii_case("content-type") && !k.eq_ignore_ascii_case("accept")
        })
        .collect();
    headers.push(("content-type".into(), "application/json".into()));
    headers.push((
        "accept".into(),
        "application/json, text/event-stream".into(),
    ));
    let body = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": tool, "arguments": args } }).to_string();
    let Ok((kind, text)) = post(&str_of(server.get("url")), &headers, &body) else {
        return "couldn't reach the MCP server: TypeError: fetch failed".into();
    };
    let answer = if kind.contains("text/event-stream") {
        text.split('\n')
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|l| parse(l.trim()))
            .find(|m| m.get("id").and_then(Value::as_f64) == Some(2.0))
    } else {
        parse(&text)
    };
    result_text(answer.as_ref())
}

fn run_turn<'a>(l: &'a Arc<L>, mut held: Held<'a, State>, id: Value, text: String) {
    held.turn = Some(false);
    let mut said: Vec<String> = vec![];
    if text.contains("fake-ask-permission") {
        let (h, option) = permitted(
            l,
            held,
            json!({ "toolCallId": format!("call_{}", hex()), "title": "ls", "kind": "execute", "rawInput": { "command": "ls", "cwd": cwd() } }),
            json!({ "rawOutput": { "combinedOutput": "fake\n", "exitCode": 0 } }),
        );
        held = h;
        said.push(format!("permission execute: {option}"));
    }
    if text.contains("fake-edit") && !held.cancelled() {
        let path = format!("{}/fake.txt", cwd());
        let (h, option) = permitted(
            l,
            held,
            json!({
                "toolCallId": format!("call_{}", hex()),
                "title": "Edit fake.txt",
                "kind": "edit",
                "content": [{ "type": "diff", "path": path, "oldText": "old\n", "newText": "new\n" }],
                "locations": [{ "path": path }],
            }),
            json!({}),
        );
        held = h;
        said.push(format!("permission edit: {option}"));
    }
    if text.contains("fake-question") && !held.cancelled() {
        let session = held.session.clone();
        let (h, a) = ask(
            l,
            held,
            "session/request_permission",
            json!({
                "sessionId": session,
                "toolCall": { "toolCallId": format!("interaction_{}", hex()), "title": "Which one?" },
                "options": [{ "optionId": "a", "name": "A", "kind": "allow_once" }, { "optionId": "b", "name": "B", "kind": "allow_once" }],
            }),
        );
        held = h;
        said.push(format!("question: {}", chosen(a.as_ref())));
    }
    let call_line = Regex::new(r"fake-board-call (\S+)(?: (.*))?$").expect("the pattern");
    for line in text.split('\n') {
        let Some(m) = call_line.captures(line.trim()) else {
            continue;
        };
        if held.cancelled() {
            continue;
        }
        let tool = m.get(1).map_or("", |g| g.as_str()).to_owned();
        let args = match parse(m.get(2).map_or("{}", |g| g.as_str())) {
            None | Some(Value::Null) => json!({}),
            Some(v) => v,
        };
        let tool_call_id = format!("call_{}", hex());
        update(
            &held,
            json!({
                "sessionUpdate": "tool_call", "toolCallId": tool_call_id, "title": format!("mcp__huntaway__{tool}"), "kind": "other",
                "status": "in_progress", "rawInput": args, "_meta": { "is_mcp_tool_call": true },
            }),
        );
        let server = held
            .mcp_servers
            .iter()
            .find(|s| field(Some(s), "name").and_then(Value::as_str) == Some("huntaway"))
            .cloned();
        let (h, out) = match server.filter(Value::is_object) {
            None => (held, "no huntaway MCP server".to_owned()),
            Some(s) if s.get("type").and_then(Value::as_str) == Some("http") => {
                l.without(held, || call_http(&s, &tool, &args))
            }
            Some(s) => l.without(held, || call_stdio(&s, &tool, &args)),
        };
        held = h;
        update(
            &held,
            json!({ "sessionUpdate": "tool_call_update", "toolCallId": tool_call_id, "status": "completed", "content": [{ "type": "content", "content": { "type": "text", "text": out } }] }),
        );
        said.push(format!("board {tool}: {out}"));
    }
    if text.contains("fake-plan") && !held.cancelled() {
        update(
            &held,
            json!({
                "sessionUpdate": "plan",
                "entries": [
                    { "content": "Look around", "priority": "high", "status": "completed" },
                    { "content": "Do the work", "priority": "medium", "status": "in_progress" },
                ],
            }),
        );
    }
    if text.contains("fake-child") {
        let pid = Command::new("sleep")
            .arg("600")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
            .map(|c| c.id());
        log(LOG, &json!({ "child": pid }));
    }
    if text.contains("fake-crash") {
        let session = held.session.clone();
        ask_only(
            &mut held,
            "session/request_permission",
            json!({ "sessionId": session, "toolCall": { "toolCallId": format!("call_{}", hex()), "title": "ls", "kind": "execute" }, "options": permissions() }),
        );
        huntaway_testing::exit(5);
    }
    if text.contains("fake-until-interrupted") {
        while !held.cancelled() {
            held = l.wait(held, None);
        }
    }
    let cancelled = held.cancelled();
    if !cancelled {
        if text.contains("fake-think") {
            update(
                &held,
                json!({ "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": "Thinking it over." } }),
            );
        }
        let mut lines = vec![env("FAKE_ACP_TEXT").unwrap_or_else(|| "Done.".into())];
        lines.extend(said);
        for chunk in pieces(&lines.join("\n")) {
            update(
                &held,
                json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": chunk } }),
            );
        }
    }
    let usage = text.contains("fake-usage");
    if usage && !cancelled {
        update(
            &held,
            json!({ "sessionUpdate": "usage_update", "used": 1234, "size": 100000 }),
        );
    }
    held.turn = None;
    if cancelled && on("FAKE_ACP_CANCEL_ERROR") {
        send(
            json!({ "id": id, "error": { "code": -32603, "message": "the request was cancelled" } }),
        );
    } else {
        let mut result = json!({ "stopReason": if cancelled { "cancelled" } else { "end_turn" } });
        if usage {
            result["usage"] =
                json!({ "inputTokens": 1000, "outputTokens": 200, "totalTokens": 1200 });
        }
        send(json!({ "id": id, "result": result }));
    }
    l.end(held);
}

fn prompt_text(params: Option<&Value>) -> String {
    match field(params, "prompt") {
        Some(Value::Array(blocks)) => blocks
            .iter()
            .map(|b| str_of(field(Some(b), "text")))
            .collect(),
        _ => String::new(),
    }
}

fn list(v: Option<&Value>) -> Vec<Value> {
    match v {
        Some(Value::Array(a)) => a.clone(),
        _ => vec![],
    }
}

fn handle<'a>(l: &'a Arc<L>, mut held: Held<'a, State>, m: Map<String, Value>) -> Held<'a, State> {
    let id = m.get("id").cloned();
    let method = str_of(m.get("method"));
    let params = m.get("params");
    let result = |r: Value| send(json!({ "id": id, "result": r }));
    let error = |code: i64, message: String| {
        send(json!({ "id": id, "error": { "code": code, "message": message } }))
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
        if method == "session/cancel" && held.turn.is_some() && !on("FAKE_ACP_IGNORE_CANCEL") {
            held.turn = Some(true);
            for (_, slot) in held.waiting.iter_mut() {
                if matches!(slot, Slot::Waiting) {
                    *slot = Slot::Dropped;
                }
            }
            return l.wake(held);
        }
        return held;
    }
    let signed_out = on("FAKE_ACP_SIGNED_OUT");
    match method.as_str() {
        "initialize" => {
            let mut session_capabilities = Map::new();
            if !on("FAKE_ACP_NO_RESUME") {
                session_capabilities.insert("resume".into(), json!({}));
            }
            session_capabilities.insert("close".into(), json!({}));
            session_capabilities.insert("list".into(), json!({}));
            let mut capabilities = Map::new();
            capabilities.insert("loadSession".into(), json!(!on("FAKE_ACP_NO_LOAD")));
            capabilities.insert(
                "promptCapabilities".into(),
                json!({ "image": true, "audio": false, "embeddedContext": true }),
            );
            capabilities.insert(
                "sessionCapabilities".into(),
                Value::Object(session_capabilities),
            );
            if on("FAKE_ACP_HTTP_MCP") {
                capabilities.insert(
                    "mcpCapabilities".into(),
                    json!({ "http": true, "sse": false }),
                );
            }
            capabilities.insert("auth".into(), json!({ "logout": {} }));
            capabilities.insert(
                "_meta".into(),
                json!({ "antigravity": { "tier": true, "systemPrompt": { "append": true } } }),
            );
            result(json!({
                "protocolVersion": 1,
                "agentCapabilities": capabilities,
                "agentInfo": { "name": "Antigravity ACP Server", "version": "0.0.0-fake" },
                "authMethods": [{ "id": "oauth-personal", "name": "Sign in with Google" }],
            }));
        }
        "session/new" => {
            if signed_out {
                error(-32000, "Authentication required".into());
                return held;
            }
            held.session = format!("sess-{}", hex());
            held.mcp_servers = list(field(params, "mcpServers"));
            let session = held.session.clone();
            result(session_answer(&held, Some(&session)));
        }
        "session/resume" | "session/load" => {
            if signed_out {
                error(-32000, "Authentication required".into());
                return held;
            }
            if on("FAKE_ACP_RESUME_ERROR") {
                let servers = field(params, "mcpServers")
                    .map_or_else(|| "undefined".to_owned(), Value::to_string);
                error(-32603, format!("can't continue it with {servers}"));
                return held;
            }
            held.session = str_of(field(params, "sessionId"));
            held.mcp_servers = list(field(params, "mcpServers"));
            held.config.mode = env("FAKE_ACP_RESUME_MODE").unwrap_or_else(|| "default".into());
            if method == "session/load" {
                update(
                    &held,
                    json!({ "sessionUpdate": "user_message_chunk", "content": { "type": "text", "text": "earlier" } }),
                );
                update(
                    &held,
                    json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "history" } }),
                );
            }
            result(session_answer(&held, None));
        }
        "session/set_config_option" => {
            let config_id = str_of(field(params, "configId"));
            let value = str_of(field(params, "value"));
            if config_id == "model" && held.models.contains(&value) {
                held.config.model = value;
            } else if config_id == "thinking" && (value == "low" || value == "high") {
                held.config.thinking = value;
            } else {
                error(-32602, format!("no {config_id} {value}"));
                return held;
            }
            result(json!({ "configOptions": config_options(&held) }));
        }
        "session/set_mode" => {
            if on("FAKE_ACP_SET_MODE_ERROR") {
                error(-32603, "can't change the mode now".into());
                return held;
            }
            held.config.mode = str_of(field(params, "modeId"));
            result(json!({}));
        }
        "session/set_model" => {
            held.config.model = str_of(field(params, "modelId"));
            result(json!({}));
        }
        "session/prompt" => {
            let text = prompt_text(params);
            let id = id.clone().unwrap_or(Value::Null);
            return l.start_turn(held, move |l, held| run_turn(l, held, id, text));
        }
        _ => error(-32601, format!("unknown method {method}")),
    }
    held
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    log(
        LOG,
        &json!({ "start": { "args": args, "cwd": cwd(), "browser": env("BROWSER") } }),
    );
    {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(b"Antigravity ACP server (fake) starting\n");
        let _ = out.flush();
    }
    let models: Vec<String> = env("FAKE_ACP_MODELS")
        .unwrap_or_else(|| "fake-flash,fake-pro".into())
        .split(',')
        .filter(|m| !m.is_empty())
        .map(str::to_owned)
        .collect();
    let l = Loop::new(State {
        session: String::new(),
        mcp_servers: vec![],
        next_request: 0,
        waiting: vec![],
        turn: None,
        config: Config {
            model: models.first().cloned().unwrap_or_default(),
            thinking: "low".into(),
            mode: "default".into(),
        },
        models,
    });
    huntaway_testing::lines(|line| {
        let Some(m) = parse_object(line) else {
            return;
        };
        log(LOG, &Value::Object(m.clone()));
        let held = l.hold();
        drop(handle(&l, held, m));
    });
    log(LOG, &json!({ "closed": true }));
    huntaway_testing::exit(0)
}

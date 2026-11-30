//! The adapter, `huntaway-rs codex-run <run dir>/codex.json` (apps/server/src/codex-run.ts and agents/codex/adapter/;
//! inventory 01, section 5, _Codex_): it runs Codex turns for a run, under ia-shim, between the run's files and `codex
//! app-server`. It starts the app-server and speaks its JSON-RPC protocol: it starts or resumes the thread (a new one
//! with the board's tools as dynamic tools), sends the prompt, writes the app-server's notifications worth keeping to its
//! stdout (the run's `out.jsonl`) as they are, passes its requests (approvals, questions, the board's tools' calls) to
//! the board the same way and their answers back from its stdin, and with `CodexSpec::input` takes the same stream-json
//! input as Claude Code: the prompt is the first user message, one that arrives during a turn is steered into it
//! (`turn/steer`), one between turns starts the next turn, and an `interrupt` control request interrupts the turn. It
//! echoes each message back (as `--replay-user-messages` does) once the model has taken it in, and is done when its
//! input ends with no turn going. Its stdout is the run's `out.jsonl`, its stderr `err.log`, its stdin the prompt and
//! then `input.jsonl`; it exits 0 once the run's work is done, and 1 with why on its stderr if it couldn't do it.

use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};
use tokio::sync::mpsc;

use super::items::{BOARD_TOOLS_METHOD, MODEL_METHOD, field, own_thread, str_field};
use super::lines::KEPT_METHODS;
use super::rpc::{AppServer, AppServerError, AppServerOptions, error_text};
use super::servers::{codex_server, mcp_server_config};
use super::spec::{CodexSpec, REVIEW_PROFILE, spec_from_json, thread_params, uses_profile};
use crate::claude::access::BOARD_SERVER;

/// A line to the run's output, written whole.
pub type Emit = Arc<dyn Fn(&str) + Send + Sync>;

/// What the adapter is given of its process.
pub struct AdapterIo {
    /// Its stdin: the prompt, then (with input) the run's `input.jsonl`, as ia-shim relays them.
    pub stdin: Box<dyn AsyncBufRead + Unpin + Send>,
    /// A line to its stdout, written whole (and at once, so nothing is lost when it exits).
    pub write_line: Emit,
    /// A line to its stderr (the run's `err.log`).
    pub warn: Emit,
    /// The app-server's program: `$HUNTAWAY_CODEX_BIN`, else `codex`.
    pub program: String,
    /// The home folder, for a `~` in the spec's paths.
    pub home: String,
    /// The board's version, for `initialize`.
    pub version: String,
    /// The app-server's stderr is the adapter's own (`err.log`); tests drop it.
    pub inherit_stderr: bool,
}

/// Why the adapter stopped before its work was done; said on its stderr, and it exits 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterError(pub String);

impl From<AppServerError> for AdapterError {
    fn from(e: AppServerError) -> Self {
        AdapterError(error_text(&e))
    }
}

fn fail<T>(reason: impl Into<String>) -> Result<T, AdapterError> {
    Err(AdapterError(reason.into()))
}

/// A line of the adapter's stream-json input.
#[derive(Debug, Clone, PartialEq)]
enum Input {
    User {
        id: String,
        text: String,
    },
    Interrupt,
    Response {
        id: Value,
        result: Option<Value>,
        error: Option<Value>,
    },
}

/// A stream-json user message's text: a string, or its text blocks.
fn user_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| str_field(b, "text"))
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

/// One line of input, or None for one the adapter doesn't take.
/// The read and what's cloned of it on a stack grown for a deep line.
fn input_of(line: &str) -> Option<Input> {
    huntaway_store::json_text::from_str_then(line, input_from)
        .ok()
        .flatten()
}

fn input_from(v: Value) -> Option<Input> {
    let o = v.as_object()?;
    match o.get("type").and_then(Value::as_str) {
        Some("user") => Some(Input::User {
            id: str_field(&v, "uuid").unwrap_or("").to_owned(),
            text: user_text(field(field(&v, "message"), "content")),
        }),
        Some("control_request")
            if str_field(field(&v, "request"), "subtype") == Some("interrupt") =>
        {
            Some(Input::Interrupt)
        }
        Some("codex_response") if o.contains_key("id") => Some(Input::Response {
            id: o["id"].clone(),
            result: o.get("result").cloned(),
            error: o.get("error").cloned(),
        }),
        _ => None,
    }
}

/// `~` expanded against `home`.
fn expand(path: &str, home: &str) -> String {
    if path == "~" {
        home.to_owned()
    } else if let Some(rest) = path.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else {
        path.to_owned()
    }
}

/// A request answered with no board to ask: approvals are declined, questions unanswered, the board's tools
/// unavailable.
fn decline(server: &AppServer, msg: &Value) {
    let id = field(msg, "id");
    let method = str_field(msg, "method").unwrap_or("");
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            server.respond(id, json!({ "decision": "decline" }));
        }
        "item/permissions/requestApproval" => {
            server.respond(id, json!({ "permissions": {}, "scope": "turn" }));
        }
        "mcpServer/elicitation/request" => server.respond(id, json!({ "action": "decline" })),
        "item/tool/requestUserInput" => server.respond(id, json!({ "answers": {} })),
        "item/tool/call" => {
            let tool = str_field(field(msg, "params"), "tool").unwrap_or("");
            server.respond(
                id,
                json!({
                    "contentItems": [{ "type": "inputText", "text": format!("The board's {tool} tool isn't available in this run.") }],
                    "success": false,
                }),
            );
        }
        other => server.respond_error(id, &format!("Method not supported by Huntaway: {other}")),
    }
}

/// The app-server's requests the board hasn't answered yet (`makeRequests`); `answers` says whether the board answers
/// them.
struct Requests {
    open: HashMap<String, Value>,
    answers: bool,
}

impl Requests {
    /// Request `msg`, about `item` (None if it names none the adapter has seen).
    fn asked(&mut self, server: &AppServer, emit: &Emit, msg: &Value, item: Option<&Value>) {
        if !self.answers {
            decline(server, msg);
            return;
        }
        self.open.insert(field(msg, "id").to_string(), msg.clone());
        match item {
            Some(item) => {
                let mut m = msg.as_object().cloned().unwrap_or_default();
                m.insert("item".into(), item.clone());
                emit(&Value::Object(m).to_string());
            }
            None => emit(&msg.to_string()),
        }
    }

    /// The board can't answer any more (the run's input ended): what it hasn't answered is declined.
    fn closed(&mut self, server: &AppServer) {
        self.answers = false;
        for (_, msg) in self.open.drain() {
            decline(server, &msg);
        }
    }

    /// The board's answer to request `id`, passed on unless it answers none still open.
    fn answered(
        &mut self,
        server: &AppServer,
        id: &Value,
        result: Option<Value>,
        error: Option<Value>,
    ) {
        if self.open.remove(&id.to_string()).is_none() {
            return;
        }
        match error {
            Some(e) => {
                let message = str_field(&e, "message").unwrap_or("the board couldn't answer this");
                server.respond_error(id, message);
            }
            None => server.respond(id, result.unwrap_or(Value::Null)),
        }
    }

    /// `serverRequest/resolved`: told to the board if it was still waiting for its answer.
    fn resolved(&mut self, emit: &Emit, msg: &Value) {
        let key = field(field(msg, "params"), "requestId").to_string();
        if self.open.remove(&key).is_some() {
            emit(&msg.to_string());
        }
    }
}

/// Killing the app-server stops its children too, but it can't report their closure after it exits. Their closure is
/// kept in the transcript so old children stay stopped on the next run.
struct ChildThreads {
    ids: BTreeSet<String>,
    main: String,
}

impl ChildThreads {
    fn observe(&mut self, msg: &Value) {
        let p = field(msg, "params");
        let item = field(p, "item");
        let mut ids: Vec<Option<&str>> = vec![
            str_field(p, "threadId"),
            str_field(field(p, "thread"), "id"),
            str_field(item, "agentThreadId"),
        ];
        if let Some(r) = field(item, "receiverThreadIds").as_array() {
            ids.extend(r.iter().map(Value::as_str));
        }
        for id in ids.into_iter().flatten() {
            if id != self.main {
                self.ids.insert(id.to_owned());
            }
        }
        if str_field(msg, "method") == Some("thread/closed")
            && let Some(id) = str_field(p, "threadId")
        {
            self.ids.remove(id);
        }
    }

    /// The adapter is done: each child still open is reported closed, once.
    fn drop_all(&mut self, emit: &Emit) {
        for id in std::mem::take(&mut self.ids) {
            emit(&json!({ "method": "thread/closed", "params": { "threadId": id } }).to_string());
        }
    }
}

/// Whether `thread/start`'s error says Codex doesn't take dynamic tools (`/dynamic.?tools|experimental|unknown
/// field/i`).
fn refuses_dynamic_tools(said: &str) -> bool {
    let lower = said.to_lowercase();
    let dynamic = lower.match_indices("dynamic").any(|(at, _)| {
        let rest = &lower[at + "dynamic".len()..];
        rest.starts_with("tools")
            || rest
                .chars()
                .next()
                .is_some_and(|c| c != '\n' && rest[c.len_utf8()..].starts_with("tools"))
    });
    dynamic || lower.contains("experimental") || lower.contains("unknown field")
}

/// `thread/start`, with the board's tools as dynamic tools. A Codex that doesn't take dynamic tools starts the thread
/// without them, with the board's MCP server (`board`, which the launch left in `mcp.json` for this) instead, and says
/// so: a warning, and a `huntaway/boardTools {"dynamic": false}` notification.
async fn start_thread(
    server: &AppServer,
    params: &Map<String, Value>,
    tools: Option<&Value>,
    board: Option<&Value>,
    emit: &Emit,
) -> Result<Value, AppServerError> {
    let Some(tools) = tools else {
        return server
            .request("thread/start", Value::Object(params.clone()))
            .await;
    };
    let mut with = params.clone();
    with.insert("dynamicTools".into(), json!([tools]));
    let first = server.request("thread/start", Value::Object(with)).await;
    let err = match first {
        Ok(v) => return Ok(v),
        Err(e) => e,
    };
    let said = error_text(&err);
    if !refuses_dynamic_tools(&said) {
        return Err(err);
    }
    let how = if board.is_some() {
        "they're on the board's MCP server instead"
    } else {
        "the agent hasn't them"
    };
    emit(
        &json!({ "method": "warning", "params": { "message": format!("This Codex doesn't take the board's tools as dynamic tools ({said}), so {how}.") } })
            .to_string(),
    );
    emit(&json!({ "method": BOARD_TOOLS_METHOD, "params": { "dynamic": false } }).to_string());
    let Some(board) = board else {
        return server
            .request("thread/start", Value::Object(params.clone()))
            .await;
    };
    let mut config = params
        .get("config")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut servers = config
        .get("mcp_servers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    servers.insert(BOARD_SERVER.into(), board.clone());
    config.insert("mcp_servers".into(), Value::Object(servers));
    let mut with = params.clone();
    with.insert("config".into(), Value::Object(config));
    server.request("thread/start", Value::Object(with)).await
}

/// Start a turn with `text` as its input; its id.
async fn start_turn(
    server: &AppServer,
    thread: &str,
    spec: &CodexSpec,
    model: Option<&str>,
    read_only: bool,
    text: &str,
) -> Result<String, AdapterError> {
    let mut turn = Map::new();
    turn.insert("threadId".into(), thread.into());
    turn.insert(
        "input".into(),
        json!([{ "type": "text", "text": text, "text_elements": [] }]),
    );
    turn.insert("summary".into(), "detailed".into());
    if let Some(e) = &spec.effort {
        turn.insert("effort".into(), e.clone().into());
    }
    if read_only {
        turn.insert("sandboxPolicy".into(), json!({ "type": "readOnly" }));
    }
    if spec.plan
        && let Some(model) = model
    {
        turn.insert(
            "collaborationMode".into(),
            json!({ "mode": "plan", "settings": { "model": model, "reasoning_effort": spec.effort } }),
        );
    }
    let r = server.request("turn/start", Value::Object(turn)).await?;
    match str_field(field(&r, "turn"), "id") {
        Some(id) => Ok(id.to_owned()),
        None => fail("turn/start returned no turn id"),
    }
}

/// What the main loop says on the adapter's stderr, and the board's version.
struct Said {
    warn: Emit,
    version: String,
}

/// One event of the main loop: a message from the app-server (None once it is gone), or a line of input (None once it
/// ends).
enum Event {
    Msg(Option<Value>),
    Line(Option<Input>),
}

/// Run the adapter for the spec at `spec_path`. Done once the run's work is (the caller exits then).
pub async fn run_adapter(spec_path: &str, mut io: AdapterIo) -> Result<(), AdapterError> {
    let emit = io.write_line.clone();
    let raw = std::fs::read_to_string(spec_path)
        .map_err(|e| AdapterError(format!("reading codex.json: {e}")))?;
    let spec = huntaway_store::json_text::from_str::<Value>(&raw)
        .ok()
        .and_then(|v| spec_from_json(&v));
    let Some(spec) = spec else {
        return fail("codex.json isn't a run's spec");
    };
    let dir = Path::new(spec_path).parent().unwrap_or(Path::new("."));
    let mcp_raw = std::fs::read_to_string(dir.join("mcp.json"))
        .map_err(|e| AdapterError(format!("reading mcp.json: {e}")))?;
    let mcp_json: Value = huntaway_store::json_text::from_str(&mcp_raw).unwrap_or(Value::Null);

    // The input: its lines as they come, ended by None.
    let (inputs_tx, mut inputs) = mpsc::unbounded_channel::<Option<Input>>();
    let prompt = if spec.input {
        let mut stdin = std::mem::replace(&mut io.stdin, Box::new(tokio::io::empty()));
        tokio::spawn(async move {
            let mut line = String::new();
            loop {
                line.clear();
                match stdin.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let text = line.trim_end_matches(['\n', '\r']);
                        if let Some(input) = input_of(text) {
                            let _ = inputs_tx.send(Some(input));
                        }
                    }
                }
            }
            let _ = inputs_tx.send(None);
        });
        match inputs.recv().await.flatten() {
            Some(Input::User { text, .. }) => text,
            _ => return fail("the run's input didn't start with the prompt"),
        }
    } else {
        drop(inputs_tx);
        let mut all = String::new();
        let _ = io.stdin.read_to_string(&mut all).await;
        all
    };

    let mut servers = Map::new();
    let all = mcp_json
        .get("mcpServers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut names: Vec<&String> = all.keys().collect();
    names.sort();
    for name in names {
        let entry = &all[name];
        let disabled = spec.disabled_on(name);
        let Some(cfg) = mcp_server_config(
            name,
            entry,
            spec.approved_mcp_servers.contains(name),
            &disabled,
            spec.review_waits,
        ) else {
            if let Some(t) = str_field(entry, "type")
                && !["stdio", "http", "streamable-http"].contains(&t)
            {
                (io.warn)(&format!(
                    "skipping MCP server {name}: Codex doesn't support {t} servers"
                ));
            }
            continue;
        };
        // The user's approval rules may ask about its calls, or turn it off.
        let held = match &spec.approval_rules {
            None => Some(cfg),
            Some(rules) => codex_server(rules, name, &cfg),
        };
        if let Some(held) = held {
            servers.insert(name.clone(), Value::Object(held));
        }
    }
    let cwd = expand(&spec.cwd, &io.home);
    // CODEX_HOME comes from the shim's environment, if the config has its own.
    let server = AppServer::start(&AppServerOptions {
        program: io.program.clone(),
        overrides: spec.config_overrides.clone().unwrap_or_default(),
        cwd: cwd.clone(),
        inherit_stderr: io.inherit_stderr,
        ..AppServerOptions::default()
    })?;
    let mut requests = Requests {
        open: HashMap::new(),
        answers: spec.requests_on_output && spec.input,
    };
    let mut children: Option<ChildThreads> = None;
    let said = Said {
        warn: io.warn.clone(),
        version: io.version.clone(),
    };
    let result = drive(
        &spec,
        &said,
        &emit,
        &server,
        &mut requests,
        &mut children,
        &mut inputs,
        servers,
        &cwd,
        prompt,
    )
    .await;
    // As the old adapter's drop: the children it can no longer report are closed.
    if let Some(kids) = &mut children {
        kids.drop_all(&emit);
    }
    drop(server);
    result
}

#[allow(clippy::too_many_arguments)]
async fn drive(
    spec: &CodexSpec,
    io: &Said,
    emit: &Emit,
    server: &AppServer,
    requests: &mut Requests,
    children: &mut Option<ChildThreads>,
    inputs: &mut mpsc::UnboundedReceiver<Option<Input>>,
    mut servers: Map<String, Value>,
    cwd: &str,
    prompt: String,
) -> Result<(), AdapterError> {
    server.initialize(&io.version).await?;
    if let Some(dir) = &spec.skills_dir
        && let Err(e) = server
            .request("skills/extraRoots/set", json!({ "extraRoots": [dir] }))
            .await
    {
        (io.warn)(&format!(
            "couldn't add the project's skills: {}",
            error_text(&e)
        ));
    }
    // A new thread given the board's tools as dynamic tools has the board's MCP server only if Codex won't take them.
    let fresh = spec.thread_id.is_none();
    let mut board: Option<Value> = None;
    if fresh && spec.board_tools.is_some() {
        board = servers.shift_remove(BOARD_SERVER);
    }
    let params = thread_params(spec, cwd, &servers);
    let started = match &spec.thread_id {
        Some(t) => {
            let mut p = params.clone();
            p.insert("threadId".into(), t.clone().into());
            p.insert("excludeTurns".into(), true.into());
            server.request("thread/resume", Value::Object(p)).await?
        }
        None => {
            start_thread(
                server,
                &params,
                spec.board_tools.as_ref(),
                board.as_ref(),
                emit,
            )
            .await?
        }
    };
    let Some(thread_id) = str_field(field(&started, "thread"), "id").map(str::to_owned) else {
        return fail("no thread id");
    };
    if let (Some(before), Some(_)) = (&spec.revert_before_turn, &spec.thread_id)
        && let Err(e) = server
            .request(
                "thread/revert",
                json!({ "threadId": thread_id, "beforeTurnId": before }),
            )
            .await
    {
        return fail(format!(
            "couldn't take the conversation back to before the turn a rewind went back to: {}",
            error_text(&e)
        ));
    }
    // A Codex without permission profiles ignores ours: its turns are made read-only instead.
    let read_only = uses_profile(spec)
        && str_field(field(&started, "activePermissionProfile"), "id") != Some(REVIEW_PROFILE);
    if read_only {
        (io.warn)(&format!(
            "codex didn't take the {REVIEW_PROFILE} permission profile, so the sandbox is read-only"
        ));
    }
    // So the session is known even if `thread/started` is missed.
    if fresh {
        emit(
            &json!({ "method": "thread/started", "params": { "thread": { "id": thread_id } } })
                .to_string(),
        );
    }

    // Items seen so far, for approvals that only name theirs.
    let mut items: HashMap<String, Value> = HashMap::new();
    *children = Some(ChildThreads {
        ids: BTreeSet::new(),
        main: thread_id.clone(),
    });
    // A notification or request from the app-server: requests go to the board, the notifications worth keeping to
    // stdout. True for requests.
    let mut on_incoming =
        |msg: &Value, requests: &mut Requests, children: &mut Option<ChildThreads>| -> bool {
            if let Some(kids) = children {
                kids.observe(msg);
            }
            let method = str_field(msg, "method").unwrap_or("");
            let p = field(msg, "params");
            if msg.get("id").is_some() {
                let item = str_field(p, "itemId").and_then(|i| items.get(i)).cloned();
                requests.asked(server, emit, msg, item.as_ref());
                return true;
            }
            if method == "item/started" {
                let item = field(p, "item");
                if let Some(id) = str_field(item, "id") {
                    items.insert(id.to_owned(), item.clone());
                }
            }
            if method == "serverRequest/resolved" {
                requests.resolved(emit, msg);
            } else if KEPT_METHODS.contains(&method) {
                emit(&msg.to_string());
            }
            false
        };

    if spec.compact {
        server
            .request("thread/compact/start", json!({ "threadId": thread_id }))
            .await?;
        while let Some(msg) = server.next().await {
            if on_incoming(&msg, requests, children) {
                continue;
            }
            let method = str_field(&msg, "method");
            if matches!(method, Some("turn/completed" | "thread/compacted"))
                && own_thread(field(&msg, "params"), Some(&thread_id))
            {
                return Ok(());
            }
        }
        return fail("codex app-server exited before compacting the conversation");
    }

    let model = spec
        .model
        .clone()
        .or_else(|| str_field(&started, "model").map(str::to_owned));
    // For the board's count of the tokens each model used.
    if let Some(m) = &model {
        emit(
            &json!({ "method": MODEL_METHOD, "params": { "threadId": thread_id, "model": m } })
                .to_string(),
        );
    }
    // Echo a message back once the model has taken it in, shaped like Claude Code's `--replay-user-messages`.
    let replay = |id: &str, text: &str| {
        emit(&json!({ "type": "user", "isReplay": true, "uuid": id, "message": { "role": "user", "content": text } }).to_string());
    };

    let mut turn_id: Option<String> = Some(
        start_turn(
            server,
            &thread_id,
            spec,
            model.as_deref(),
            read_only,
            &prompt,
        )
        .await?,
    );
    // Steered into the turn, but the model hasn't acted since: (uuid, text).
    let mut steered: Vec<(String, String)> = vec![];
    let mut input_open = spec.input;
    let mut lines_done = !spec.input;
    loop {
        let got = tokio::select! {
            biased;
            m = server.next() => Event::Msg(m),
            l = inputs.recv(), if !lines_done => Event::Line(l.flatten()),
        };
        match got {
            Event::Msg(None) => {
                let status = tokio::time::timeout(Duration::from_secs(1), server.exited())
                    .await
                    .ok();
                return fail(format!(
                    "codex app-server exited before the turn ended{}",
                    status.map(|s| format!(" ({s})")).unwrap_or_default()
                ));
            }
            Event::Msg(Some(msg)) => {
                let method = str_field(&msg, "method").unwrap_or("").to_owned();
                let p = field(&msg, "params").clone();
                // The model has moved on, so it has seen what was steered in before.
                if method == "item/started"
                    && own_thread(&p, Some(&thread_id))
                    && str_field(field(&p, "item"), "type") != Some("userMessage")
                {
                    for (id, text) in std::mem::take(&mut steered) {
                        replay(&id, &text);
                    }
                }
                if on_incoming(&msg, requests, children) {
                    continue;
                }
                if method == "turn/completed"
                    && own_thread(&p, Some(&thread_id))
                    && turn_id.is_some()
                    && str_field(field(&p, "turn"), "id") == turn_id.as_deref()
                {
                    turn_id = None;
                    // Steered in too late to be acted on (or the turn was interrupted): they start the next turn.
                    if !steered.is_empty() {
                        let taken = std::mem::take(&mut steered);
                        let text: Vec<&str> = taken.iter().map(|(_, t)| t.as_str()).collect();
                        turn_id = Some(
                            start_turn(
                                server,
                                &thread_id,
                                spec,
                                model.as_deref(),
                                read_only,
                                &text.join("\n\n"),
                            )
                            .await?,
                        );
                        for (id, text) in &taken {
                            replay(id, text);
                        }
                    } else if !input_open {
                        return Ok(());
                    }
                }
            }
            Event::Line(None) => {
                lines_done = true;
                input_open = false;
                requests.closed(server);
                if turn_id.is_none() {
                    return Ok(());
                }
            }
            Event::Line(Some(Input::Response { id, result, error })) => {
                requests.answered(server, &id, result, error);
            }
            Event::Line(Some(Input::User { id, text })) => {
                if let Some(turn) = &turn_id {
                    let steer = json!({
                        "threadId": thread_id,
                        "expectedTurnId": turn,
                        "clientUserMessageId": id,
                        "input": [{ "type": "text", "text": text, "text_elements": [] }],
                    });
                    // The turn is over already: this starts the next one, when it ends.
                    if let Err(e) = server.request("turn/steer", steer).await {
                        (io.warn)(&format!(
                            "steering failed, sending it as the next turn: {}",
                            error_text(&e)
                        ));
                    }
                    steered.push((id, text));
                } else {
                    turn_id = Some(
                        start_turn(server, &thread_id, spec, model.as_deref(), read_only, &text)
                            .await?,
                    );
                    replay(&id, &text);
                }
            }
            Event::Line(Some(Input::Interrupt)) => {
                if let Some(turn) = &turn_id
                    && let Err(e) = server
                        .request(
                            "turn/interrupt",
                            json!({ "threadId": thread_id, "turnId": turn }),
                        )
                        .await
                {
                    (io.warn)(&format!("interrupting the turn failed: {}", error_text(&e)));
                }
            }
        }
    }
}

/// A whole line to `fd` (1 or 2), at once: nothing is lost when the process exits, and no line is split by another.
fn write_all(err: bool, text: &str) {
    let bytes = format!("{text}\n");
    let r = if err {
        std::io::stderr().lock().write_all(bytes.as_bytes())
    } else {
        let mut out = std::io::stdout().lock();
        out.write_all(bytes.as_bytes()).and_then(|()| out.flush())
    };
    // A reader that's gone (EPIPE) ends the writing.
    let _ = r;
}

/// `huntaway-rs codex-run <run dir>/codex.json`: the exit code.
pub fn main(args: &[String]) -> i32 {
    let Some(spec) = args.first().filter(|s| !s.is_empty()).cloned() else {
        write_all(
            true,
            "huntaway codex-run: usage: huntaway codex-run <run dir>/codex.json",
        );
        return 1;
    };
    let program = std::env::var("HUNTAWAY_CODEX_BIN").unwrap_or_else(|_| "codex".into());
    let home = std::env::var("HOME").unwrap_or_default();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            write_all(true, &format!("huntaway codex-run: {e}"));
            return 1;
        }
    };
    let io = AdapterIo {
        stdin: Box::new(tokio::io::BufReader::new(tokio::io::stdin())),
        write_line: Arc::new(|l: &str| write_all(false, l)),
        warn: Arc::new(|l: &str| write_all(true, l)),
        program,
        home,
        version: huntaway_platform::config::VERSION.to_owned(),
        inherit_stderr: true,
    };
    let code = match runtime.block_on(run_adapter(&spec, io)) {
        Ok(()) => 0,
        Err(AdapterError(reason)) => {
            write_all(true, &format!("huntaway codex-run: {reason}"));
            1
        }
    };
    // Its stdin may still be open (the board's input file): the process ends here.
    runtime.shutdown_background();
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_with_a_cut_emoji_reads_as_json_parse_reads_it() {
        let line = r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"hi \ud83d"}}"#;
        assert_eq!(
            input_of(line),
            Some(Input::User {
                id: "u1".into(),
                text: "hi \u{FFFD}".into(),
            })
        );
    }
}

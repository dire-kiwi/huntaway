//! `huntaway codex-run`: a run's program that has Codex's app-server do its turns. It takes the board's lines on its
//! input, and writes the app-server's own on its output.

use std::collections::{BTreeSet, HashMap};

use serde_json::{Value, json};
use tokio::io::AsyncRead;
use tokio::process::Command;
use tokio::sync::mpsc::UnboundedReceiver;

use super::items::{BOARD_TOOLS, MODEL, list, own_thread, text_of};
use super::rpc::{AppServer, Incoming};
use super::servers;
use super::spec::{REVIEW_PROFILE, Spec};
use super::translate::KEPT;
use crate::agents::access::BOARD_SERVER;
use crate::agents::adapter::{Input, Out, read_input, replayed};
use crate::platform::config::expand;
use crate::platform::json;

/// Where it runs.
pub struct Place<'a> {
    pub program: &'a str,
    pub home: &'a str,
    pub version: &'a str,
}

fn decline(server: &AppServer, asked: &Value) {
    let (id, p) = (&asked["id"], &asked["params"]);
    let answer = match text_of(asked, "method") {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => json!({"decision": "decline"}),
        "item/permissions/requestApproval" => json!({"permissions": {}, "scope": "turn"}),
        "mcpServer/elicitation/request" => json!({"action": "decline"}),
        "item/tool/requestUserInput" => json!({"answers": {}}),
        "item/tool/call" => {
            let text = format!("The board's {} tool isn't available in this run.", text_of(p, "tool"));
            json!({"contentItems": [{"type": "inputText", "text": text}], "success": false})
        }
        method => return server.respond_error(id, &format!("Method not supported by Huntaway: {method}")),
    };
    server.respond(id, &answer);
}

/// What Codex asked and has no answer to yet.
struct Requests {
    open: Vec<Value>,
    /// Whether there is a board that answers.
    answers: bool,
}
impl Requests {
    fn asked(&mut self, server: &AppServer, out: &Out, mut asked: Value, item: Option<&Value>) {
        if !self.answers {
            return decline(server, &asked);
        }
        self.open.push(asked.clone());
        if let Some(item) = item {
            asked["item"] = item.clone();
        }
        out.emit(&asked);
    }
    fn take(&mut self, id: &Value) -> bool {
        let at = self.open.iter().position(|r| r["id"] == *id);
        at.map(|at| self.open.remove(at)).is_some()
    }
    fn closed(&mut self, server: &AppServer) {
        self.answers = false;
        self.open.drain(..).for_each(|asked| decline(server, &asked));
    }
    fn answered(&mut self, server: &AppServer, id: &Value, result: &Value, error: &Value) {
        if !self.take(id) {
            return;
        }
        if error.is_null() {
            server.respond(id, result);
        } else {
            server.respond_error(id, error["message"].as_str().unwrap_or("the board couldn't answer this"));
        }
    }
}

/// The threads of the subagents, which end with the run.
struct Children {
    main: String,
    ids: BTreeSet<String>,
    out: Out,
}
impl Children {
    fn observe(&mut self, msg: &Value) {
        let (p, item) = (&msg["params"], &msg["params"]["item"]);
        let named = [&p["threadId"], &p["thread"]["id"], &item["agentThreadId"]];
        let ids = named.into_iter().chain(list(&item["receiverThreadIds"])).filter_map(Value::as_str);
        self.ids.extend(ids.filter(|id| *id != self.main).map(str::to_owned));
        if msg["method"] == "thread/closed" {
            self.ids.remove(text_of(p, "threadId"));
        }
    }
}
impl Drop for Children {
    fn drop(&mut self) {
        for id in &self.ids {
            self.out.emit(&json!({"method": "thread/closed", "params": {"threadId": id}}));
        }
    }
}

async fn start_thread(server: &AppServer, out: &Out, params: &mut Value, tools: Option<&Value>, board: Option<Value>) -> Result<Value, String> {
    let Some(tools) = tools else { return server.request("thread/start", params).await };
    let mut with = params.clone();
    with["dynamicTools"] = json!([tools]);
    let said = match server.request("thread/start", &with).await {
        Ok(started) => return Ok(started),
        Err(said) => said,
    };
    let low = said.to_lowercase();
    if !["dynamictools", "dynamic tools", "dynamic_tools", "dynamic-tools", "experimental", "unknown field"].iter().any(|w| low.contains(w)) {
        return Err(said);
    }
    let how = if board.is_some() { "they're on the board's MCP server instead" } else { "the agent hasn't them" };
    let why = format!("This Codex doesn't take the board's tools as dynamic tools ({said}), so {how}.");
    out.emit(&json!({"method": "warning", "params": {"message": why}}));
    out.emit(&json!({"method": BOARD_TOOLS, "params": {"dynamic": false}}));
    if let Some(board) = board {
        params["config"]["mcp_servers"][BOARD_SERVER] = board;
    }
    server.request("thread/start", params).await
}

/// A conversation that is open, and what is known of what it does.
struct Session<'a> {
    server: AppServer,
    out: Out,
    spec: &'a Spec,
    thread: String,
    model: Option<String>,
    read_only: bool,
    requests: Requests,
    children: Children,
    items: HashMap<String, Value>,
}
impl Session<'_> {
    async fn start(&self, said: &str) -> Result<String, String> {
        let mut turn = json!({"threadId": self.thread, "input": [{"type": "text", "text": said, "text_elements": []}], "summary": "detailed"});
        if let Some(effort) = &self.spec.effort {
            turn["effort"] = json!(effort);
        }
        if self.read_only {
            turn["sandboxPolicy"] = json!({"type": "readOnly"});
        }
        if let Some(model) = self.model.as_ref().filter(|_| self.spec.plan) {
            turn["collaborationMode"] = json!({"mode": "plan", "settings": {"model": model, "reasoning_effort": self.spec.effort}});
        }
        let started = self.server.request("turn/start", &turn).await?;
        started["turn"]["id"].as_str().map(str::to_owned).ok_or_else(|| "turn/start returned no turn id".into())
    }

    /// Passes a line of the app-server's on; whether it was a request.
    fn passed_on(&mut self, msg: Value) -> bool {
        self.children.observe(&msg);
        let p = &msg["params"];
        if msg.get("id").is_some() {
            let item = p["itemId"].as_str().and_then(|id| self.items.get(id));
            self.requests.asked(&self.server, &self.out, msg, item);
            return true;
        }
        match text_of(&msg, "method") {
            "serverRequest/resolved" => {
                if self.requests.take(&p["requestId"]) {
                    self.out.emit(&msg);
                }
                return false;
            }
            "item/started" => {
                if let Some(id) = p["item"]["id"].as_str() {
                    self.items.insert(id.to_owned(), p["item"].clone());
                }
            }
            _ => {}
        }
        if KEPT.contains(&text_of(&msg, "method")) {
            self.out.emit(&msg);
        }
        false
    }

    async fn compact(&mut self, mut incoming: Incoming) -> Result<(), String> {
        self.server.request("thread/compact/start", &json!({"threadId": self.thread})).await?;
        while let Some(msg) = incoming.recv().await {
            let ends = matches!(text_of(&msg, "method"), "turn/completed" | "thread/compacted") && own_thread(&msg["params"], Some(&self.thread));
            if !self.passed_on(msg) && ends {
                return Ok(());
            }
        }
        Err("codex app-server exited before compacting the conversation".into())
    }

    /// Does turns until the board has nothing more to say: one for the prompt, and more for what comes after it.
    async fn turns(&mut self, prompt: &str, mut incoming: Incoming, mut inputs: UnboundedReceiver<Input>) -> Result<(), String> {
        if self.model.is_some() {
            self.out.emit(&json!({"method": MODEL, "params": {"threadId": self.thread, "model": self.model}}));
        }
        let mut turn = Some(self.start(prompt).await?);
        // The messages given to a turn at work, until it goes on with them.
        let mut steered: Vec<(String, String)> = vec![];
        let mut open = self.spec.input;
        loop {
            tokio::select! {
                msg = incoming.recv() => {
                    let Some(msg) = msg else {
                        let how = self.server.exited().await.map(|s| format!(" ({s})")).unwrap_or_default();
                        return Err(format!("codex app-server exited before the turn ended{how}"));
                    };
                    let (method, p) = (text_of(&msg, "method").to_owned(), msg["params"].clone());
                    let own = own_thread(&p, Some(&self.thread));
                    if method == "item/started" && own && p["item"]["type"] != "userMessage" {
                        steered.drain(..).for_each(|(id, text)| self.out.emit(&replayed(&id, &text)));
                    }
                    if self.passed_on(msg) || method != "turn/completed" || !own || turn.is_none() || p["turn"]["id"].as_str() != turn.as_deref() {
                        continue;
                    }
                    turn = None;
                    if !steered.is_empty() {
                        let said: Vec<&str> = steered.iter().map(|(_, text)| text.as_str()).collect();
                        turn = Some(self.start(&said.join("\n\n")).await?);
                        steered.drain(..).for_each(|(id, text)| self.out.emit(&replayed(&id, &text)));
                    } else if !open {
                        return Ok(());
                    }
                }
                input = inputs.recv(), if open => match input {
                    None => {
                        open = false;
                        self.requests.closed(&self.server);
                        if turn.is_none() {
                            return Ok(());
                        }
                    }
                    Some(Input::Response { id, result, error }) => self.requests.answered(&self.server, &id, &result, &error),
                    Some(Input::User { id, text }) => {
                        if let Some(at) = &turn {
                            let given = json!([{"type": "text", "text": text, "text_elements": []}]);
                            let steer = json!({"threadId": self.thread, "expectedTurnId": at, "clientUserMessageId": id, "input": given});
                            if let Err(why) = self.server.request("turn/steer", &steer).await {
                                self.out.warn(&format!("steering failed, sending it as the next turn: {why}"));
                            }
                            steered.push((id, text));
                        } else {
                            turn = Some(self.start(&text).await?);
                            self.out.emit(&replayed(&id, &text));
                        }
                    }
                    Some(Input::Interrupt) => if let Some(at) = &turn {
                        let asked = self.server.request("turn/interrupt", &json!({"threadId": self.thread, "turnId": at})).await;
                        if let Err(why) = asked {
                            self.out.warn(&format!("interrupting the turn failed: {why}"));
                        }
                    }
                }
            }
        }
    }
}

/// Runs a run by its spec, a file in the run's folder.
pub async fn run(path: &str, place: &Place<'_>, input: impl AsyncRead + Unpin + Send + 'static, out: Out) -> Result<(), String> {
    let read = |file: &std::path::Path, what: &str| std::fs::read_to_string(file).map_err(|e| format!("reading {what}: {e}"));
    let path = std::path::Path::new(path);
    let spec: Option<Spec> = json::from_str(&read(path, "codex.json")?).ok();
    let spec = spec.filter(|s| !s.cwd.is_empty()).ok_or("codex.json isn't a run's spec")?;
    let mcp: Value = json::from_str(&read(&path.with_file_name("mcp.json"), "mcp.json")?).unwrap_or_default();
    let (prompt, inputs) = read_input(input, spec.input).await?;

    let mut given = serde_json::Map::new();
    let mut all: Vec<(&String, &Value)> = mcp["mcpServers"].as_object().into_iter().flatten().collect();
    all.sort_by_key(|(name, _)| *name);
    for (name, entry) in all {
        let disabled = spec.disabled_mcp_tools.get(name).map_or(&[][..], Vec::as_slice);
        let Some(config) = servers::config(name, entry, spec.approved_mcp_servers.contains(name), disabled, spec.review_waits) else {
            if let Some(kind) = entry["type"].as_str().filter(|t| !["stdio", "http", "streamable-http"].contains(t)) {
                out.warn(&format!("skipping MCP server {name}: Codex doesn't support {kind} servers"));
            }
            continue;
        };
        let config = match &spec.approval_rules {
            Some(rules) => servers::with_rules(rules, name, config),
            None => Some(config),
        };
        given.extend(config.map(|c| (name.clone(), c)));
    }
    let cwd = expand(&spec.cwd, place.home);
    let mut command = Command::new(place.program);
    command.current_dir(&cwd);
    let (server, incoming) = AppServer::start(place.program, command, &spec.config_overrides, false)?;
    server.initialize(place.version).await?;
    if let Some(dir) = &spec.skills_dir
        && let Err(why) = server.request("skills/extraRoots/set", &json!({"extraRoots": [dir]})).await
    {
        out.warn(&format!("couldn't add the project's skills: {why}"));
    }

    let board = if spec.thread_id.is_none() && spec.board_tools.is_some() { given.remove(BOARD_SERVER) } else { None };
    let mut params = spec.thread_params(&cwd, &given);
    let started = match &spec.thread_id {
        Some(id) => {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            server.request("thread/resume", &params).await?
        }
        None => start_thread(&server, &out, &mut params, spec.board_tools.as_ref(), board).await?,
    };
    let thread = started["thread"]["id"].as_str().ok_or("no thread id")?.to_owned();
    if let Some(turn) = spec.revert_before_turn.as_ref().filter(|_| spec.thread_id.is_some()) {
        let back = server.request("thread/revert", &json!({"threadId": thread, "beforeTurnId": turn})).await;
        back.map_err(|why| format!("couldn't take the conversation back to before the turn a rewind went back to: {why}"))?;
    }
    let read_only = spec.uses_profile() && started["activePermissionProfile"]["id"] != REVIEW_PROFILE;
    if read_only {
        out.warn(&format!("codex didn't take the {REVIEW_PROFILE} permission profile, so the sandbox is read-only"));
    }
    if spec.thread_id.is_none() {
        out.emit(&json!({"method": "thread/started", "params": {"thread": {"id": thread}}}));
    }
    let mut session = Session {
        server,
        spec: &spec,
        model: spec.model.clone().or_else(|| started["model"].as_str().map(str::to_owned)),
        read_only,
        requests: Requests { open: vec![], answers: spec.requests_on_output && spec.input },
        children: Children { main: thread.clone(), ids: BTreeSet::new(), out: out.clone() },
        items: HashMap::new(),
        thread,
        out,
    };
    if spec.compact { session.compact(incoming).await } else { session.turns(&prompt, incoming, inputs).await }
}

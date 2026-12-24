//! What Codex's app-server prints, a line at a time, as a thread's events and as what the run has to know of it.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

use super::items::{BOARD_TOOLS, MODEL, list, own_thread, shown_at_start, subagent_id, text_of, tool_output, tool_use};
use crate::agents::access::BOARD_SERVERS;
use crate::agents::claude::tools::{RESULT_MAX, TurnResult, fields, give, str_of, truncate, turn_result, uint};
use crate::agents::claude::translate::Problem;
use crate::platform::json;
use crate::threads::store::{Meta, Written, patched, write_id};

/// What the adapter passes on of what the app-server says.
pub const KEPT: [&str; 16] = [
    "thread/started",
    "thread/status/changed",
    "thread/closed",
    "turn/started",
    "turn/completed",
    "turn/plan/updated",
    "item/started",
    "item/completed",
    "item/agentMessage/delta",
    "thread/compacted",
    "thread/tokenUsage/updated",
    "account/rateLimits/updated",
    "error",
    "warning",
    "model/rerouted",
    "mcpServer/startupStatus/updated",
];
const DESCRIPTION_MAX: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Said {
        method: String,
        params: Value,
        at_ms: Option<i64>,
    },
    /// Something it asks, as it came.
    Request(Value),
    /// A request that needs no answer any more.
    Resolved(Value),
    /// Which model it runs on.
    Model,
    /// Whether it took the board's tools as its own.
    BoardTools(Option<bool>),
    /// A message it has now.
    Echo(Option<String>),
}
impl Line {
    /// Whether it may end a turn, so that `Ctx` has a number of the thread's.
    pub fn numbered(&self) -> bool {
        matches!(self, Self::Said { method, .. } if method == "turn/completed" || method == "thread/compacted")
    }
}

pub fn decode(line: &str) -> Result<Line, Problem> {
    let Some(mut v) = json::from_str::<Value>(line).ok().filter(Value::is_object) else { return Err(Problem::NotJson) };
    let id_like = |v: &Value| v.is_number() || v.is_string();
    let Some(method) = v["method"].as_str().map(str::to_owned) else {
        return match &v["type"] {
            Value::String(t) if t == "user" && v["isReplay"] == true => Ok(Line::Echo(v["uuid"].as_str().map(str::to_owned))),
            Value::String(t) => Err(Problem::Unknown(t.clone())),
            _ => Err(Problem::Ignored),
        };
    };
    if let Some(id) = v.get("id") {
        return if id_like(id) { Ok(Line::Request(v)) } else { Err(Problem::Malformed(method)) };
    }
    let params = v["params"].take();
    Ok(match method.as_str() {
        "serverRequest/resolved" if params.is_object() => Line::Resolved(params["requestId"].clone()),
        MODEL if params["model"].is_string() => Line::Model,
        BOARD_TOOLS if params.is_object() => Line::BoardTools(params["dynamic"].as_bool()),
        "serverRequest/resolved" | MODEL | BOARD_TOOLS => return Err(Problem::Malformed(method)),
        m if KEPT.contains(&m) => Line::Said { at_ms: v["emittedAtMs"].as_i64(), method, params },
        _ => return Err(Problem::Unknown(method)),
    })
}

/// A thread's items as its lines are read against.
#[derive(Clone, Debug, Default)]
pub struct State {
    calls: HashMap<String, (usize, Value)>,
    others: HashSet<String>,
    next: usize,
}
impl State {
    fn has(&self, id: &str) -> bool {
        self.calls.contains_key(id) || self.others.contains(id)
    }
    fn call(&self, id: &str) -> Option<&Value> {
        self.calls.get(id).map(|c| &c.1)
    }
    fn know(&mut self, item: &Value) {
        let id = text_of(item, "id").to_owned();
        let was = self.calls.remove(&id).map(|c| c.0);
        let at = was.unwrap_or(self.next);
        if was.is_none() && !self.others.remove(&id) {
            self.next += 1;
        }
        if item["type"] == "tool_call" {
            self.calls.insert(id, (at, item.clone()));
        } else {
            self.others.insert(id);
        }
    }
    /// Takes in what was written to the thread.
    pub fn observe<'a>(&mut self, events: impl IntoIterator<Item = &'a Value>) {
        for e in events {
            match text_of(e, "type") {
                "item.added" => self.know(&e["item"]),
                "item.updated" => {
                    if let Some((_, call)) = self.calls.get_mut(text_of(e, "item_id"))
                        && let Some(now) = patched(call, &e["patch"])
                    {
                        *call = now;
                    }
                }
                _ => {}
            }
        }
    }
    pub fn from_items<'a>(items: impl IntoIterator<Item = &'a Value>) -> Self {
        let mut state = Self::default();
        items.into_iter().for_each(|item| state.know(item));
        state
    }
    /// The agent's own calls that are still going, but for its subagents.
    fn open(&self) -> Vec<String> {
        let going = |c: &Value| c["parent_id"].is_null() && (c["status"] == "running" || c["status"] == "pending") && c["kind"] != "subagent";
        let mut open: Vec<_> = self.calls.iter().filter(|(_, (_, c))| going(c)).map(|(id, (at, _))| (*at, id.clone())).collect();
        open.sort_unstable();
        open.into_iter().map(|(_, id)| id).collect()
    }
}

/// Where a line is taken in.
#[derive(Clone, Debug, Default)]
pub struct Ctx {
    pub session: Option<String>,
    pub compact: bool,
    pub at: String,
    pub write_no: i64,
    pub stopping: bool,
    pub saw_result: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    SessionStarted(String),
    TurnStarted(String),
    TurnEnded {
        error: Option<String>,
        interrupted: bool,
        usage_limit: bool,
    },
    PreviewReset,
    PreviewText(String),
    /// It works, so it waits for nothing.
    Working,
    SubagentEnded {
        call: String,
        status: &'static str,
        summary: Option<String>,
    },
    Notice {
        text: String,
        detail: Option<String>,
    },
    RateLimits(Value),
    TokenUsage(Value),
    Compacted {
        by_user: bool,
    },
    ToolDone,
    Echoed(String),
    BoardToolsRefused,
}

#[derive(Debug, Default)]
pub struct Translated {
    pub written: Written,
    pub effects: Vec<Effect>,
}

struct Step<'a> {
    s: &'a mut State,
    ctx: &'a Ctx,
    out: Translated,
}

pub fn translate(state: &mut State, line: &Line, ctx: &Ctx) -> Translated {
    let mut step = Step { s: state, ctx, out: Translated::default() };
    match line {
        Line::Echo(Some(uuid)) => step.does(Effect::Echoed(uuid.clone())),
        Line::BoardTools(Some(false)) => step.does(Effect::BoardToolsRefused),
        Line::Said { method, params, at_ms } => step.said(method, params, *at_ms),
        _ => {}
    }
    step.out
}

fn is_wait_tool(name: &str) -> bool {
    let server = name.strip_prefix("mcp__").and_then(|n| n.strip_suffix("__wait"));
    server.is_some_and(|s| BOARD_SERVERS.contains(&s))
}
/// What started a subagent's thread, however it is written.
fn spawned(thread: &Value) -> (bool, &Value) {
    let source = &thread["source"];
    let sub = source.get("subAgent").or_else(|| source.get("subagent"));
    (sub.is_some(), sub.map_or(&Value::Null, |s| &s["thread_spawn"]))
}
fn sender(thread: &Value) -> Option<&str> {
    thread["parentThreadId"].as_str().or_else(|| spawned(thread).1["parent_thread_id"].as_str())
}

/// What is known of a subagent when it starts.
#[derive(Default)]
struct About<'a> {
    prompt: &'a str,
    description: &'a str,
    title: Option<&'a str>,
    model: Option<&'a str>,
    agent_type: Option<&'a str>,
}

impl Step<'_> {
    fn does(&mut self, effect: Effect) {
        self.out.effects.push(effect);
    }
    fn wrote(&mut self) {
        if let Some(event) = self.out.written.events.last() {
            self.s.observe([event]);
        }
    }
    fn add(&mut self, item: Value) {
        self.out.written.add(item);
        self.wrote();
    }
    /// Adds an item of the agent's or a subagent's that isn't there yet.
    fn put(&mut self, mut item: Value, parent: Option<&str>) {
        if !self.s.has(text_of(&item, "id")) {
            item["created_at"] = json!(self.ctx.at);
            give(&mut item, "parent_id", parent);
            self.add(item);
        }
    }
    fn update(&mut self, id: &str, patch: Value) {
        let (Some(call), Value::Object(patch)) = (self.s.call(id), patch) else { return };
        let changed = |k: &str, v: &Value| if v.is_null() { call.get(k).is_some() } else { call.get(k) != Some(v) };
        let changes: Map<String, Value> = patch.into_iter().filter(|(k, v)| changed(k, v)).collect();
        if !changes.is_empty() {
            self.out.written.change(id, changes.into());
            self.wrote();
        }
    }
    fn call_item(&self, id: &str, name: &str, input: &Value) -> Value {
        let mut item = json!({"id": id, "type": "tool_call", "status": "running", "created_at": self.ctx.at});
        for (key, value) in fields(name, input).as_object().into_iter().flatten() {
            item[key] = value.clone();
        }
        item
    }

    fn said(&mut self, method: &str, p: &Value, at_ms: Option<i64>) {
        let own = own_thread(p, self.ctx.session.as_deref());
        let item = &p["item"];
        let kind = text_of(item, "type");
        match method {
            "thread/started" => {
                let thread = &p["thread"];
                let id = thread["id"].as_str().filter(|id| self.ctx.session.as_deref() != Some(id));
                if let Some(id) = id.filter(|_| sender(thread).is_none() && !spawned(thread).0) {
                    self.does(Effect::SessionStarted(id.to_owned()));
                }
            }
            "turn/started" if own => {
                if let Some(turn) = p["turn"]["id"].as_str() {
                    self.does(Effect::TurnStarted(turn.to_owned()));
                }
                self.does(Effect::PreviewReset);
            }
            "item/agentMessage/delta" => {
                if let Some(more) = p["delta"].as_str().filter(|_| own) {
                    self.does(Effect::PreviewText(more.to_owned()));
                }
                return;
            }
            "item/started" if own => {
                if kind == "collabAgentToolCall" || tool_use(item).is_some_and(|(name, _)| !is_wait_tool(&name)) {
                    self.does(Effect::Working);
                }
                if kind == "agentMessage" {
                    self.does(Effect::PreviewReset);
                }
            }
            "item/completed" if own && (kind == "agentMessage" || kind == "plan") => self.does(Effect::PreviewReset),
            "error" => {
                if p["willRetry"] == true {
                    let why = p["error"]["message"].as_str().unwrap_or("error");
                    self.does(Effect::Notice { text: format!("Codex: {why} (retrying)"), detail: None });
                }
                return;
            }
            "warning" => {
                if let Some(why) = p["message"].as_str() {
                    self.does(Effect::Notice { text: format!("Codex: {why}"), detail: None });
                }
                return;
            }
            "mcpServer/startupStatus/updated" => {
                if p["status"] == "failed" {
                    let text = format!("MCP server {} failed to start", p["name"].as_str().unwrap_or("?"));
                    self.does(Effect::Notice { text, detail: p["error"].as_str().map(str::to_owned) });
                }
                return;
            }
            "account/rateLimits/updated" => return self.does(Effect::RateLimits(p["rateLimits"].clone())),
            "thread/tokenUsage/updated" => return self.does(Effect::TokenUsage(p.clone())),
            _ => {}
        }
        self.map(method, p, own, at_ms);
        match method {
            "item/completed" if kind == "contextCompaction" => {
                if own {
                    self.does(Effect::Compacted { by_user: self.ctx.compact });
                }
            }
            "item/completed" if tool_use(item).is_some() => self.does(Effect::ToolDone),
            "turn/completed" if own => self.finish_turn(&p["turn"]),
            "thread/compacted" if own && self.ctx.compact => self.finish_turn(&json!({"status": "completed"})),
            _ => {}
        }
    }

    fn map(&mut self, method: &str, p: &Value, own: bool, at_ms: Option<i64>) {
        let thread = p["threadId"].as_str().filter(|_| !own);
        let parent = thread.map(subagent_id);
        let parent = parent.as_deref();
        match method {
            "thread/started" => {
                let started = &p["thread"];
                if let (Some(id), Some(by)) = (started["id"].as_str(), sender(started)) {
                    let about = About {
                        prompt: text_of(started, "preview"),
                        description: text_of(started, "agentNickname"),
                        title: str_of(started, "title"),
                        agent_type: started["agentRole"].as_str().or_else(|| spawned(started).1["agent_role"].as_str()),
                        model: None,
                    };
                    self.subagent_started(id, Some(by), &about);
                }
            }
            "turn/started" => {
                if let Some(thread) = thread {
                    self.subagent_status(thread, "running", None);
                }
            }
            "item/started" => {
                let item = &p["item"];
                let kind = text_of(item, "type");
                if !shown_at_start(kind) || (kind == "collabAgentToolCall" && item["tool"] == "spawnAgent") {
                    return;
                }
                if let (Some(id), Some((name, input))) = (item["id"].as_str(), tool_use(item)) {
                    self.put(self.call_item(id, &name, &input), parent);
                }
            }
            "item/completed" => self.completed(p, parent),
            "turn/plan/updated" => {
                let step = |s: &Value| {
                    let status = match text_of(s, "status") {
                        "inProgress" => "in_progress",
                        "completed" => "completed",
                        _ => "pending",
                    };
                    json!({"content": s["step"], "status": status})
                };
                let todos = json!({"todos": list(&p["plan"]).iter().map(step).collect::<Vec<_>>()});
                let turn = p["turnId"].as_str().map(str::to_owned).or_else(|| at_ms.map(|at| at.to_string())).unwrap_or_default();
                let id = format!("plan-{}-{turn}", text_of(p, "threadId"));
                let mut item = self.call_item(&id, "TodoWrite", &todos);
                if self.s.has(&id) {
                    self.update(&id, json!({"input": item["input"], "todos": item["todos"]}));
                } else {
                    item["status"] = json!("completed");
                    item["result"] = json!({"content": ""});
                    self.put(item, parent);
                }
            }
            "turn/completed" => {
                if let Some(thread) = thread {
                    let status = match text_of(&p["turn"], "status") {
                        "completed" => "completed",
                        "interrupted" => "stopped",
                        _ => "failed",
                    };
                    self.subagent_status(thread, status, p["turn"]["error"]["message"].as_str());
                } else {
                    for id in self.s.open() {
                        self.update(&id, json!({"status": "cancelled"}));
                    }
                }
            }
            "thread/status/changed" => {
                if let Some(thread) = thread.filter(|_| p["status"]["type"] == "systemError") {
                    self.subagent_status(thread, "failed", None);
                }
            }
            "thread/closed" => {
                if let Some(thread) = thread {
                    self.subagent_status(thread, "stopped", None);
                }
            }
            _ => {}
        }
    }

    fn completed(&mut self, p: &Value, parent: Option<&str>) {
        let item = &p["item"];
        let (kind, id) = (text_of(item, "type"), text_of(item, "id"));
        self.subagent_item(p);
        match kind {
            "agentMessage" | "plan" => {
                let text = text_of(item, "text");
                if !text.trim().is_empty() {
                    self.put(json!({"id": id, "type": "assistant_message", "text": text}), parent);
                }
            }
            "reasoning" => {
                let parts = |key: &str| list(&item[key]).iter().filter_map(Value::as_str).collect::<Vec<_>>();
                let said = Some(parts("summary")).filter(|s| !s.is_empty()).unwrap_or_else(|| parts("content")).join("\n\n");
                if !said.trim().is_empty() {
                    self.put(json!({"id": id, "type": "reasoning", "text": said}), parent);
                }
            }
            "contextCompaction" => {
                let trigger = if self.ctx.compact { "manual" } else { "auto" };
                self.put(json!({"id": id, "type": "compaction", "trigger": trigger}), parent);
            }
            _ => {
                let Some((name, input)) = tool_use(item) else { return };
                self.put(self.call_item(id, &name, &input), parent);
                let (text, is_error) = tool_output(item);
                let content = truncate(&text, RESULT_MAX);
                let mut result = json!({"content": content});
                give(&mut result, "truncated", (content != text).then_some(true));
                give(&mut result, "exit_code", item["exitCode"].as_i64().filter(|_| kind == "commandExecution"));
                let status = if item["status"] == "declined" {
                    "denied"
                } else if is_error {
                    "failed"
                } else {
                    "completed"
                };
                self.update(id, json!({"status": status, "result": result}));
            }
        }
    }

    fn subagent_started(&mut self, thread: &str, by: Option<&str>, about: &About<'_>) {
        let session = self.ctx.session.as_deref();
        if session == Some(thread) {
            return;
        }
        let id = subagent_id(thread);
        let parent = by.filter(|s| session != Some(s)).map(subagent_id);
        let or_prompt = if about.prompt.is_empty() { about.description } else { about.prompt };
        let description = truncate(about.title.unwrap_or(or_prompt), DESCRIPTION_MAX);
        let had = self.s.call(&id).cloned();
        if had.is_none() && self.s.has(&id) {
            return;
        }
        let known = had.is_some();
        let mut item = had.unwrap_or_else(|| {
            let input = json!({
                "description": description, "prompt": about.prompt, "model": about.model, "subagent_type": about.agent_type, "run_in_background": true,
            });
            self.call_item(&id, "Agent", &input)
        });
        let mut subagent = if item["subagent"].is_object() { item["subagent"].clone() } else { json!({"status": "running"}) };
        subagent["background"] = json!(true);
        give(&mut subagent, "agent_type", about.agent_type.filter(|t| !t.is_empty()));
        give(&mut subagent, "model", about.model.filter(|m| !m.is_empty()).or_else(|| str_of(&item["input"], "model")));
        let mut said = if item["metadata"].is_object() { item["metadata"].clone() } else { json!({}) };
        give(&mut said, "description", (!description.is_empty()).then_some(description));
        give(&mut said, "prompt", (!about.prompt.is_empty()).then_some(about.prompt));
        let mut patch = json!({"subagent": subagent});
        give(&mut patch, "metadata", Some(said).filter(|s| s.as_object().is_some_and(|s| !s.is_empty())));
        if item["status"] == "running" && item.get("result").is_none() {
            patch["status"] = json!("completed");
        }
        if known {
            return self.update(&id, patch);
        }
        for (key, value) in patch.as_object().into_iter().flatten() {
            item[key] = value.clone();
        }
        self.put(item, parent.as_deref());
        self.out.written.metas.insert(id, Meta { subagent_task: Some(thread.to_owned()), ..Meta::default() });
    }

    fn subagent_status(&mut self, thread: &str, status: &'static str, summary: Option<&str>) {
        let id = subagent_id(thread);
        let Some(call) = self.s.call(&id) else { return };
        let was = call.get("subagent").cloned();
        let summary = summary.map(|s| truncate(s, RESULT_MAX));
        if status != "running" {
            self.does(Effect::SubagentEnded { call: id.clone(), status, summary: summary.clone() });
        }
        let Some(mut next) = was else { return };
        if status == "running" {
            next["status"] = json!(status);
            for gone in ["summary", "ended_at"] {
                next.as_object_mut().and_then(|n| n.shift_remove(gone));
            }
        } else {
            if next["status"] == "running" {
                next["status"] = json!(status);
                if next["ended_at"].is_null() {
                    next["ended_at"] = json!(self.ctx.at);
                }
            }
            if next["background"] == true {
                give(&mut next, "summary", summary.filter(|s| !s.is_empty()));
            }
        }
        self.update(&id, json!({"subagent": next}));
    }

    /// What an item says of the subagents.
    fn subagent_item(&mut self, p: &Value) {
        let session = self.ctx.session.clone();
        let other = |t: &&str| session.as_deref() != Some(*t);
        let item = &p["item"];
        let by = item["senderThreadId"].as_str().or_else(|| p["threadId"].as_str());
        if item["type"] == "subAgentActivity" {
            let Some(thread) = item["agentThreadId"].as_str().filter(other) else { return };
            let status = match text_of(item, "kind") {
                "started" => {
                    let about = About { model: item["model"].as_str(), description: text_of(item, "agentPath"), ..About::default() };
                    self.subagent_started(thread, by, &about);
                    "running"
                }
                "completed" => "completed",
                "interrupted" => "stopped",
                _ => return,
            };
            return self.subagent_status(thread, status, None);
        }
        if item["type"] != "collabAgentToolCall" {
            return;
        }
        if item["status"] != "failed" {
            for thread in list(&item["receiverThreadIds"]).iter().filter_map(Value::as_str).filter(other) {
                match text_of(item, "tool") {
                    "spawnAgent" => {
                        let about = About { prompt: text_of(item, "prompt"), model: item["model"].as_str(), ..About::default() };
                        self.subagent_started(thread, by, &about);
                    }
                    "resumeAgent" | "sendInput" | "followupTask" => self.subagent_status(thread, "running", None),
                    "closeAgent" | "interruptAgent" => self.subagent_status(thread, "stopped", None),
                    _ => {}
                }
            }
        }
        let mut states: Vec<_> = item["agentsStates"].as_object().into_iter().flatten().filter(|(t, _)| other(&t.as_str())).collect();
        states.sort_by_key(|(thread, _)| *thread);
        for (thread, state) in states {
            let status = match text_of(state, "status") {
                "pendingInit" | "running" => "running",
                "completed" => "completed",
                "errored" | "notFound" => "failed",
                "shutdown" | "interrupted" => "stopped",
                _ => continue,
            };
            self.subagent_status(thread, status, state["message"].as_str());
        }
    }

    fn finish_turn(&mut self, turn: &Value) {
        let ctx = self.ctx;
        if ctx.compact && ctx.saw_result {
            return;
        }
        let error = match turn["status"].as_str().unwrap_or("completed") {
            "completed" => None,
            "interrupted" => Some("The turn was interrupted".to_owned()),
            status => Some(turn["error"]["message"].as_str().map_or_else(|| format!("the turn ended as {status}"), str::to_owned)),
        };
        let usage_limit = turn["error"]["codexErrorInfo"] == "usageLimitExceeded";
        let interrupted = ctx.stopping && error.is_some();
        self.does(Effect::TurnEnded { error: error.clone(), interrupted, usage_limit });
        let subtype = if error.is_none() { "success" } else { "error_during_execution" };
        let metadata = json!({"subtype": subtype, "num_turns": i32::from(!ctx.compact), "total_cost_usd": 0});
        let id = write_id(ctx.write_no);
        let result = TurnResult {
            ok: error.is_none(),
            interrupted,
            text: error.filter(|e| !e.is_empty()),
            fallback_error: subtype,
            duration_ms: uint(&turn["durationMs"]),
            compact: ctx.compact,
            metadata: metadata.as_object().cloned().unwrap_or_default(),
        };
        let (item, meta) = turn_result(&id, &ctx.at, result);
        self.add(item);
        if meta != Meta::default() {
            self.out.written.metas.insert(id, meta);
        }
    }
}

#[cfg(test)]
#[path = "translate_tests.rs"]
pub mod tests;

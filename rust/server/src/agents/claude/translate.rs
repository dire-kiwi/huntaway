//! What Claude Code prints (`--output-format stream-json`), a line at a time, as a thread's events and as what the run has to
//! know of it.

use serde_json::{Map, Value, json};

use super::state::{Call, Draft, Early, Job, State, same_session};
use super::subagents;
use super::tools::{TurnResult, fields, give, is_truncated, json_text, result_text, str_of, string, turn_result, uint};
use crate::agents::models::model_name;
use crate::threads::store::{Meta, Written, text};

const REPL_TOOL: &str = "REPL";
const REJECTED: &str = "The user doesn't want to proceed with this tool use.";
const INTERRUPTED: &str = "[Request interrupted";

/// Where a line is taken in: the number of its write, and what its turn was, for the one that ends it.
#[derive(Clone, Debug, Default)]
pub struct Ctx {
    pub write_no: i64,
    pub at: String,
    pub cost: f64,
    pub stopping: bool,
    pub compact: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    Init,
    MessageStart,
    Assistant,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    SessionStarted {
        session: String,
        code_mode: bool,
    },
    TurnStarted(From),
    TurnEnded {
        error: Option<String>,
        interrupted: bool,
        usage_limit: bool,
    },
    PreviewReset,
    PreviewText(String),
    /// Something the agent was told is in its conversation: which message, or which of its background tasks' outcome.
    Echoed {
        uuid: Option<String>,
        task: Option<String>,
    },
    AgentAt(String),
    RateLimit(Value),
    Compacted(Value),
    ModelFallback {
        from: String,
        to: String,
        refusal: bool,
    },
    ModelAnswered(String),
}

#[derive(Debug, Default)]
pub struct Translated {
    pub written: Written,
    pub effects: Vec<Effect>,
    pub warnings: Vec<(&'static str, String)>,
}

/// Why a line isn't taken in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    NotJson,
    Codex,
    /// One the board has no use for.
    Ignored,
    Unknown(String),
    Malformed(String),
}

/// Reads a line, as far as its kind and what must be in it.
pub fn decode(line: &str) -> Result<Value, Problem> {
    let Some(v) = serde_json::from_str::<Value>(line).ok().filter(Value::is_object) else { return Err(Problem::NotJson) };
    if v.get("method").is_some() {
        return Err(Problem::Codex);
    }
    let (kind, sub) = (text(&v, "type"), text(&v, "subtype"));
    let fine = match (kind, sub) {
        ("system", "status" | "hook_started" | "hook_response" | "api_retry" | "thinking_tokens") => return Err(Problem::Ignored),
        ("system", "init" | "compact_boundary" | "background_tasks_changed" | "notification")
        | ("system", "task_started" | "task_progress" | "task_updated" | "task_notification")
        | ("result" | "rate_limit_event", _) => true,
        ("system", "model_refusal_fallback" | "model_fallback") => v["original_model"].is_string() && v["fallback_model"].is_string(),
        ("stream_event", _) => v["event"]["type"].is_string(),
        ("assistant", _) => v["message"]["content"].as_array().is_some_and(|all| all.iter().all(|b| b["type"].is_string())),
        ("user", _) => v["message"]["content"].is_string() || v["message"]["content"].is_array(),
        ("control_request", _) => v["request_id"].is_string() && v["request"]["subtype"].is_string(),
        ("control_cancel_request", _) => v["request_id"].is_string(),
        ("control_response", _) => v["response"]["subtype"].is_string(),
        _ => return Err(Problem::Unknown(format!("{kind}/{sub}"))),
    };
    if fine { Ok(v) } else { Err(Problem::Malformed(format!("{kind}/{sub}"))) }
}

/// Whether a line ends its turn, so that `Ctx` says what the turn was.
pub fn ends_turn(line: &Value) -> bool {
    line["type"] == "result"
}

struct Step<'a> {
    d: Draft<'a>,
    effects: Vec<Effect>,
    ctx: &'a Ctx,
}

pub fn translate(state: &mut State, line: &Value, ctx: &Ctx) -> Translated {
    let mut step = Step { d: Draft::new(state), effects: vec![], ctx };
    match text(line, "type") {
        "system" => step.system(line),
        "stream_event" => step.stream_event(line),
        "assistant" => step.assistant(line),
        "user" => step.user(line),
        "result" => step.result(line),
        "rate_limit_event" => {
            if let Some(info) = line.get("rate_limit_info") {
                step.effects.push(Effect::RateLimit(info.clone()));
            }
        }
        _ => {}
    }
    Translated { written: step.d.written, effects: step.effects, warnings: step.d.warnings }
}

/// What a turn failed with, when it did.
pub fn result_error(line: &Value) -> Option<String> {
    let sub = line["subtype"].as_str();
    if line["is_error"] != true && sub.is_none_or(|s| s == "success") {
        return None;
    }
    Some(match (&line["result"], &line["errors"]) {
        (Value::String(text), _) => text.clone(),
        (_, Value::Array(all)) => all.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"),
        _ => format!("run ended with {}", json_text(&line["subtype"])),
    })
}

/// What the session has cost so far, and whether that counts all of it.
pub fn turn_cost(line: &Value) -> Option<(f64, Option<&str>, bool)> {
    let total = line["total_cost_usd"].as_f64()?;
    Some((total, line["session_id"].as_str(), line["modelUsage"].as_object().is_some_and(|m| !m.is_empty())))
}

/// Whether a result ends another turn than the run's own: one of a background task's outcome, or one of the run before it.
pub fn is_foreign_result(line: &Value, saw_result: bool, awaiting: bool) -> bool {
    if line["origin"]["kind"] == "task-notification" && line["num_turns"] == 0 && !saw_result {
        return true;
    }
    awaiting && (!line["origin"].is_null() || line["user_message_uuids"].as_array().is_some_and(|all| !all.is_empty()))
}

fn blocks(line: &Value) -> &[Value] {
    line["message"]["content"].as_array().map_or(&[], Vec::as_slice)
}
fn text_of(block: &Value) -> Option<&str> {
    if block["type"] == "text" { block["text"].as_str() } else { None }
}
fn thinking_of(block: &Value) -> Option<&str> {
    if block["type"] == "thinking" { block["thinking"].as_str() } else { None }
}

/// The background task whose outcome a message tells the agent.
fn task_notification(line: &Value) -> Option<String> {
    if line["origin"]["kind"] != "task-notification" || !line["parent_tool_use_id"].is_null() {
        return None;
    }
    let said = line["message"]["content"].as_str().map_or_else(|| blocks(line).iter().filter_map(text_of).collect(), str::to_owned);
    let (_, rest) = said.split_once("<task-id>")?;
    let (id, _) = rest.split_once("</task-id>")?;
    (!id.is_empty() && !id.contains('<')).then(|| id.trim().to_owned())
}

impl Step<'_> {
    fn id(&self) -> String {
        format!("legacy:{}", self.ctx.write_no)
    }
    fn id_of(&self, part: impl std::fmt::Display) -> String {
        format!("legacy:{}:{part}", self.ctx.write_no)
    }
    /// Adds an item of this line's, inside of `parent`.
    fn add(&mut self, mut item: Value, parent: Option<&str>) {
        item["created_at"] = json!(self.ctx.at);
        give(&mut item, "parent_id", parent);
        self.d.add(item);
    }

    fn system(&mut self, line: &Value) {
        match text(line, "subtype") {
            "init" => {
                if let Some(session) = string(line, "session_id") {
                    let code_mode = line["tools"].as_array().is_some_and(|t| t.iter().any(|t| t == REPL_TOOL));
                    self.effects.push(Effect::SessionStarted { session, code_mode });
                }
                self.effects.push(Effect::TurnStarted(From::Init));
            }
            "compact_boundary" => self.compact_boundary(line),
            "model_refusal_fallback" | "model_fallback" => self.model_fallback(line),
            "notification" => {
                let told = text(line, "text");
                if text(line, "key").starts_with("code-mode") && !told.is_empty() {
                    let level = Some(text(line, "color")).filter(|c| matches!(*c, "error" | "warning")).unwrap_or("info");
                    self.add(json!({"id": self.id(), "type": "notice", "level": level, "text": told}), None);
                }
            }
            "background_tasks_changed" => {}
            _ => self.job(line),
        }
    }

    fn model_fallback(&mut self, line: &Value) {
        let (original, other) = (text(line, "original_model"), text(line, "fallback_model"));
        let (from, to) = (model_name(original), model_name(other));
        let refusal = text(line, "subtype") == "model_refusal_fallback";
        let local = refusal && line["scope"] == "local";
        let said = match (refusal, local) {
            (false, _) => format!("{from} failed, so {to} answers this turn."),
            (_, true) => format!("{from}'s safeguards stopped a subagent's answer, so {to} answered it."),
            _ => format!("{from}'s safeguards flagged this session, so {to} answers it from here."),
        };
        let mut item = json!({"id": self.id(), "type": "notice", "level": "warning", "text": said});
        give(&mut item, "detail", str_of(line, "content"));
        self.add(item, None);
        if !local {
            self.effects.push(Effect::ModelFallback { from: original.to_owned(), to: other.to_owned(), refusal });
        }
    }

    fn usage_limit(&mut self, line: &Value) {
        let info = &line["api_error_params"]["rate_limit_info"];
        if line["api_error"] == "usage_limit_reached" && info.is_object() {
            self.effects.push(Effect::RateLimit(json!({"rate_limit_info": info})));
        }
    }

    fn stream_event(&mut self, line: &Value) {
        if !line["parent_tool_use_id"].is_null() {
            return;
        }
        let event = &line["event"];
        match text(event, "type") {
            "message_start" => self.effects.extend([Effect::TurnStarted(From::MessageStart), Effect::PreviewReset]),
            "content_block_start" => self.effects.push(Effect::PreviewReset),
            "content_block_delta" if event["delta"]["type"] == "text_delta" => {
                self.effects.extend(event["delta"]["text"].as_str().map(|t| Effect::PreviewText(t.to_owned())));
            }
            _ => {}
        }
    }

    /// The item of the call a line is inside of; `Err` when it can't be told which.
    fn parent(&mut self, raw: Option<&str>, session: Option<&str>) -> Result<Option<String>, ()> {
        let Some(raw) = raw else { return Ok(None) };
        let all = self.d.calls_with(raw);
        if all.is_empty() {
            return Ok(Some(raw.to_owned()));
        }
        let found: Vec<&Call> = all.iter().filter(|c| same_session(c.session.as_deref(), session)).collect();
        let [one] = found[..] else {
            self.d.warn("ambiguous_parent", format!("its parent call {raw} could be any of {} calls with the id", found.len()));
            return Err(());
        };
        if one.kind != "subagent" {
            self.d.warn("parent_not_subagent", format!("its parent {raw} is a {} call, not a subagent's", one.kind));
        }
        Ok(Some(one.item.clone()))
    }

    fn compact_boundary(&mut self, line: &Value) {
        let meta = &line["compact_metadata"];
        self.effects.push(Effect::Compacted(meta.clone()));
        let Ok(parent) = self.parent(str_of(line, "parent_tool_use_id"), str_of(line, "session_id")) else { return };
        let mut item = json!({"id": self.id(), "type": "compaction"});
        give(&mut item, "trigger", meta["trigger"].as_str().filter(|t| matches!(*t, "auto" | "manual")));
        give(&mut item, "tokens_before", uint(&meta["pre_tokens"]));
        give(&mut item, "metadata", uint(&meta["post_tokens"]).map(|n| json!({"post_tokens": n})));
        self.add(item, parent.as_deref());
    }

    fn assistant(&mut self, line: &Value) {
        self.usage_limit(line);
        let raw = str_of(line, "parent_tool_use_id");
        if raw.is_none() {
            self.effects.push(Effect::TurnStarted(From::Assistant));
            if let Some(model) = str_of(&line["message"], "model").filter(|m| !m.starts_with('<')) {
                self.effects.push(Effect::ModelAnswered(model.to_owned()));
            }
        }
        let blocks: Vec<&Value> = blocks(line).iter().filter(|b| b["type"] != "thinking" || thinking_of(b).is_some_and(|t| !t.is_empty())).collect();
        if blocks.is_empty() {
            return;
        }
        if let (Some(uuid), None) = (line["uuid"].as_str(), raw) {
            self.effects.push(Effect::AgentAt(uuid.to_owned()));
        }
        let session = str_of(line, "session_id");
        if session.is_some() {
            self.d.s.session = session.map(str::to_owned);
        }
        let Ok(parent) = self.parent(raw, session) else { return };
        let parent = parent.as_deref();
        if line["is_api_error_message"] == true {
            let said = blocks.iter().filter_map(|b| text_of(b)).collect::<Vec<_>>().join("\n");
            let code = str_of(line, "api_error").or_else(|| str_of(line, "error")).unwrap_or("api_error");
            return self.add(json!({"id": self.id(), "type": "notice", "level": "error", "text": said, "code": code}), parent);
        }
        let mut texts = vec![];
        for (i, block) in blocks.into_iter().enumerate() {
            if let Some(said) = text_of(block) {
                if !said.trim().is_empty() {
                    self.add(json!({"id": self.id_of(i), "type": "assistant_message", "text": said}), parent);
                    texts.push(said);
                }
            } else if let Some(thought) = thinking_of(block) {
                if !thought.trim().is_empty() {
                    self.add(json!({"id": self.id_of(i), "type": "reasoning", "text": thought}), parent);
                }
            } else if block["type"] == "tool_use" && block["id"].is_string() && block["name"].is_string() {
                self.tool_use(line, i, block, parent);
            } else if block["type"] != "redacted_thinking" {
                self.d.warn("unknown_block", format!("an assistant block of type {}", block["type"]));
            }
        }
        if parent.is_none() && !texts.is_empty() {
            self.d.s.last_text = Some(texts.join("\n"));
        }
    }

    fn tool_use(&mut self, line: &Value, i: usize, block: &Value, parent: Option<&str>) {
        let call_id = text(block, "id");
        let id = if !call_id.is_empty() && self.d.call(call_id).is_none() { call_id.to_owned() } else { self.id_of(i) };
        if id != call_id {
            self.d.warn("duplicate_call", format!("tool call {} is there twice; this one is {id}", block["id"]));
        }
        let of = fields(text(block, "name"), &block["input"]);
        let mut item = of.clone();
        item["id"] = json!(id);
        item["type"] = json!("tool_call");
        item["status"] = json!("running");
        self.add(item, parent);
        let (session, parent_raw) = (str_of(line, "session_id"), str_of(line, "parent_tool_use_id"));
        let call = Call {
            item: id.clone(),
            call_id: call_id.to_owned(),
            kind: text(&of, "kind").to_owned(),
            status: "running".into(),
            title: string(&of, "title"),
            model: string(&block["input"], "model"),
            parent_raw: parent_raw.map(str::to_owned),
            session: session.map(str::to_owned),
            input: of["input"].clone(),
            ..Call::default()
        };
        self.d.put_call(call.clone());
        // What was asked about the call before it was here.
        if let Some(parent) = parent {
            let lone: Vec<Value> = self.d.s.requests.values().filter(|r| r["tool_call_id"] == id && r["parent_id"].is_null()).cloned().collect();
            for mut r in lone {
                r["parent_id"] = json!(parent);
                self.d.open(r);
            }
        }
        if let Some(waiting) = take(&mut self.d.s.waiting_prompts, call_id, |w| w.input == call.input)
            && let Some(mut r) = self.d.s.requests.get(&waiting.request).cloned()
        {
            r["tool_call_id"] = json!(id);
            give(&mut r, "parent_id", parent);
            self.d.open(r);
        }
        let theirs = |e: &Early| e.parent_raw.as_deref() == parent_raw && same_session(e.session.as_deref(), session);
        if let Some(early) = take(&mut self.d.s.early, call_id, theirs) {
            self.tool_result(&early.at, call, &early.block, &early.about);
        }
    }

    fn user(&mut self, line: &Value) {
        self.usage_limit(line);
        if line["isReplay"] == true {
            return self.effects.push(Effect::Echoed { uuid: line["uuid"].as_str().map(str::to_owned), task: task_notification(line) });
        }
        let content = &line["message"]["content"];
        if content.as_array().is_some_and(Vec::is_empty) {
            return;
        }
        let raw = str_of(line, "parent_tool_use_id");
        if let (Some(uuid), None) = (line["uuid"].as_str(), raw) {
            self.effects.push(Effect::AgentAt(uuid.to_owned()));
        }
        let session = str_of(line, "session_id");
        if session.is_some() {
            self.d.s.session = session.map(str::to_owned);
        }
        let synthetic = line["isSynthetic"] == true;
        if let Some(said) = content.as_str() {
            let Ok(parent) = self.parent(raw, session) else { return };
            return match self.d.s.compaction.get(parent.as_deref().unwrap_or_default()).cloned() {
                Some(id) if synthetic => self.d.written.change(&id, json!({"summary": said})),
                _ => self.d.warn("unplaced_text", "user text from Claude Code that isn't a compaction's summary".into()),
            };
        }
        for block in blocks(line) {
            if block["type"] == "tool_result" {
                self.result_for(line, block);
            } else if let Some(said) = text_of(block) {
                let interrupted = said.starts_with(INTERRUPTED);
                if synthetic || (raw.is_some() && !interrupted) {
                    continue;
                }
                if !interrupted {
                    self.d.warn("unplaced_text", "user text from Claude Code that isn't a tool's result".into());
                } else if let Ok(parent) = self.parent(raw, session) {
                    self.add(json!({"id": self.id(), "type": "notice", "level": "info", "code": "interrupted", "text": said}), parent.as_deref());
                }
            } else {
                self.d.warn("unknown_block", format!("a user block of type {}", block["type"]));
            }
        }
    }

    fn result_for(&mut self, line: &Value, block: &Value) {
        let id = text(block, "tool_use_id");
        let (raw, session) = (str_of(line, "parent_tool_use_id"), str_of(line, "session_id"));
        let about = Some(&line["tool_use_result"]).filter(|r| r.get("agentId").is_some()).cloned().unwrap_or_else(|| json!({}));
        let all = self.d.calls_with(id);
        let mut found: Vec<Call> =
            all.iter().filter(|c| c.parent_raw.as_deref() == raw && same_session(c.session.as_deref(), session) && !c.has_result).cloned().collect();
        match found.len() {
            1 => {
                let at = self.ctx.at.clone();
                self.tool_result(&at, found.remove(0), block, &about);
            }
            0 if all.is_empty() => {
                let early =
                    Early { at: self.ctx.at.clone(), block: block.clone(), about, parent_raw: raw.map(str::to_owned), session: session.map(str::to_owned) };
                self.d.s.early.entry(id.to_owned()).or_default().push(early);
            }
            0 => self.d.warn("unmatched_result", format!("a result for call {id}, which no call with the id is waiting for")),
            n => self.d.warn("ambiguous_call", format!("a result for call {id}, which {n} calls with the id are waiting for")),
        }
    }

    fn tool_result(&mut self, at: &str, mut call: Call, block: &Value, about: &Value) {
        let said = result_text(&block["content"]);
        let is_error = block["is_error"] == true;
        let interrupted = said.starts_with(INTERRUPTED) || said.starts_with(REJECTED);
        let status = match () {
            () if !is_error => "completed",
            () if self.d.s.denied(&call.item) => "denied",
            () if interrupted => "cancelled",
            () => "failed",
        };
        let mut patch = json!({"status": status, "result": {"content": said}});
        if is_truncated(&said) {
            patch["result"]["truncated"] = json!(true);
        }
        if call.has_result {
            self.d.warn("second_result", format!("call {} has a result already; this one replaces it", call.call_id));
        }
        call.status = status.into();
        call.has_result = true;
        if call.kind == "subagent"
            && let Some(s) = subagents::result(call.subagent.as_ref(), is_error, interrupted, about, &said, at)
        {
            patch["subagent"] = s.clone();
            call.subagent = Some(s);
        }
        let item = call.item.clone();
        self.d.put_call(call);
        self.d.written.change(&item, patch);
    }

    fn put_subagent(&mut self, mut call: Call, next: Value) {
        let item = call.item.clone();
        call.subagent = Some(next.clone());
        self.d.put_call(call);
        self.d.written.change(&item, json!({"subagent": next}));
    }

    /// A line about one of the agent's background tasks.
    fn job(&mut self, line: &Value) {
        let task = text(line, "task_id").to_owned();
        let calls = self.d.calls_with(text(line, "tool_use_id"));
        let only = if calls.len() == 1 { calls.first().cloned() } else { None };
        if line["subtype"] == "task_started" {
            return self.job_started(line, &task, calls.len(), only);
        }
        let job = self.d.s.jobs.get(&task).cloned().or_else(|| only.filter(|c| c.subagent.is_some()).map(|c| Job::Agent(c.item)));
        match job {
            None => self.d.warn("unknown_task", format!("a {} for a background task that never started ({})", text(line, "subtype"), json!(task))),
            Some(Job::Shown) => {}
            Some(Job::Agent(item)) => {
                let Some(call) = self.d.call(&item) else { return };
                let Some(s) = &call.subagent else { return };
                let next = subagents::told(s, line, &self.ctx.at);
                if next != *s {
                    self.put_subagent(call, next);
                }
            }
        }
    }

    fn job_started(&mut self, line: &Value, task: &str, calls: usize, only: Option<Call>) {
        let shown = |step: &mut Self| {
            if !task.is_empty() {
                step.d.s.jobs.insert(task.to_owned(), Job::Shown);
            }
        };
        if let Some(kind) = line["task_type"].as_str().filter(|t| *t != "local_agent") {
            shown(self);
            if let Some(mut call) = only.filter(|_| !task.is_empty()) {
                call.shown_tasks.push(task.to_owned());
                self.d.put_call(call);
            }
            if kind != "local_bash" {
                self.d.warn("unknown_task_type", format!("a background task of type {}", json!(kind)));
            }
            return;
        }
        // A subagent that is told to go on is started again under the same task.
        if let Some(Job::Agent(item)) = self.d.s.jobs.get(task).cloned().filter(|_| !task.is_empty())
            && only.as_ref().is_none_or(|c| c.item != item)
        {
            if let Some(call) = self.d.call(&item)
                && let Some(next) = call.subagent.as_ref().filter(|s| !subagents::is_running(s)).map(subagents::resumed)
            {
                self.put_subagent(call, next);
            }
            return;
        }
        let Some(call) = only else {
            shown(self);
            let of = text(line, "tool_use_id");
            return if calls == 0 {
                self.d.warn("missing_parent", format!("a subagent started by call {}, which isn't in the thread", json!(of)));
            } else {
                self.d.warn("ambiguous_call", format!("a subagent started by call {of}, which {calls} calls have as their id"));
            };
        };
        self.subagent_started(line, call, task);
    }

    fn subagent_started(&mut self, line: &Value, mut call: Call, task: &str) {
        let mut s = subagents::started(call.subagent.as_ref(), line, call.model.as_deref());
        if let Some(was) = &call.subagent {
            s["status"] = was["status"].clone();
        }
        let mut patch = json!({"subagent": s});
        if call.kind != "subagent" {
            patch["kind"] = json!("subagent");
            call.kind = "subagent".into();
            if let Some(title) = string(line, "description").filter(|_| call.title.as_deref().unwrap_or_default().is_empty()) {
                patch["title"] = json!(title);
                call.title = Some(title);
            }
        }
        let before = call.metadata.clone().unwrap_or_else(|| json!({}));
        let mut said = before.clone();
        for k in ["description", "prompt"] {
            give(&mut said, k, str_of(line, k));
        }
        if said != before {
            patch["metadata"] = said.clone();
            call.metadata = Some(said);
        }
        if s["background"] == true && call.status == "running" && !call.has_result {
            patch["status"] = json!("completed");
            call.status = "completed".into();
        }
        call.subagent = Some(s);
        let item = call.item.clone();
        if !task.is_empty() {
            call.subagent_task = Some(task.to_owned());
            self.d.s.jobs.insert(task.to_owned(), Job::Agent(item.clone()));
        }
        self.d.put_call(call);
        self.d.written.change(&item, patch);
    }

    fn result(&mut self, line: &Value) {
        let error = result_error(line);
        let interrupted = self.ctx.stopping && error.is_some();
        self.effects.push(Effect::TurnEnded { error, interrupted, usage_limit: line["api_error"] == "usage_limit_reached" });
        let ok = line["subtype"] == "success" && line["is_error"] != true;
        let said = self.d.s.last_text.take();
        let told = string(line, "result");
        if let Some(whole) = told.as_deref().filter(|t| ok && !t.trim().is_empty() && said.as_deref().map(str::trim) != Some(t.trim())) {
            let id = self.id_of("result");
            self.add(json!({"id": id, "type": "assistant_message", "text": whole, "metadata": {"from_result": true}}), None);
            self.d.set_meta(&id, Meta { from_result: true, ..Meta::default() });
        }
        let mut metadata = Map::new();
        for key in ["subtype", "num_turns"] {
            if let Some(value) = line.get(key).filter(|v| if key == "subtype" { v.is_string() } else { v.is_number() }) {
                metadata.insert(key.into(), value.clone());
            }
        }
        metadata.insert("total_cost_usd".into(), json!(self.ctx.cost));
        let id = self.id();
        let (item, meta) = turn_result(
            &id,
            &self.ctx.at,
            TurnResult {
                ok,
                interrupted,
                text: told,
                fallback_error: str_of(line, "subtype").unwrap_or("error"),
                duration_ms: uint(&line["duration_ms"]),
                compact: self.ctx.compact,
                metadata,
            },
        );
        self.d.add(item);
        self.d.set_meta(&id, meta);
    }
}

/// Takes the first of what is kept under this id for which `is` holds.
fn take<T>(from: &mut std::collections::HashMap<String, Vec<T>>, id: &str, is: impl Fn(&T) -> bool) -> Option<T> {
    let all = from.get_mut(id)?;
    let found = all.iter().position(is).map(|at| all.remove(at));
    if all.is_empty() {
        from.remove(id);
    }
    found
}

#[cfg(test)]
#[path = "translate_tests.rs"]
mod tests;

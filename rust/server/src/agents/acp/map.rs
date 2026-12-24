//! What an ACP agent says, as Codex would say it: so its runs are taken in by what takes in Codex's.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::diff::unified_diff;
use super::subagents::{self, INVOKE, Input, MANAGE, SEND, STEPS, Status, arguments, closed_line, created, failed_line, first, started_lines, status_line};
use crate::agents::access::BOARD_SERVER;
use crate::agents::codex::items::{MODEL, list, text_of, tool_use};
use crate::mcp::is_board_tool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Command,
    Change,
    Mcp,
    Other,
}

/// A tool call of a turn's.
#[derive(Clone, Debug)]
pub struct Tool {
    id: String,
    item: String,
    pub fields: Value,
    kind: Option<Kind>,
    started: bool,
    pub done: bool,
    rejected: bool,
}
impl Tool {
    pub fn name(&self) -> &str {
        name_of(&self.fields)
    }
}

/// A subagent of Antigravity's, over the turns.
#[derive(Clone, Debug)]
struct Subagent {
    call: String,
    /// What the board knows it as: its conversation, or a name of ours when that isn't known.
    thread: String,
    conversation: Option<String>,
    /// Whether its file is read, which then says how it does.
    watched: bool,
    settled: bool,
}

#[derive(Debug, Default)]
pub struct State {
    seed: String,
    pub thread: String,
    servers: Vec<String>,
    pub turn: Option<String>,
    turns: u32,
    texts: u32,
    /// What it is saying or thinking: the kind of item, its id and its text so far.
    text: Option<(&'static str, String, String)>,
    tools: Vec<Tool>,
    subagents: Vec<Subagent>,
    total: [i64; 5],
    context: Option<(i64, i64)>,
    requests: u64,
    pub lines: Vec<Value>,
}

/// How a turn ended: why the agent stopped and what it used, or what went wrong.
#[derive(Debug)]
pub enum End {
    Stopped { reason: String, usage: Value },
    Failed(String),
}

/// Something the agent asked and waits for.
#[derive(Clone, Debug)]
pub struct Pending {
    pub id: u64,
    pub acp: Value,
    pub tool: String,
    options: Vec<Value>,
    pub question: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Always,
    Reject,
}

const QUESTION: &str = "answer";
const TOKENS: [&str; 5] = ["inputTokens", "cachedInputTokens", "outputTokens", "reasoningOutputTokens", "totalTokens"];

pub fn warning(message: &str) -> Value {
    json!({"method": "warning", "params": {"message": message}})
}
pub fn cancelled() -> Value {
    json!({"outcome": {"outcome": "cancelled"}})
}
fn selected(option: &Value) -> Value {
    json!({"outcome": {"outcome": "selected", "optionId": option["optionId"]}})
}
fn trimmed<'a>(v: &'a Value, key: &str) -> &'a str {
    text_of(v, key).trim()
}
fn name_of(f: &Value) -> &str {
    trimmed(f, "name")
}
fn is_finished(f: &Value) -> bool {
    f["status"] == "completed" || f["status"] == "failed"
}

// What a call is.

fn command_of(f: &Value, execute: bool) -> Option<String> {
    let said = first(&f["rawInput"], &["CommandLine", "command_line", "commandLine", "command", "cmd"]);
    if let Some(command) = said.or_else(|| first(&f["rawOutput"], &["commandLine", "command_line"])) {
        return Some(command.to_owned());
    }
    let title = trimmed(f, "title");
    let title = title.strip_prefix('`').and_then(|t| t.strip_suffix('`')).unwrap_or(title);
    (execute && !title.is_empty()).then(|| title.to_owned())
}

fn changes_of(f: &Value) -> Vec<Value> {
    let change = |path: &str, kind: &str, diff: Option<String>| json!({"path": path, "kind": {"type": kind}, "diff": diff});
    let deleted = f["kind"] == "delete";
    let diff = |c: &Value| {
        let (path, before, after) = (c["path"].as_str().filter(|_| c["type"] == "diff")?, c["oldText"].as_str(), text_of(c, "newText"));
        let kind = match before {
            None => "add",
            Some(_) if deleted && after.is_empty() => "delete",
            Some(_) => "update",
        };
        Some(change(path, kind, Some(unified_diff(before.unwrap_or_default(), after))))
    };
    let diffs: Vec<Value> = list(&f["content"]).iter().filter_map(diff).collect();
    if !diffs.is_empty() {
        return diffs;
    }
    let paths = list(&f["locations"]).iter().filter_map(|l| l["path"].as_str());
    paths.map(|path| change(path, if deleted { "delete" } else { "update" }, None)).collect()
}

/// A call of an MCP server's tool. `named` says that the agent said which server, and not that we guess it.
struct Mcp {
    server: String,
    tool: String,
    args: Value,
    named: bool,
}

/// Reads `mcp_<server>_<tool>`, which only the names of the servers there are take apart for certain.
fn underscored(name: &str, servers: &[String], raw: &Value, is_name: bool) -> Option<Mcp> {
    static GUESS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([A-Za-z0-9-]+)_([A-Za-z0-9_-]+)$").expect("a pattern"));
    let rest = name.strip_prefix("mcp_").filter(|r| !r.starts_with('_') && !r.is_empty())?;
    if !rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return None;
    }
    let plain = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>();
    let forms = servers.iter().filter(|s| !s.is_empty()).flat_map(|s| [(s, s.clone()), (s, plain(s))]);
    let fits: Vec<_> = forms.filter(|(_, form)| rest.strip_prefix(form.as_str()).is_some_and(|r| r.len() > 1 && r.starts_with('_'))).collect();
    if let Some(longest) = fits.iter().map(|(_, form)| form.len()).max() {
        let mut best = fits.iter().filter(|(_, form)| form.len() == longest).map(|(server, _)| *server);
        let server = best.next()?;
        return Some(Mcp { server: server.clone(), tool: rest[longest + 1..].into(), args: arguments_or_none(raw), named: best.all(|other| other == server) });
    }
    let guess = GUESS.captures(rest).filter(|_| is_name)?;
    Some(Mcp { server: guess[1].into(), tool: guess[2].into(), args: arguments_or_none(raw), named: false })
}
fn arguments_or_none(raw: &Value) -> Value {
    if raw.is_object() { raw.clone() } else { json!({}) }
}
fn is_call_mcp_tool(f: &Value) -> bool {
    name_of(f) == "call_mcp_tool"
}
fn called(f: &Value, servers: &[String]) -> Option<Mcp> {
    let raw = &f["rawInput"];
    let (server, tool) = (first(raw, &["ServerName"])?, first(raw, &["ToolName"])?);
    Some(Mcp { server: server.into(), tool: tool.into(), args: arguments(&raw["Arguments"]), named: servers.iter().any(|s| s == server) })
}
fn mcp_of(f: &Value, servers: &[String]) -> Option<Mcp> {
    static VERB: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:Running|Run|Calling|Call)\s+").expect("a pattern"));
    static WHOLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^mcp__([A-Za-z0-9_-]+?)__([A-Za-z0-9_-]+)$").expect("a pattern"));
    static SPLIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([A-Za-z0-9_-]+)\s*[./:]\s*([A-Za-z0-9_-]+)$").expect("a pattern"));
    static BARE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)^([A-Za-z0-9_]+)(?::\s*\{.*)?$").expect("a pattern"));
    if is_call_mcp_tool(f) {
        return called(f, servers);
    }
    let (raw, name) = (&f["rawInput"], name_of(f));
    let title = VERB.replace(trimmed(f, "title"), "");
    let title = title.strip_suffix('?').unwrap_or(&title).trim();
    if let Some(m) = [name, title].iter().find_map(|c| WHOLE.captures(c)) {
        return Some(Mcp { server: m[1].into(), tool: m[2].into(), args: arguments_or_none(raw), named: !m[2].contains("__") });
    }
    if let Some(found) = underscored(name, servers, raw, true).or_else(|| underscored(title, servers, raw, false)) {
        return Some(found);
    }
    let meta = &f["_meta"];
    if meta["is_mcp_tool_call"] != true {
        return None;
    }
    let (server, tool) = (first(raw, &["server", "server_name", "serverName"]), first(raw, &["tool", "tool_name", "toolName"]));
    let args = arguments_or_none(if server.is_some() || tool.is_some() { &raw["arguments"] } else { raw });
    let split = SPLIT.captures(title);
    let part = |n: usize| split.as_ref().and_then(|m| m.get(n)).map(|m| m.as_str());
    let bare = || BARE.captures(title).and_then(|m| m.get(1)).map(|m| m.as_str());
    let tool = tool.or_else(|| first(meta, &["tool_name", "toolName", "tool"])).or_else(|| part(2)).or_else(bare);
    let tool = tool.unwrap_or(if title.is_empty() { "tool" } else { title });
    let named = server.or_else(|| first(meta, &["server_name", "serverName", "mcp_server", "server"])).or_else(|| part(1));
    let server = named.unwrap_or(if is_board_tool(tool) { BOARD_SERVER } else { "mcp" });
    Some(Mcp { server: server.trim().into(), tool: tool.trim().into(), args, named: named.is_some() })
}

fn kind_of(f: &Value, servers: &[String]) -> Kind {
    let kind = f["kind"].as_str();
    if is_call_mcp_tool(f) {
        Kind::Mcp
    } else if kind == Some("execute") {
        Kind::Command
    } else if list(&f["content"]).iter().any(|c| c["type"] == "diff") || matches!(kind, Some("edit" | "delete" | "move")) {
        Kind::Change
    } else if mcp_of(f, servers).is_some() {
        Kind::Mcp
    } else if kind.is_none() && command_of(f, false).is_some() {
        Kind::Command
    } else {
        Kind::Other
    }
}
/// Whether enough is known of a call to show it.
fn is_ready(f: &Value, kind: Kind) -> bool {
    match kind {
        Kind::Command => command_of(f, true).is_some(),
        Kind::Change => !changes_of(f).is_empty(),
        _ => !is_call_mcp_tool(f) || called(f, &[]).is_some(),
    }
}

fn output_of(f: &Value) -> String {
    let texts = list(&f["content"]).iter().filter(|c| c["type"] == "content").map(|c| block_text(&c["content"])).filter(|t| !t.is_empty());
    let texts: Vec<&str> = texts.collect();
    if !texts.is_empty() {
        return texts.join("\n");
    }
    match &f["rawOutput"] {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        raw => {
            let keys = ["combinedOutput", "combined_output", "output", "stdout", "result", "text"];
            let said = keys.iter().find_map(|k| raw[*k].as_str().filter(|s| !s.trim().is_empty()));
            said.map_or_else(|| raw.to_string(), str::to_owned)
        }
    }
}
fn block_text(block: &Value) -> &str {
    if block["type"] == "text" { text_of(block, "text") } else { "" }
}

/// A call as an item of Codex's.
fn item_of(tool: &Tool, servers: &[String]) -> Value {
    let f = &tool.fields;
    let status = match text_of(f, "status") {
        "completed" => "completed",
        "failed" if !tool.rejected => "failed",
        "failed" => "declined",
        _ if tool.rejected && tool.done => "declined",
        _ => "inProgress",
    };
    let finished = status != "inProgress";
    let item = |kind: &str| json!({"type": kind, "id": tool.item, "status": status});
    match tool.kind.unwrap_or_else(|| kind_of(f, servers)) {
        Kind::Command => {
            let mut item = item("commandExecution");
            let cwd = first(&f["rawInput"], &["Cwd", "WorkingDirectory", "working_dir", "workingDir", "cwd"]);
            item["command"] = json!(command_of(f, true).unwrap_or_default());
            item["cwd"] = json!(cwd.or_else(|| first(&f["rawOutput"], &["workingDir", "working_dir"])));
            if finished {
                item["aggregatedOutput"] = json!(output_of(f));
                item["exitCode"] = json!(["exitCode", "exit_code"].iter().find_map(|k| f["rawOutput"][*k].as_i64()));
            }
            item
        }
        Kind::Change => {
            let mut item = item("fileChange");
            item["changes"] = changes_of(f).into();
            item
        }
        Kind::Mcp => {
            let mut item = item("mcpToolCall");
            let mcp = mcp_of(f, servers).unwrap_or(Mcp { server: "mcp".into(), tool: "tool".into(), args: json!({}), named: false });
            item["server"] = json!(mcp.server);
            item["tool"] = json!(mcp.tool);
            item["arguments"] = mcp.args;
            let text = output_of(f);
            if status == "completed" {
                item["result"] = json!({"content": [{"type": "text", "text": text}]});
            } else if finished {
                let usual = if status == "declined" { "The call was declined." } else { "The call failed." };
                item["error"] = json!({"message": if text.is_empty() { usual } else { &text }});
            }
            item
        }
        Kind::Other => {
            let mut item = item("dynamicToolCall");
            let title = trimmed(f, "title");
            let kind = f["kind"].as_str().filter(|k| *k != "other").unwrap_or(if title.is_empty() { "other" } else { title });
            let mut args = Map::new();
            if let Some(title) = f["title"].as_str() {
                args.insert("title".into(), json!(title));
            }
            match &f["rawInput"] {
                Value::Object(raw) => args.extend(raw.clone()),
                Value::Null => {}
                other => drop(args.insert("input".into(), other.clone())),
            }
            let paths: Vec<&str> = list(&f["locations"]).iter().filter_map(|l| l["path"].as_str()).collect();
            if !paths.is_empty() {
                args.insert("paths".into(), json!(paths));
            }
            item["namespace"] = json!("acp");
            item["tool"] = json!(kind);
            item["arguments"] = args.into();
            if finished {
                item["contentItems"] = json!([{"type": "inputText", "text": output_of(f)}]);
                item["success"] = json!(status == "completed");
            }
            item
        }
    }
}

impl State {
    pub fn new(seed: &str, thread: &str, servers: Vec<String>) -> Self {
        Self { seed: seed.into(), thread: thread.into(), servers, ..Self::default() }
    }
    pub fn seed(&self) -> &str {
        &self.seed
    }
    /// The lines there are since the last time.
    pub fn take(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.lines)
    }
    pub fn thread_started(&self) -> Value {
        json!({"method": "thread/started", "params": {"thread": {"id": self.thread}}})
    }
    pub fn model_line(&self, model: &str) -> Value {
        json!({"method": MODEL, "params": {"threadId": self.thread, "model": model}})
    }
    pub fn resolved_line(&self, pending: &Pending) -> Value {
        json!({"method": "serverRequest/resolved", "params": {"threadId": self.thread, "requestId": pending.id}})
    }
    pub fn tool(&self, id: &str) -> Option<&Tool> {
        self.tools.iter().find(|t| t.id == id)
    }
    fn params(&self, mut rest: Value) -> Value {
        rest["threadId"] = json!(self.thread);
        if let Some(turn) = &self.turn {
            rest["turnId"] = json!(turn);
        }
        rest
    }
    fn says(&mut self, method: &str, rest: Value) {
        let params = self.params(rest);
        self.lines.push(json!({"method": method, "params": params}));
    }

    /// Ends what it was saying or thinking.
    pub fn settle(&mut self) {
        if let Some((kind, id, text)) = self.text.take() {
            let item = if kind == "reasoning" {
                json!({"type": kind, "id": id, "summary": if text.is_empty() { vec![] } else { vec![text] }, "content": []})
            } else {
                json!({"type": kind, "id": id, "text": text})
            };
            self.says("item/completed", json!({"item": item}));
        }
    }
    fn chunk(&mut self, kind: &'static str, more: &str) {
        if more.is_empty() {
            return;
        }
        if self.text.as_ref().is_some_and(|t| t.0 != kind) {
            self.settle();
        }
        if self.text.is_none() {
            self.texts += 1;
            let id = format!("{}:{}:{}", self.seed, if kind == "reasoning" { "think" } else { "msg" }, self.texts);
            let item =
                if kind == "reasoning" { json!({"type": kind, "id": id, "summary": [], "content": []}) } else { json!({"type": kind, "id": id, "text": ""}) };
            self.says("item/started", json!({"item": item}));
            self.text = Some((kind, id, String::new()));
        }
        let Some((_, id, text)) = &mut self.text else { return };
        text.push_str(more);
        let id = id.clone();
        if kind == "agentMessage" {
            self.says("item/agentMessage/delta", json!({"itemId": id, "delta": more}));
        }
    }

    pub fn start_turn(&mut self) {
        self.settle();
        self.turns += 1;
        self.tools.clear();
        let turn = format!("{}:turn:{}", self.seed, self.turns);
        self.lines.push(json!({"method": "turn/started", "params": {"threadId": self.thread, "turn": {"id": turn, "status": "inProgress", "items": []}}}));
        self.turn = Some(turn);
    }

    fn subagent(&mut self, id: &str) -> Option<&mut Subagent> {
        let at = self.subagents.iter().position(|s| s.thread == id);
        let at = at.or_else(|| self.subagents.iter().position(|s| s.conversation.as_deref() == Some(id) || s.call == id))?;
        self.subagents.get_mut(at)
    }
    /// Its file says how the subagent of this call does from now on.
    pub fn watched(&mut self, call: &str, conversation: &str) {
        if let Some(found) = self.subagent(call) {
            (found.conversation, found.watched) = (Some(conversation.to_owned()), true);
        }
    }

    /// Takes in a session's update; whether it could be read.
    pub fn update(&mut self, u: &Value) -> bool {
        match text_of(u, "sessionUpdate") {
            "" => return false,
            "agent_message_chunk" => self.chunk("agentMessage", block_text(&u["content"])),
            "agent_thought_chunk" => self.chunk("reasoning", block_text(&u["content"])),
            "tool_call" | "tool_call_update" => {
                if !u["toolCallId"].is_string() {
                    return false;
                }
                self.on_tool(u, false);
            }
            "plan" => {
                self.settle();
                let step = |e: &Value| json!({"step": text_of(e, "content"), "status": subagents::plan_status(text_of(e, "status"))});
                let plan: Vec<Value> = list(&u["entries"]).iter().map(step).collect();
                self.says("turn/plan/updated", json!({"plan": plan}));
            }
            "usage_update" => {
                let (Some(used), Some(size)) = (u["used"].as_i64(), u["size"].as_i64()) else { return false };
                self.context = Some((used, size));
                self.usage([0, 0, 0, 0, used]);
            }
            _ => {}
        }
        true
    }
    fn usage(&mut self, last: [i64; 5]) {
        let counts = |n: [i64; 5]| TOKENS.iter().zip(n).map(|(k, n)| ((*k).to_owned(), json!(n))).collect::<Map<_, _>>();
        let mut usage = json!({"total": counts(self.total), "last": counts(last)});
        if let Some((_, size)) = self.context {
            usage["modelContextWindow"] = json!(size);
        }
        self.says("thread/tokenUsage/updated", json!({"tokenUsage": usage}));
    }

    /// Takes in what is new of a call. `force` shows it whatever is known of it, as when it asks to be allowed.
    fn on_tool(&mut self, new: &Value, force: bool) {
        let id = text_of(new, "toolCallId");
        // A question of the agent's comes as a call, and is asked as a question.
        if id.starts_with("interaction_") {
            return;
        }
        self.settle();
        let at = self.tools.iter().position(|t| t.id == id).unwrap_or_else(|| {
            let item = format!("{}:tool:{id}", self.seed);
            self.tools.push(Tool { id: id.into(), item, fields: json!({}), kind: None, started: false, done: false, rejected: false });
            self.tools.len() - 1
        });
        let tool = &mut self.tools[at];
        if tool.done {
            return;
        }
        for (key, value) in new.as_object().into_iter().flatten().filter(|(_, v)| !v.is_null()) {
            tool.fields[key] = value.clone();
        }
        let finished = is_finished(&tool.fields);
        if [INVOKE, STEPS].contains(&tool.name()) {
            if finished {
                tool.done = true;
                let tool = tool.clone();
                self.finished_own(&tool);
            }
            return;
        }
        if !tool.started && (force || finished || is_ready(&tool.fields, kind_of(&tool.fields, &self.servers))) {
            tool.kind = Some(kind_of(&tool.fields, &self.servers));
            tool.started = true;
            let item = item_of(tool, &self.servers);
            self.says("item/started", json!({"item": item}));
        }
        let tool = &mut self.tools[at];
        if finished && tool.started {
            tool.done = true;
            let tool = tool.clone();
            self.says("item/completed", json!({"item": item_of(&tool, &self.servers)}));
            self.controlled(&tool);
        }
    }
    /// A call that started a subagent, or set the plan, which are shown as what they did.
    fn finished_own(&mut self, tool: &Tool) {
        let (f, ok) = (&tool.fields, tool.fields["status"] == "completed" && !tool.rejected);
        if tool.name() == STEPS {
            if let Some(plan) = subagents::plan(&f["rawInput"]).filter(|_| ok) {
                self.says("turn/plan/updated", json!({"plan": plan}));
            }
            return;
        }
        let input = Input::read(&f["rawInput"]);
        if !ok {
            return self.lines.push(failed_line(&self.thread, &tool.item, &input));
        }
        let conversation = created(&f["rawOutput"]).or_else(|| created(&output_of(f).into())).map(|c| c.conversation);
        let thread = conversation.clone().unwrap_or_else(|| self.fallback_thread(&tool.id));
        self.lines.extend(started_lines(&self.thread, &thread, &input, &tool.item));
        self.subagents.retain(|s| s.thread != thread);
        self.subagents.push(Subagent { call: tool.id.clone(), thread, conversation, watched: false, settled: false });
    }
    /// What a subagent is known as while its conversation isn't.
    pub fn fallback_thread(&self, call: &str) -> String {
        format!("{}:sub:{call}", self.seed)
    }
    /// What a call that stops a subagent, or writes to it, does to it.
    fn controlled(&mut self, tool: &Tool) {
        let raw = &tool.fields["rawInput"];
        if tool.fields["status"] != "completed" {
            return;
        }
        match (tool.name(), first(raw, &["Action", "action"])) {
            (MANAGE, Some("kill_all")) => {
                let unwatched = self.subagents.iter().filter(|s| !s.watched);
                self.lines.extend(unwatched.map(|s| closed_line(&s.thread)));
            }
            (MANAGE, Some("kill")) => {
                for id in list(&raw["ConversationIds"]).iter().filter_map(Value::as_str) {
                    let thread = self.subagent(id).map_or_else(|| id.to_owned(), |s| s.thread.clone());
                    self.lines.push(closed_line(&thread));
                }
            }
            (SEND, _) => {
                let to = first(raw, &["Recipient", "recipient"]).and_then(|id| self.subagent(id)).map(|s| s.thread.clone());
                if let Some(thread) = to {
                    self.lines.push(status_line(&self.thread, &thread, &format!("{}:resume", tool.item), Status::Running, None));
                }
            }
            _ => {}
        }
    }

    pub fn end_turn(&mut self, end: &End) {
        let Some(turn) = self.turn.clone() else { return };
        self.settle();
        for mut tool in std::mem::take(&mut self.tools).into_iter().filter(|t| t.rejected && !t.done) {
            tool.done = true;
            if tool.name() == INVOKE {
                self.lines.push(failed_line(&self.thread, &tool.item, &Input::read(&tool.fields["rawInput"])));
            } else if tool.started {
                self.says("item/completed", json!({"item": item_of(&tool, &self.servers)}));
            }
        }
        let (status, unwatched) = match end {
            End::Stopped { reason, .. } if reason == "end_turn" => ("completed", Status::Completed),
            End::Stopped { reason, .. } if reason == "cancelled" => ("interrupted", Status::Stopped),
            _ => ("failed", Status::Failed),
        };
        // Nothing says how these do, so they are done when the turn is.
        for s in self.subagents.iter_mut().filter(|s| !s.watched && !s.settled) {
            s.settled = true;
            self.lines.push(status_line(&self.thread, &s.thread, &format!("{}:subend:{}:{}", self.seed, s.call, self.turns), unwatched, None));
        }
        if let End::Stopped { usage, .. } = end
            && usage.is_object()
        {
            let mut last = turn_tokens(usage);
            self.total.iter_mut().zip(last).for_each(|(total, n)| *total += n);
            last[4] = self.context.map_or(last[4], |(used, _)| used);
            self.usage(last);
        }
        let why = match end {
            End::Failed(why) => why.clone(),
            End::Stopped { reason, .. } => match reason.as_str() {
                "max_tokens" => "The agent stopped: it reached its token limit.".into(),
                "max_turn_requests" => "The agent stopped: it reached its limit of requests in a turn.".into(),
                "refusal" => "The agent refused to go on.".into(),
                _ => format!("The agent stopped ({reason})."),
            },
        };
        let error = if status == "failed" { json!({"message": why}) } else { Value::Null };
        let turn = json!({"id": turn, "status": status, "items": [], "error": error});
        self.lines.push(json!({"method": "turn/completed", "params": {"threadId": self.thread, "turn": turn}}));
        self.turn = None;
    }

    /// Asks the board what the agent asks. The request is the last of the lines.
    pub fn ask(&mut self, acp: &Value, params: &Value) -> Pending {
        self.requests += 1;
        let call = &params["toolCall"];
        let (id, tool) = (self.requests, text_of(call, "toolCallId").to_owned());
        let options = list(&params["options"]).to_vec();
        let pending = Pending { id, acp: acp.clone(), question: tool.starts_with("interaction_"), tool: tool.clone(), options };
        let title = trimmed(call, "title");
        if pending.question {
            let options: Vec<Value> = pending.options.iter().map(|o| json!({"label": label(o)})).collect();
            let question = json!({"id": QUESTION, "header": "Question", "question": if title.is_empty() { "Choose an option." } else { title },
                "isOther": false, "isSecret": false, "options": options});
            let params = self.params(json!({"itemId": format!("{}:q:{tool}", self.seed), "questions": [question]}));
            self.lines.push(json!({"id": id, "method": "item/tool/requestUserInput", "params": params}));
            return pending;
        }
        self.on_tool(call, true);
        let Some(tool) = self.tool(&tool).cloned() else { return pending };
        let f = &tool.fields;
        let title = trimmed(f, "title");
        let (method, mut about, item) = if [INVOKE, STEPS].contains(&tool.name()) {
            let raw = arguments_or_none(&f["rawInput"]);
            let role = Input::read(&raw).role.filter(|_| tool.name() == INVOKE);
            let usual = if tool.name() == INVOKE { "Launch subagent" } else { "Update steps" };
            let title = role.unwrap_or_else(|| if title.is_empty() { usual.into() } else { title.to_owned() });
            let item = json!({"type": "dynamicToolCall", "id": tool.item, "status": "inProgress", "namespace": "acp", "tool": tool.name(), "arguments": raw});
            let about = json!({"tool": format!("mcp__acp__{}", tool.name()), "title": title, "input": raw, "server_named": false});
            ("acp/requestPermission", about, item)
        } else {
            let item = item_of(&tool, &self.servers);
            match tool.kind {
                Some(Kind::Command) => {
                    let command = command_of(f, true).unwrap_or_default();
                    let mut about = json!({"command": command, "cwd": item["cwd"]});
                    if !title.is_empty() && title.trim_matches('`') != command {
                        about["reason"] = json!(title);
                    }
                    ("item/commandExecution/requestApproval", about, item)
                }
                Some(Kind::Change) => {
                    let about = if title.is_empty() { json!({}) } else { json!({"reason": title}) };
                    ("item/fileChange/requestApproval", about, item)
                }
                kind => {
                    let (name, input) = tool_use(&item).unwrap_or_else(|| ("tool".into(), json!({})));
                    let mut about = json!({"title": if title.is_empty() { &name } else { title }, "tool": name, "input": input, "server_named": false});
                    if let Some(mcp) = mcp_of(f, &self.servers).filter(|_| kind == Some(Kind::Mcp)) {
                        (about["server"], about["server_tool"], about["server_named"]) = (json!(mcp.server), json!(mcp.tool), json!(mcp.named));
                    }
                    ("acp/requestPermission", about, item)
                }
            }
        };
        about["itemId"] = json!(tool.item);
        let params = self.params(about);
        self.lines.push(json!({"id": id, "method": method, "params": params, "item": item}));
        pending
    }
    /// Notes that a call was refused, for how it is shown.
    pub fn reject(&mut self, call: &str) {
        if let Some(tool) = self.tools.iter_mut().find(|t| t.id == call) {
            tool.rejected = true;
        }
    }
    /// What the board's answer is to the agent.
    pub fn answer(&mut self, pending: &Pending, result: &Value, error: &Value) -> Value {
        if pending.question {
            let chosen = list(&result["answers"][QUESTION]["answers"]).iter().find_map(Value::as_str);
            let by_id = pending.options.iter().find(|o| o["optionId"].as_str() == chosen);
            let option = by_id.or_else(|| pending.options.iter().find(|o| Some(label(o)) == chosen));
            return option.filter(|_| chosen.is_some()).map_or_else(cancelled, selected);
        }
        let decision = match result["decision"].as_str().filter(|_| error.is_null()) {
            Some("accept") => Decision::Allow,
            Some("acceptForSession") => Decision::Always,
            _ => Decision::Reject,
        };
        if decision == Decision::Reject {
            self.reject(&pending.tool);
        }
        pending.outcome(decision)
    }
}

fn label(option: &Value) -> &str {
    let name = trimmed(option, "name");
    if name.is_empty() { text_of(option, "optionId") } else { name }
}
impl Pending {
    pub fn outcome(&self, decision: Decision) -> Value {
        let kinds = match decision {
            Decision::Allow => ["allow_once", "allow_always"],
            Decision::Always => ["allow_always", "allow_once"],
            Decision::Reject => ["reject_once", "reject_always"],
        };
        kinds.iter().find_map(|k| self.options.iter().find(|o| o["kind"] == *k)).map_or_else(cancelled, selected)
    }
}

/// What a turn used, as `TOKENS` has it: agents count what was cached apart from the input, or in it.
fn turn_tokens(u: &Value) -> [i64; 5] {
    let n = |key: &str| u[key].as_i64().unwrap_or(0);
    let (input, cached, output) = (n("inputTokens"), n("cachedReadTokens"), n("outputTokens"));
    let total = u["totalTokens"].as_i64().unwrap_or(input + cached + output);
    let input = if total >= input + cached + output { input + cached } else { input };
    [input, cached, output, n("thoughtTokens"), total]
}

#[cfg(test)]
#[path = "map_tests.rs"]
mod tests;

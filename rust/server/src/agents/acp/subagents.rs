//! Antigravity's subagents, in Codex's words. It says no more of one than that it was started: what one does is in a file
//! it keeps of each conversation, a step a line, which is read here.

use std::collections::{BTreeSet, VecDeque};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::agents::codex::items::{list, text_of};
use crate::http::ui::unescaped;
use crate::platform::json;

pub const INVOKE: &str = "invoke_subagent";
pub const SEND: &str = "send_message";
pub const MANAGE: &str = "manage_subagents";
pub const STEPS: &str = "update_steps";

/// The first of a value's fields of these names that says something.
pub fn first<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v[*k].as_str().map(str::trim).filter(|s| !s.is_empty()))
}
fn whole(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| v[*k].as_str().filter(|s| !s.is_empty())).map(str::to_owned)
}

/// How far a step of a plan is, in Codex's words.
pub fn plan_status(status: &str) -> &'static str {
    match status {
        "in_progress" | "inProgress" => "inProgress",
        "completed" | "done" | "skipped" => "completed",
        _ => "pending",
    }
}
/// The plan that a call of `update_steps` sets.
pub fn plan(input: &Value) -> Option<Vec<Value>> {
    let step = |s: &Value| json!({"step": first(s, &["title", "content", "step"]).unwrap_or_default(), "status": plan_status(first(s, &["status"]).unwrap_or_default())});
    Some(input["steps"].as_array()?.iter().map(step).collect())
}

/// What a subagent was started with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Input {
    pub role: Option<String>,
    pub kind: Option<String>,
    pub prompt: Option<String>,
    pub model: Option<String>,
}
impl Input {
    pub fn read(raw: &Value) -> Self {
        let of = |keys: &[&str]| first(raw, keys).map(str::to_owned);
        Self {
            role: of(&["Role", "role"]),
            kind: of(&["TypeName", "typeName", "type_name"]),
            prompt: whole(raw, &["Prompt", "prompt"]),
            model: of(&["Model", "model"]).filter(|m| !m.eq_ignore_ascii_case("inherit")),
        }
    }
    /// Whether they say the same thing about themselves, so that they can be told apart.
    pub fn comparable(&self, o: &Self) -> bool {
        (self.prompt.is_some() && o.prompt.is_some()) || (self.role.is_some() && o.role.is_some())
    }
    pub fn matches(&self, o: &Self) -> bool {
        let same_role = self.role.is_some() && self.role == o.role;
        match (&self.prompt, &o.prompt) {
            (Some(a), Some(b)) => same_prompt(a, b) && (self.role.is_none() || o.role.is_none() || same_role),
            _ => same_role,
        }
    }
}
/// Whether two prompts are one, though a file may have cut one of them.
fn same_prompt(a: &str, b: &str) -> bool {
    let starts = |cut: &str, all: &str| cut_at(cut).is_some_and(|at| at > 0 && all.starts_with(&cut[..at]));
    a == b || starts(a, b) || starts(b, a)
}
/// Where a text says that the rest of it was left out.
fn cut_at(text: &str) -> Option<usize> {
    static CUT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n<truncated \d+ bytes>$").expect("a pattern"));
    CUT.find(text).map(|m| m.start())
}

/// A subagent there is: its conversation, and the file that is kept of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Created {
    pub conversation: String,
    pub log: Option<String>,
}
fn path_of(uri: &str) -> Option<String> {
    let Some(rest) = uri.strip_prefix("file://") else { return uri.starts_with('/').then(|| uri.to_owned()) };
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    path.starts_with('/').then(|| unescaped(path).unwrap_or_else(|| path.to_owned()))
}
/// Reads which subagent was started: from a value, or from a text with one in it.
pub fn created(raw: &Value) -> Option<Created> {
    match raw {
        Value::Object(_) => {
            let log = first(raw, &["logAbsoluteUri", "log_absolute_uri", "logUri", "log_uri"]).and_then(path_of);
            Some(Created { conversation: first(raw, &["conversationId", "conversation_id"])?.to_owned(), log })
        }
        Value::String(text) => {
            let inside = json::without_half_pairs(&text[text.find('{')?..]);
            let value = serde_json::Deserializer::from_str(&inside).into_iter::<Value>().next()?.ok()?;
            created(&value)
        }
        _ => None,
    }
}

// Where the files are.

const FULL: &str = "transcript_full.jsonl";
const COMPACT: &str = "transcript.jsonl";

fn is_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
/// Where the file of a conversation may be, the best first: Antigravity keeps a whole one and one with long texts cut.
pub fn transcripts(id: &str, homes: &[String]) -> Vec<String> {
    let homes = homes.iter().map(|h| h.trim().trim_end_matches('/')).filter(|h| !h.is_empty() && is_id(id));
    let apps = |home: &str| ["antigravity-cli", "antigravity-acp"].map(|app| format!("{home}/{app}/brain/{id}/.system_generated/logs"));
    let mut dirs: Vec<String> = vec![];
    for dir in homes.flat_map(apps) {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    [FULL, COMPACT].iter().flat_map(|file| dirs.iter().map(move |d| format!("{d}/{file}"))).collect()
}
/// The same of a conversation beside another's.
pub fn beside(other: &str, id: &str) -> Vec<String> {
    match other.rfind("/brain/").filter(|_| is_id(id)) {
        Some(at) => [FULL, COMPACT].map(|f| format!("{}/brain/{id}/.system_generated/logs/{f}", &other[..at])).into(),
        None => vec![],
    }
}
pub fn is_full(path: &str) -> bool {
    path.ends_with("/transcript_full.jsonl")
}
/// The whole file beside one with cut texts.
pub fn full_of(path: &str) -> Option<String> {
    path.strip_suffix(COMPACT).filter(|dir| dir.ends_with('/')).map(|dir| format!("{dir}{FULL}"))
}

// Lines about subagents.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Completed,
    Failed,
    Stopped,
}

pub fn started_lines(parent: &str, thread: &str, input: &Input, item: &str) -> Vec<Value> {
    let mut started = json!({"id": thread, "parentThreadId": parent});
    for (key, value) in [("title", &input.role), ("agentRole", &input.kind), ("preview", &input.prompt)] {
        if let Some(value) = value {
            started[key] = json!(value);
        }
    }
    let mut out = vec![json!({"method": "thread/started", "params": {"thread": started}})];
    out.extend(input.model.as_ref().map(|m| model_line(parent, thread, &format!("{item}:model"), m)));
    out
}
/// Says which model a subagent runs on.
fn model_line(parent: &str, thread: &str, item: &str, model: &str) -> Value {
    let item = json!({"type": "subAgentActivity", "id": item, "kind": "started", "agentThreadId": thread, "model": model});
    json!({"method": "item/completed", "params": {"threadId": parent, "item": item}})
}
/// Says how a subagent does, which shows no call of its own.
pub fn status_line(parent: &str, thread: &str, item: &str, status: Status, summary: Option<&str>) -> Value {
    let status = match status {
        Status::Running => "running",
        Status::Completed => "completed",
        Status::Failed => "errored",
        Status::Stopped => "shutdown",
    };
    let item = json!({"type": "collabAgentToolCall", "id": item, "tool": "spawnAgent", "status": "completed", "senderThreadId": parent,
        "receiverThreadIds": [], "agentsStates": {thread: {"status": status, "message": summary}}});
    json!({"method": "item/completed", "params": {"threadId": parent, "item": item}})
}
pub fn closed_line(thread: &str) -> Value {
    json!({"method": "thread/closed", "params": {"threadId": thread}})
}
/// A subagent that couldn't be started.
pub fn failed_line(parent: &str, item: &str, input: &Input) -> Value {
    let item = json!({"type": "collabAgentToolCall", "id": item, "tool": "spawnAgent", "status": "failed", "senderThreadId": parent,
        "receiverThreadIds": [], "prompt": input.prompt.as_deref().unwrap_or_default(), "model": input.model.as_deref().unwrap_or_default(), "agentsStates": {}});
    json!({"method": "item/completed", "params": {"threadId": parent, "item": item}})
}

// The files' steps.

/// A line of a file, when it is a step.
pub fn step_of(line: &str) -> Option<(i64, Value)> {
    let step: Value = json::from_str(line).ok()?;
    Some((step["step_index"].as_i64()?, step)).filter(|(_, s)| s["type"].is_string())
}
/// A text of a cut file: JSON's, which may end anywhere, even inside an escape.
fn uncut(raw: &str) -> String {
    let Some(rest) = raw.strip_prefix('"') else { return raw.to_owned() };
    let (body, mark) = rest.split_at(cut_at(rest).unwrap_or(rest.len()));
    let ends = (0..=12).filter_map(|n| body.len().checked_sub(n)).filter(|at| body.is_char_boundary(*at));
    let read = ends.into_iter().find_map(|at| json::from_str::<String>(&format!("\"{}\"", &body[..at])).ok());
    read.unwrap_or_else(|| body.to_owned()) + mark
}
/// What a call was given: as it is in a whole file, each value as JSON's text in a cut one.
fn args_of(raw: &Value, full: bool) -> Value {
    let Some(given) = raw.as_object() else { return json!({}) };
    if full {
        return raw.clone();
    }
    let one = |v: &Value| v.as_str().map_or_else(|| v.clone(), |s| json::from_str(s).unwrap_or_else(|_| uncut(s).into()));
    given.iter().map(|(k, v)| (k.clone(), one(v))).collect::<Map<_, _>>().into()
}
fn calls_of(step: &Value, full: bool) -> impl Iterator<Item = (&str, Value)> {
    list(&step["tool_calls"]).iter().filter_map(move |c| Some((c["name"].as_str()?, args_of(&c["args"], full))))
}
fn result_of(content: &str) -> String {
    static HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:Created At: [^\n]*\n)?(?:Completed At: [^\n]*\n)?").expect("a pattern"));
    HEAD.replace(content, "").replace("\r\n", "\n")
}
/// What one conversation said to another: which, and what.
fn message_of(step: &Value) -> Option<(String, String)> {
    static MESSAGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[Message\][^\n]*?\bsender=(\S+)(?:[^\n]*?\bcontent=([\s\S]*?))(?:\n</SYSTEM_MESSAGE>|$)").expect("a pattern"));
    let found = MESSAGE.captures(step["content"].as_str()?)?;
    Some((found[1].to_owned(), found[2].trim().to_owned()))
}

/// Subagents that a conversation started, by its file.
pub type Spawn = (Created, Input);

/// The run's own conversation: only what it says of its subagents.
#[derive(Debug)]
pub struct Parent {
    last: i64,
    pending: VecDeque<(String, Value)>,
}
impl Default for Parent {
    fn default() -> Self {
        Self { last: -1, pending: VecDeque::new() }
    }
}
impl Parent {
    pub fn step(&mut self, (n, step): &(i64, Value), full: bool, spawns: &mut Vec<Spawn>, messages: &mut Vec<(String, String)>) {
        if *n <= self.last {
            return;
        }
        self.last = *n;
        match text_of(step, "type") {
            "PLANNER_RESPONSE" => self.pending = calls_of(step, full).map(|(name, args)| (name.to_owned(), args)).collect(),
            "GENERIC" => {
                let call = self.pending.pop_front().filter(|(name, _)| name == INVOKE);
                let made = call.zip(step["content"].as_str().and_then(|c| created(&result_of(c).into())));
                spawns.extend(made.map(|((_, args), created)| (created, Input::read(&args))));
            }
            "SYSTEM_MESSAGE" => messages.extend(message_of(step)),
            _ => {}
        }
    }
}

#[derive(Debug)]
enum Call {
    /// Its report to who started it.
    Reply,
    Steps(Option<Vec<Value>>),
    Subagent(Input),
    /// `stays` is a command meant to go on, which holds nothing up.
    Tool {
        item: Value,
        stays: bool,
    },
}

/// A subagent's conversation, and what it still waits for.
#[derive(Debug)]
pub struct Child {
    pub conversation: String,
    pub thread: String,
    pub parent_thread: String,
    pub parent_conversation: String,
    pub prefix: String,
    pub status: Status,
    pub model: Option<String>,
    pub summary: Option<String>,
    last: i64,
    pending: VecDeque<Call>,
    background: BTreeSet<String>,
    children: BTreeSet<String>,
}
/// What a step of a subagent's leads to.
#[derive(Debug, Default)]
pub struct Stepped {
    pub lines: Vec<Value>,
    pub spawns: Vec<Spawn>,
    pub killed: Vec<String>,
    pub killed_all: bool,
}

/// What is given under each name, and what Antigravity calls it.
type Keys = &'static [(&'static str, &'static [&'static str])];

/// One of a subagent's calls as Codex's item.
fn tool_item(id: &str, name: &str, args: &Value) -> Value {
    let item = |kind: &str| json!({"type": kind, "id": id, "status": "inProgress"});
    match name {
        "run_command" => {
            let mut item = item("commandExecution");
            item["command"] = json!(first(args, &["CommandLine", "command_line", "commandLine", "command"]).unwrap_or_default());
            item["cwd"] = json!(first(args, &["Cwd", "WorkingDirectory", "cwd"]));
            return item;
        }
        "call_mcp_tool" => {
            let mut item = item("mcpToolCall");
            item["server"] = json!(first(args, &["ServerName", "server"]).unwrap_or("mcp"));
            item["tool"] = json!(first(args, &["ToolName", "tool"]).unwrap_or("tool"));
            item["arguments"] = arguments(&args["Arguments"]);
            return item;
        }
        _ => {}
    }
    const FILE: &[&str] = &["Path", "TargetFile", "file_path", "path"];
    let known: Option<(&str, Keys)> = match name {
        "read_file" | "view_file" => Some(("Read", &[("file_path", &["Path", "AbsolutePath", "file_path", "path"])])),
        "edit_file" | "replace_file_content" | "multi_replace_file_content" => Some(("Edit", &[("file_path", FILE)])),
        "write_file" | "write_to_file" => Some(("Write", &[("file_path", FILE)])),
        "grep_search" => Some(("Grep", &[("pattern", &["Query", "pattern"]), ("path", &["SearchPath", "path"])])),
        "find_by_name" => Some(("Glob", &[("pattern", &["Pattern", "pattern"]), ("path", &["SearchDirectory", "path"])])),
        "search_web" => Some(("WebSearch", &[("query", &["query", "Query"])])),
        _ => None,
    };
    let mut given = args.clone();
    for (key, from) in known.iter().flat_map(|(_, keys)| *keys) {
        if let Some(value) = first(args, from) {
            given[*key] = json!(value);
        }
    }
    let mut item = item("dynamicToolCall");
    item["namespace"] = json!(if known.is_some() { "" } else { "acp" });
    item["tool"] = json!(known.map_or(name, |k| k.0));
    item["arguments"] = given;
    item
}
/// What a tool of an MCP server is given, as an object.
pub fn arguments(given: &Value) -> Value {
    match given {
        Value::Object(_) => given.clone(),
        Value::Null => json!({}),
        other => json!({"input": other}),
    }
}
fn is_error(step: &Value) -> bool {
    step["status"] == "ERROR" || step["status"] == "FAILED"
}
fn finished(mut item: Value, step: &Value) -> Value {
    let text = step["content"].as_str().map(result_of).unwrap_or_default();
    let mut failed = is_error(step);
    match text_of(&item, "type") {
        "commandExecution" => {
            let code = step["exit_code"].as_i64();
            failed |= code.is_some_and(|c| c != 0);
            let output = text.split_once("\nCommand output:\n").map(|(_, out)| out).or_else(|| text.strip_prefix("Command output:\n"));
            item["aggregatedOutput"] = json!(output.unwrap_or(&text));
            item["exitCode"] = json!(code);
        }
        "mcpToolCall" if failed => item["error"] = json!({"message": if text.is_empty() { "The call failed." } else { &text }}),
        "mcpToolCall" => item["result"] = json!({"content": [{"type": "text", "text": text}]}),
        _ => {
            item["contentItems"] = json!([{"type": "inputText", "text": text}]);
            item["success"] = json!(!failed);
        }
    }
    item["status"] = json!(if failed { "failed" } else { "completed" });
    item
}

impl Child {
    pub fn new(conversation: &str, thread: &str, (parent_thread, parent_conversation): (&str, &str), seed: &str, model: Option<String>) -> Self {
        Self {
            conversation: conversation.into(),
            thread: thread.into(),
            parent_thread: parent_thread.into(),
            parent_conversation: parent_conversation.into(),
            prefix: format!("{seed}:sub:{conversation}"),
            status: Status::Running,
            model,
            summary: None,
            last: -1,
            pending: VecDeque::new(),
            background: BTreeSet::new(),
            children: BTreeSet::new(),
        }
    }
    /// Says how it does, by an item of this name.
    pub fn says(&self, item: &str) -> Value {
        status_line(&self.parent_thread, &self.thread, &format!("{}:{item}", self.prefix), self.status, self.summary.as_deref())
    }
    fn item(&self, method: &str, item: Value) -> Value {
        json!({"method": method, "params": {"threadId": self.thread, "item": item}})
    }

    pub fn step(&mut self, (n, step): &(i64, Value), full: bool) -> Stepped {
        let mut out = Stepped::default();
        if *n <= self.last {
            return out;
        }
        self.last = *n;
        match text_of(step, "type") {
            "SYSTEM_MESSAGE" => self.told(*n, step, &mut out),
            "PLANNER_RESPONSE" => self.planned(*n, step, full, &mut out),
            "GENERIC" => self.done(*n, step, &mut out),
            _ if is_error(step) => {
                self.status = Status::Failed;
                if let Some(why) = step["content"].as_str().filter(|c| !c.trim().is_empty()) {
                    self.summary = Some(result_of(why));
                }
                out.lines.push(self.says(&format!("end:{n}")));
            }
            _ => {}
        }
        out
    }

    fn told(&mut self, n: i64, step: &Value, out: &mut Stepped) {
        if let Some((sender, content)) = message_of(step) {
            if sender == "system" && content.contains("background tasks have been stopped") {
                self.background.clear();
                self.children.clear();
            } else {
                if !content.to_lowercase().contains("is still running") {
                    self.background.remove(&sender);
                }
                self.children.remove(&sender);
            }
        }
        // Word that comes after it was done sets it to work again.
        if n > 0 && self.status != Status::Running {
            (self.status, self.summary) = (Status::Running, None);
            out.lines.push(self.says(&format!("resume:{n}")));
        }
    }

    fn planned(&mut self, n: i64, step: &Value, full: bool, out: &mut Stepped) {
        for call in std::mem::take(&mut self.pending) {
            if let Call::Tool { item, .. } = call {
                out.lines.push(self.item("item/completed", finished(item, &json!({"content": ""}))));
            }
        }
        if let Some(model) = first(step, &["model"]).filter(|m| self.model.as_deref() != Some(m) && self.status == Status::Running) {
            self.model = Some(model.to_owned());
            out.lines.push(model_line(&self.parent_thread, &self.thread, &format!("{}:model:{n}", self.prefix), model));
        }
        if let Some(thought) = first(step, &["thinking"]) {
            let item = json!({"type": "reasoning", "id": format!("{}:think:{n}", self.prefix), "summary": [thought], "content": []});
            out.lines.push(self.item("item/completed", item));
        }
        let calls: Vec<(&str, Value)> = calls_of(step, full).collect();
        let is_last = calls.is_empty();
        for (i, (name, args)) in calls.into_iter().enumerate() {
            let call = self.called(&format!("{n}:{i}"), name, &args, out);
            self.pending.push_back(call);
        }

        let waits = !self.background.is_empty() || !self.children.is_empty();
        if let Some(said) = step["content"].as_str().filter(|c| !c.trim().is_empty()) {
            // Its last words may be the report it sent already.
            if !(is_last && self.summary.as_deref().is_some_and(|s| s.trim() == said.trim())) {
                out.lines.push(self.item("item/completed", json!({"type": "agentMessage", "id": format!("{}:msg:{n}", self.prefix), "text": said})));
            }
            if is_last && !waits && self.summary.is_none() {
                self.summary = Some(said.to_owned());
            }
        }
        self.status = match text_of(step, "status") {
            "ERROR" | "FAILED" => Status::Failed,
            "CANCELED" | "CANCELLED" => Status::Stopped,
            "DONE" if is_last && !waits => Status::Completed,
            _ => return,
        };
        out.lines.push(self.says(&format!("end:{n}")));
    }

    fn called(&mut self, at: &str, name: &str, args: &Value, out: &mut Stepped) -> Call {
        match name {
            SEND if first(args, &["Recipient", "recipient"]) == Some(&self.parent_conversation) => {
                if let Some(said) = whole(args, &["Message", "message"]).filter(|m| !m.trim().is_empty()) {
                    out.lines.push(self.item("item/completed", json!({"type": "agentMessage", "id": format!("{}:reply:{at}", self.prefix), "text": said})));
                    self.summary = Some(said);
                }
                return Call::Reply;
            }
            INVOKE => return Call::Subagent(Input::read(args)),
            STEPS => return Call::Steps(plan(args)),
            MANAGE => match first(args, &["Action", "action"]) {
                Some("kill_all") => {
                    out.killed_all = true;
                    self.children.clear();
                }
                Some("kill") => {
                    for id in list(&args["ConversationIds"]).iter().filter_map(Value::as_str).map(str::trim).filter(|id| !id.is_empty()) {
                        self.children.remove(id);
                        out.killed.push(id.to_owned());
                    }
                }
                _ => {}
            },
            "manage_task" if first(args, &["Action", "action"]) == Some("kill") => {
                if let Some(task) = first(args, &["TaskId", "taskId", "task_id"]) {
                    self.background.remove(task);
                }
            }
            _ => {}
        }
        let item = tool_item(&format!("{}:tool:{at}", self.prefix), name, args);
        out.lines.push(self.item("item/started", item.clone()));
        Call::Tool { item, stays: args["IsDaemon"] == true }
    }

    fn done(&mut self, n: i64, step: &Value, out: &mut Stepped) {
        static IN_BACKGROUND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Tool is running as a background task with task id:\s*(\S+)").expect("a pattern"));
        match self.pending.pop_front() {
            Some(Call::Steps(Some(plan))) if !is_error(step) => {
                let params = json!({"threadId": self.thread, "turnId": format!("{}:plan", self.prefix), "plan": plan});
                out.lines.push(json!({"method": "turn/plan/updated", "params": params}));
            }
            Some(Call::Subagent(input)) => {
                if let Some(created) = step["content"].as_str().and_then(|c| created(&result_of(c).into())) {
                    self.children.insert(created.conversation.clone());
                    out.spawns.push((created, input));
                }
            }
            Some(Call::Tool { item, stays }) => {
                let named = step["content"].as_str().and_then(|c| IN_BACKGROUND.captures(c)).map(|m| m[1].to_owned());
                let task = named.or_else(|| (step["status"] == "RUNNING").then(|| format!("running:{n}")));
                self.background.extend(task.filter(|_| !stays));
                out.lines.push(self.item("item/completed", finished(item, step)));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn child() -> Child {
        Child::new("c", "c", ("main", "main"), "s", None)
    }
    fn walk(child: &mut Child, steps: &[Value]) -> Vec<Value> {
        let mut lines = vec![];
        for (n, step) in steps.iter().enumerate() {
            let mut step = step.clone();
            step["step_index"] = json!(n);
            lines.extend(child.step(&step_of(&step.to_string()).unwrap(), true).lines);
        }
        lines
    }
    fn planned(status: &str, content: &str, calls: Value) -> Value {
        json!({"type": "PLANNER_RESPONSE", "status": status, "content": content, "tool_calls": calls})
    }
    fn outcome(content: &str) -> Value {
        json!({"type": "GENERIC", "status": "DONE", "content": content})
    }
    fn item(line: &Value) -> &Value {
        &line["params"]["item"]
    }

    #[test]
    fn a_started_subagent_is_read_from_what_was_said() {
        let said = json!("Created the following subagent:\n{\"conversationId\": \"a-1\", \"logAbsoluteUri\": \"file:///tmp/a%20b/t.jsonl\"}\nand more {");
        assert_eq!(created(&said), Some(Created { conversation: "a-1".into(), log: Some("/tmp/a b/t.jsonl".into()) }));
        assert_eq!(created(&json!({"conversation_id": "x"})).unwrap().log, None);
        assert_eq!((created(&json!("nothing")), created(&json!("{}"))), (None, None));
        let cut = Input { prompt: Some("Look at\n<truncated 9 bytes>".into()), ..Input::default() };
        assert!(cut.matches(&Input { prompt: Some("Look at all".into()), ..Input::default() }));
        assert!(!cut.matches(&Input { prompt: Some("Look away".into()), ..Input::default() }));
    }

    #[test]
    fn a_cut_files_values_are_read() {
        let args = args_of(&json!({"a": "\"x\\ny\"", "n": "3", "cut": "\"Line 1\\nLine \\u00\n<truncated 11 bytes>", "raw": "plain"}), false);
        assert_eq!(args, json!({"a": "x\ny", "n": 3, "cut": "Line 1\nLine \n<truncated 11 bytes>", "raw": "plain"}));
        let homes = ["/h/".to_owned(), "/h".to_owned()];
        assert_eq!(transcripts("s", &homes)[0], "/h/antigravity-cli/brain/s/.system_generated/logs/transcript_full.jsonl");
        assert_eq!((transcripts("s", &homes).len(), transcripts("../s", &homes).len()), (4, 0));
        assert_eq!(full_of("/a/transcript.jsonl").as_deref(), Some("/a/transcript_full.jsonl"));
    }

    #[test]
    fn a_subagent_shows_its_work_and_reports() {
        let mut c = child();
        let lines = walk(
            &mut c,
            &[
                planned("DONE", "", json!([{"name": "read_file", "args": {"Path": "/a"}}, {"name": "run_command", "args": {"CommandLine": "ls"}}])),
                outcome("Created At: x\nhello"),
                json!({"type": "GENERIC", "status": "DONE", "content": "The command ran.\nCommand output:\na\n", "exit_code": 2}),
                planned("DONE", "", json!([{"name": SEND, "args": {"Recipient": "main", "Message": "All fine"}}])),
                outcome("sent"),
                planned("DONE", "All fine", json!([])),
            ],
        );
        let seen: Vec<_> = lines.iter().map(|l| (text_of(item(l), "type"), text_of(item(l), "status"))).collect();
        let want = [
            ("dynamicToolCall", "inProgress"),
            ("commandExecution", "inProgress"),
            ("dynamicToolCall", "completed"),
            ("commandExecution", "failed"),
            ("agentMessage", ""),
            ("collabAgentToolCall", "completed"),
        ];
        assert_eq!(seen, want);
        assert_eq!((item(&lines[2])["contentItems"][0]["text"].clone(), item(&lines[3])["aggregatedOutput"].clone()), (json!("hello"), json!("a\n")));
        assert_eq!(item(&lines[5])["agentsStates"]["c"], json!({"status": "completed", "message": "All fine"}));
    }

    #[test]
    fn a_subagent_that_waits_is_not_done() {
        let mut c = child();
        let started = json!([{"name": "run_command", "args": {"CommandLine": "make"}}]);
        let waits =
            [planned("DONE", "", started), outcome("Tool is running as a background task with task id: t-1"), planned("DONE", "Waiting for make.", json!([]))];
        walk(&mut c, &waits);
        assert_eq!((c.status, c.summary.as_deref()), (Status::Running, None));
        let told = |content: &str| json!({"type": "SYSTEM_MESSAGE", "content": format!("[Message] sender=t-1 content={content}")});
        let next = |c: &mut Child, n: i64, step: Value| c.step(&(n, step), true);
        next(&mut c, 3, told("make is still running"));
        next(&mut c, 4, planned("DONE", "Still waiting.", json!([])));
        assert_eq!(c.status, Status::Running);
        next(&mut c, 5, told("make is done"));
        next(&mut c, 6, planned("DONE", "Built.", json!([])));
        assert_eq!((c.status, c.summary.as_deref()), (Status::Completed, Some("Built.")));
        let again = next(&mut c, 7, told("one more thing"));
        assert_eq!((c.status, item(&again.lines[0])["agentsStates"]["c"]["status"].clone()), (Status::Running, json!("running")));
    }
}

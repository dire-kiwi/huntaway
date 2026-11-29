//! An ACP session's messages as a Codex run's output lines (apps/server/src/agents/acp/map.ts; the contract at the top
//! of spec.ts), as a function of the mapping's state and one message: each function here takes the state and gives the
//! lines to write. The adapter ([`super::run`]) writes them to the run's output, where the board reads them as it reads
//! `codex-run`'s. Item ids start with the run's `seed`, so a resumed session's next run doesn't reuse the ids of the
//! thread's items: `<seed>:msg:<n>`, `<seed>:think:<n>`, `<seed>:tool:<toolCallId>`.
//!
//! - Text chunks make one item each run of chunks: an `agentMessage` (with `item/agentMessage/delta`s) or a
//!   `reasoning` item, completed when another kind of update comes, or the turn ends.
//! - A tool call is an item from its first `tool_call` (once it says enough, or a permission is asked about it, or it's
//!   done) to the `tool_call_update` that says it's `completed` or `failed`: a `commandExecution`, a `fileChange`, an
//!   `mcpToolCall`, else a `dynamicToolCall` in namespace `acp`. A call whose permission the board refused is
//!   `declined`.
//! - A plan is `turn/plan/updated`; a `usage_update` and the prompt's `usage` `thread/tokenUsage/updated`.
//! - A permission request is one of Codex's requests (an id of the mapping's own), with its item as `item`.
//!
//! Lines are `serde_json` values built in the TypeScript's insertion order, written with [`super::js::stringify`].

use std::sync::LazyLock;

use huntaway_shared::approval_rules::BOARD_SERVER_NAMES;
use huntaway_shared::board_tools::BOARD_TOOLS;
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Map, Value, json};

use super::diff::unified_diff;
use super::js::stringify;
use super::protocol::{
    PermissionOption, PermissionRequest, PromptUsage, SessionUpdate, ToolCallFields, block_text,
};
use crate::codex::items::{MODEL_METHOD, tool_use};
use crate::json::{js_trim, js_value};

/// A line of output (a Codex-shaped notification or request), to write as JSON.
pub type Line = Value;

/// Token counts as Codex's `thread/tokenUsage/updated` has them (`inputTokens` with the cached ones).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Tokens {
    pub input_tokens: f64,
    pub cached_input_tokens: f64,
    pub output_tokens: f64,
    pub reasoning_output_tokens: f64,
    pub total_tokens: f64,
}

impl Tokens {
    pub fn to_value(&self) -> Value {
        json!({
            "inputTokens": js_value(self.input_tokens),
            "cachedInputTokens": js_value(self.cached_input_tokens),
            "outputTokens": js_value(self.output_tokens),
            "reasoningOutputTokens": js_value(self.reasoning_output_tokens),
            "totalTokens": js_value(self.total_tokens),
        })
    }

    fn plus(&self, b: &Tokens) -> Tokens {
        Tokens {
            input_tokens: self.input_tokens + b.input_tokens,
            cached_input_tokens: self.cached_input_tokens + b.cached_input_tokens,
            output_tokens: self.output_tokens + b.output_tokens,
            reasoning_output_tokens: self.reasoning_output_tokens + b.reasoning_output_tokens,
            total_tokens: self.total_tokens + b.total_tokens,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemType {
    CommandExecution,
    FileChange,
    McpToolCall,
    DynamicToolCall,
}

impl ItemType {
    pub fn as_str(self) -> &'static str {
        match self {
            ItemType::CommandExecution => "commandExecution",
            ItemType::FileChange => "fileChange",
            ItemType::McpToolCall => "mcpToolCall",
            ItemType::DynamicToolCall => "dynamicToolCall",
        }
    }
}

/// A tool call of the turn: what the agent said of it so far, and how far the board has seen it.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    pub item_id: String,
    pub fields: ToolCallFields,
    /// Fixed when its item starts.
    pub kind: Option<ItemType>,
    pub started: bool,
    pub done: bool,
    /// The board refused its permission: it ends `declined`.
    pub rejected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextType {
    AgentMessage,
    Reasoning,
}

/// The text item being streamed.
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub kind: TextType,
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AcpState {
    pub seed: String,
    /// The ACP session: the Codex thread.
    pub thread_id: String,
    pub turn_id: Option<String>,
    pub turns: u64,
    /// Text items so far, for their ids.
    pub texts: u64,
    pub text: Option<Text>,
    /// The turn's tool calls, by ACP `toolCallId`, in the order they came.
    pub tools: IndexMap<String, Tool>,
    /// The run's tokens so far.
    pub total: Tokens,
    /// The context's latest size (`usage_update`): used, size.
    pub context: Option<(f64, f64)>,
    /// Requests so far, for their ids.
    pub requests: u64,
}

pub fn initial_state(seed: &str, thread_id: &str) -> AcpState {
    AcpState {
        seed: seed.into(),
        thread_id: thread_id.into(),
        turn_id: None,
        turns: 0,
        texts: 0,
        text: None,
        tools: IndexMap::new(),
        total: Tokens::default(),
        context: None,
        requests: 0,
    }
}

fn is_record(v: &Value) -> bool {
    v.is_object()
}

fn str_of<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a str> {
    v?.as_object()?.get(key)?.as_str()
}

fn first_str<'a>(v: Option<&'a Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .filter_map(|k| str_of(v, k))
        .find(|s| !js_trim(s).is_empty())
}

fn int(v: Option<&Value>, keys: &[&str]) -> Option<Value> {
    let o = v?.as_object()?;
    keys.iter().find_map(|k| match o.get(*k) {
        Some(Value::Number(n)) if n.as_f64().is_some_and(|f| f.fract() == 0.0) => {
            Some(Value::Number(n.clone()))
        }
        _ => None,
    })
}

// ---------- lines ----------

/// The session started (or was resumed): its id is the thread's.
pub fn thread_started(state: &AcpState) -> Line {
    json!({"method": "thread/started", "params": {"thread": {"id": state.thread_id}}})
}

/// The model the session runs on, for the board's token counts.
pub fn model_line(state: &AcpState, model: &str) -> Line {
    json!({"method": MODEL_METHOD, "params": {"threadId": state.thread_id, "model": model}})
}

/// A warning for the thread.
pub fn warning(message: &str) -> Line {
    json!({"method": "warning", "params": {"message": message}})
}

fn params(state: &AcpState, rest: Value) -> Value {
    let mut o = Map::new();
    o.insert("threadId".into(), state.thread_id.clone().into());
    if let Some(t) = &state.turn_id {
        o.insert("turnId".into(), t.clone().into());
    }
    if let Value::Object(rest) = rest {
        for (k, v) in rest {
            o.insert(k, v);
        }
    }
    Value::Object(o)
}

fn item_line(state: &AcpState, method: &str, item: Value) -> Line {
    json!({"method": method, "params": params(state, json!({"item": item}))})
}

// ---------- text ----------

fn text_item(t: &Text, done: bool) -> Value {
    match t.kind {
        TextType::AgentMessage => {
            json!({"type": "agentMessage", "id": t.id, "text": if done { t.text.as_str() } else { "" }})
        }
        TextType::Reasoning => json!({
            "type": "reasoning",
            "id": t.id,
            "summary": if done && !t.text.is_empty() { vec![t.text.clone()] } else { vec![] },
            "content": [],
        }),
    }
}

/// The text item being streamed, completed.
fn close_text(state: &mut AcpState) -> Vec<Line> {
    match state.text.take() {
        None => vec![],
        Some(t) => vec![item_line(state, "item/completed", text_item(&t, true))],
    }
}

fn chunk(state: &mut AcpState, kind: TextType, text: &str) -> Vec<Line> {
    if text.is_empty() {
        return vec![];
    }
    let mut lines = if state.text.as_ref().is_some_and(|t| t.kind != kind) {
        close_text(state)
    } else {
        vec![]
    };
    if state.text.is_none() {
        let n = state.texts + 1;
        let t = Text {
            kind,
            id: format!(
                "{}:{}:{n}",
                state.seed,
                if kind == TextType::AgentMessage {
                    "msg"
                } else {
                    "think"
                }
            ),
            text: String::new(),
        };
        state.texts = n;
        lines.push(item_line(state, "item/started", text_item(&t, false)));
        state.text = Some(t);
    }
    let open = state.text.as_mut().expect("a text is open");
    open.text.push_str(text);
    let id = open.id.clone();
    if kind == TextType::AgentMessage {
        lines.push(json!({
            "method": "item/agentMessage/delta",
            "params": params(state, json!({"itemId": id, "delta": text})),
        }));
    }
    lines
}

// ---------- tool calls ----------

const COMMAND_KEYS: [&str; 5] = [
    "CommandLine",
    "command_line",
    "commandLine",
    "command",
    "cmd",
];
const CWD_KEYS: [&str; 5] = [
    "Cwd",
    "WorkingDirectory",
    "working_dir",
    "workingDir",
    "cwd",
];

/// JavaScript's `\s` (with the `u` flag) as a regex class.
const S: &str = r"[\s\x{FEFF}--\x{85}]";

fn re(pattern: &str) -> Regex {
    Regex::new(
        &pattern
            .replace("\\s", S)
            .replace("\\S", &format!("[^{}]", &S[1..S.len() - 1])),
    )
    .expect("a regex")
}

static BACKTICKS: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)^`(.*)`$"));
static VERB: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:Running|Run|Calling|Call)\s+"));
static PREFIXED: LazyLock<Regex> =
    LazyLock::new(|| re(r"^mcp__([A-Za-z0-9_-]+?)__([A-Za-z0-9_-]+)$"));
static SPLIT: LazyLock<Regex> =
    LazyLock::new(|| re(r"^([A-Za-z0-9_-]+)\s*[./:]\s*([A-Za-z0-9_-]+)$"));
static BARE: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)^([A-Za-z0-9_]+)(?::\s*\{.*)?$"));
pub(crate) static TOKEN: LazyLock<Regex> = LazyLock::new(|| re(r"^\S+\s+(\S+)$"));

/// The command an `execute` call runs: Antigravity's `rawInput` keys, else its title (without the backticks round
/// it).
fn command_of(f: &ToolCallFields, execute: bool) -> Option<String> {
    let raw = first_str(f.raw_input.as_ref(), &COMMAND_KEYS)
        .or_else(|| first_str(f.raw_output.as_ref(), &["commandLine", "command_line"]));
    if let Some(raw) = raw {
        return Some(js_trim(raw).to_owned());
    }
    if !execute {
        return None;
    }
    let title = js_trim(f.title.as_deref().unwrap_or_default());
    let title = BACKTICKS.replace(title, "$1");
    (!title.is_empty()).then(|| title.into_owned())
}

fn change(path: &str, kind: &str, diff: Option<String>) -> Value {
    json!({"path": path, "kind": {"type": kind}, "diff": diff})
}

fn changes_of(f: &ToolCallFields) -> Vec<Value> {
    let diffs: Vec<Value> = f
        .content
        .iter()
        .flatten()
        .filter(|c| c.get("type").and_then(Value::as_str) == Some("diff") && is_record(c))
        .filter_map(|c| {
            let path = str_of(Some(c), "path")?;
            let before = str_of(Some(c), "oldText");
            let after = str_of(Some(c), "newText").unwrap_or_default();
            let kind = if before.is_none() {
                "add"
            } else if f.kind.as_deref() == Some("delete") && after.is_empty() {
                "delete"
            } else {
                "update"
            };
            Some(change(path, kind, Some(unified_diff(before, after))))
        })
        .collect();
    if !diffs.is_empty() {
        return diffs;
    }
    f.locations
        .iter()
        .flatten()
        .filter_map(|l| {
            let path = str_of(Some(l), "path")?;
            let kind = if f.kind.as_deref() == Some("delete") {
                "delete"
            } else {
                "update"
            };
            Some(change(path, kind, None))
        })
        .collect()
}

/// The board's own MCP server, which a call of one of its tools is on when the agent doesn't say.
const BOARD: &str = BOARD_SERVER_NAMES[0];

/// An MCP server's tool call.
#[derive(Debug, Clone, PartialEq)]
pub struct Mcp {
    pub server: String,
    pub tool: String,
    pub args: Value,
    /// The agent named its server (`rawInput`, `_meta` or the title). A call of one of the board's tools on a server
    /// it doesn't name is shown as the board's, but isn't allowed as the board's own without asking.
    pub named: bool,
}

/// An MCP server's tool call: its server, tool and arguments, if it is one. Antigravity marks them
/// `_meta.is_mcp_tool_call`, titles them `Running <tool>` (`Run <tool>?` when it asks), and has
/// `rawInput: {server, tool, arguments}`; other agents title them `mcp__<server>__<tool>`.
pub fn mcp_of(f: &ToolCallFields) -> Option<Mcp> {
    let raw = f.raw_input.as_ref().filter(|r| is_record(r));
    let title = js_trim(f.title.as_deref().unwrap_or_default());
    let title = VERB.replace(title, "");
    let title = title.strip_suffix('?').unwrap_or(&title);
    let title = js_trim(title);
    // Only a bare `mcp__<server>__<tool>` names an MCP call: a title can be a command's text. It names the server only
    // when it splits one way (one `__` after `mcp__`).
    if let Some(c) = PREFIXED.captures(title) {
        let tool = c[2].to_owned();
        return Some(Mcp {
            server: c[1].to_owned(),
            named: !tool.contains("__"),
            tool,
            args: raw.cloned().unwrap_or_else(|| json!({})),
        });
    }
    let m = f.meta.as_ref().filter(|m| is_record(m))?;
    if m.get("is_mcp_tool_call") != Some(&Value::Bool(true)) {
        return None;
    }
    let raw_server = first_str(raw, &["server", "server_name", "serverName"]);
    let raw_tool = first_str(raw, &["tool", "tool_name", "toolName"]);
    // Antigravity's wrapper: the call's own arguments are inside it.
    let wrapped = (raw_server.is_some() || raw_tool.is_some()) && raw.is_some();
    let args = if wrapped {
        match raw.and_then(|r| r.get("arguments")) {
            Some(inner) if is_record(inner) => inner.clone(),
            _ => json!({}),
        }
    } else {
        raw.cloned().unwrap_or_else(|| json!({}))
    };
    let split = SPLIT.captures(title);
    let bare = BARE.captures(title).map(|c| c[1].to_owned());
    let tool: String = raw_tool
        .or_else(|| first_str(Some(m), &["tool_name", "toolName", "tool"]))
        .map(str::to_owned)
        .or_else(|| split.as_ref().map(|s| s[2].to_owned()))
        .or(bare)
        .unwrap_or_else(|| {
            if title.is_empty() {
                "tool".into()
            } else {
                title.to_owned()
            }
        });
    let named: Option<String> = raw_server
        .or_else(|| {
            first_str(
                Some(m),
                &["server_name", "serverName", "mcp_server", "server"],
            )
        })
        .map(str::to_owned)
        .or_else(|| split.as_ref().map(|s| s[1].to_owned()));
    let server = named.clone().unwrap_or_else(|| {
        if BOARD_TOOLS.contains(&tool.as_str()) {
            BOARD.into()
        } else {
            "mcp".into()
        }
    });
    Some(Mcp {
        server: js_trim(&server).to_owned(),
        tool: js_trim(&tool).to_owned(),
        args,
        named: named.is_some(),
    })
}

/// `acp/requestPermission`'s fields for an MCP call: its `server` and `server_tool`, and `server_named`.
fn mcp_fields(mcp: Option<&Mcp>, o: &mut Map<String, Value>) {
    match mcp {
        None => {
            o.insert("server_named".into(), false.into());
        }
        Some(m) => {
            o.insert("server".into(), m.server.clone().into());
            o.insert("server_tool".into(), m.tool.clone().into());
            o.insert("server_named".into(), m.named.into());
        }
    }
}

/// What a call is. A command or an edit by its kind (or content) first, whatever its title says.
pub fn type_of(f: &ToolCallFields) -> ItemType {
    let kind = f.kind.as_deref();
    if kind == Some("execute") {
        return ItemType::CommandExecution;
    }
    let diff = f
        .content
        .iter()
        .flatten()
        .any(|c| is_record(c) && c.get("type").and_then(Value::as_str) == Some("diff"));
    if diff || matches!(kind, Some("edit" | "delete" | "move")) {
        return ItemType::FileChange;
    }
    if mcp_of(f).is_some() {
        return ItemType::McpToolCall;
    }
    if kind.is_none() && command_of(f, false).is_some() {
        return ItemType::CommandExecution;
    }
    ItemType::DynamicToolCall
}

/// Whether a call says enough to be shown: a command its command, an edit its changes.
fn ready(f: &ToolCallFields, kind: ItemType) -> bool {
    match kind {
        ItemType::CommandExecution => command_of(f, true).is_some(),
        ItemType::FileChange => !changes_of(f).is_empty(),
        _ => true,
    }
}

/// What a call's result says, as text: its text content, else Antigravity's output keys, else its raw output.
fn output_of(f: &ToolCallFields) -> String {
    let texts: Vec<String> = f
        .content
        .iter()
        .flatten()
        .filter(|c| is_record(c) && c.get("type").and_then(Value::as_str) == Some("content"))
        .map(|c| block_text(c.get("content")))
        .filter(|t| !t.is_empty())
        .collect();
    if !texts.is_empty() {
        return texts.join("\n");
    }
    match &f.raw_output {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(raw) => first_str(
            Some(raw),
            &[
                "combinedOutput",
                "combined_output",
                "output",
                "stdout",
                "result",
                "text",
            ],
        )
        .map(str::to_owned)
        .unwrap_or_else(|| stringify(raw)),
    }
}

fn status_of(tool: &Tool) -> &'static str {
    match tool.fields.status.as_deref() {
        Some("completed") => "completed",
        Some("failed") if tool.rejected => "declined",
        Some("failed") => "failed",
        _ if tool.rejected && tool.done => "declined",
        _ => "inProgress",
    }
}

fn arguments_of(f: &ToolCallFields) -> Value {
    let paths: Vec<&str> = f
        .locations
        .iter()
        .flatten()
        .filter_map(|l| str_of(Some(l), "path"))
        .collect();
    let mut o = Map::new();
    if let Some(t) = &f.title {
        o.insert("title".into(), t.clone().into());
    }
    match &f.raw_input {
        Some(Value::Object(raw)) => {
            for (k, v) in raw {
                o.insert(k.clone(), v.clone());
            }
        }
        None | Some(Value::Null) => {}
        Some(raw) => {
            o.insert("input".into(), raw.clone());
        }
    }
    if !paths.is_empty() {
        o.insert("paths".into(), json!(paths));
    }
    Value::Object(o)
}

/// The Codex item a tool call is, as far as it has gone.
pub fn codex_item(tool: &Tool) -> Value {
    let f = &tool.fields;
    let kind = tool.kind.unwrap_or_else(|| type_of(f));
    let status = status_of(tool);
    let finished = status != "inProgress";
    let mut o = Map::new();
    o.insert("type".into(), kind.as_str().into());
    o.insert("id".into(), tool.item_id.clone().into());
    o.insert("status".into(), status.into());
    match kind {
        ItemType::CommandExecution => {
            o.insert(
                "command".into(),
                command_of(f, true).unwrap_or_default().into(),
            );
            let cwd = first_str(f.raw_input.as_ref(), &CWD_KEYS)
                .or_else(|| first_str(f.raw_output.as_ref(), &["workingDir", "working_dir"]));
            o.insert("cwd".into(), cwd.into());
            if finished {
                o.insert("aggregatedOutput".into(), output_of(f).into());
                o.insert(
                    "exitCode".into(),
                    int(f.raw_output.as_ref(), &["exitCode", "exit_code"]).unwrap_or(Value::Null),
                );
            }
        }
        ItemType::FileChange => {
            o.insert("changes".into(), Value::Array(changes_of(f)));
        }
        ItemType::McpToolCall => {
            let mcp = mcp_of(f).unwrap_or(Mcp {
                server: "mcp".into(),
                tool: "tool".into(),
                args: json!({}),
                named: false,
            });
            let text = output_of(f);
            o.insert("server".into(), mcp.server.into());
            o.insert("tool".into(), mcp.tool.into());
            o.insert("arguments".into(), mcp.args);
            if finished {
                if status == "completed" {
                    o.insert(
                        "result".into(),
                        json!({"content": [{"type": "text", "text": text}]}),
                    );
                    o.insert("error".into(), Value::Null);
                } else {
                    let message = if !text.is_empty() {
                        text
                    } else if status == "declined" {
                        "The call was declined.".into()
                    } else {
                        "The call failed.".into()
                    };
                    o.insert("result".into(), Value::Null);
                    o.insert("error".into(), json!({"message": message}));
                }
            }
        }
        ItemType::DynamicToolCall => {
            let k = f.kind.as_deref().unwrap_or("other");
            let name = if k != "other" {
                k.to_owned()
            } else {
                match js_trim(f.title.as_deref().unwrap_or_default()) {
                    "" => "other".into(),
                    t => t.to_owned(),
                }
            };
            o.insert("namespace".into(), "acp".into());
            o.insert("tool".into(), name.into());
            o.insert("arguments".into(), arguments_of(f));
            if finished {
                o.insert(
                    "contentItems".into(),
                    json!([{"type": "inputText", "text": output_of(f)}]),
                );
                o.insert("success".into(), (status == "completed").into());
            }
        }
    }
    Value::Object(o)
}

/// Fields of an update over what was known: those it gives replace the earlier.
fn merged(was: &ToolCallFields, next: &ToolCallFields) -> ToolCallFields {
    ToolCallFields {
        tool_call_id: was.tool_call_id.clone(),
        title: next.title.clone().or_else(|| was.title.clone()),
        kind: next.kind.clone().or_else(|| was.kind.clone()),
        status: next.status.clone().or_else(|| was.status.clone()),
        content: next.content.clone().or_else(|| was.content.clone()),
        locations: next.locations.clone().or_else(|| was.locations.clone()),
        raw_input: next.raw_input.clone().or_else(|| was.raw_input.clone()),
        raw_output: next.raw_output.clone().or_else(|| was.raw_output.clone()),
        meta: next.meta.clone().or_else(|| was.meta.clone()),
    }
}

/// Antigravity's questions share the permission method; their tool calls aren't tools.
pub fn is_question(tool_call_id: &str) -> bool {
    tool_call_id.starts_with("interaction_")
}

/// A tool call's fields taken in; its item started (if it says enough, or `force`) or completed as they say.
fn on_tool(state: &mut AcpState, fields: &ToolCallFields, force: bool) -> Vec<Line> {
    if is_question(&fields.tool_call_id) {
        return vec![];
    }
    let mut lines = close_text(state);
    let was = state.tools.get(&fields.tool_call_id);
    if was.is_some_and(|w| w.done) {
        return lines;
    }
    let f = match was {
        None => fields.clone(),
        Some(w) => merged(&w.fields, fields),
    };
    let finished = matches!(f.status.as_deref(), Some("completed" | "failed"));
    let mut tool = match was {
        None => Tool {
            item_id: format!("{}:tool:{}", state.seed, fields.tool_call_id),
            fields: f.clone(),
            kind: None,
            started: false,
            done: false,
            rejected: false,
        },
        Some(w) => Tool {
            fields: f.clone(),
            ..w.clone()
        },
    };
    if !tool.started && (force || finished || ready(&f, type_of(&f))) {
        tool.kind = Some(type_of(&f));
        tool.started = true;
        lines.push(item_line(state, "item/started", codex_item(&tool)));
    }
    if finished && tool.started {
        tool.done = true;
        lines.push(item_line(state, "item/completed", codex_item(&tool)));
    }
    state.tools.insert(fields.tool_call_id.clone(), tool);
    lines
}

// ---------- the turn ----------

/// A turn starts (a `session/prompt` is sent).
pub fn start_turn(state: &mut AcpState) -> Vec<Line> {
    // Text the agent sent after the last turn's end is completed before this one starts.
    let mut lines = close_text(state);
    state.turns += 1;
    let id = format!("{}:turn:{}", state.seed, state.turns);
    state.turn_id = Some(id.clone());
    state.tools.clear();
    lines.push(json!({
        "method": "turn/started",
        "params": {"threadId": state.thread_id, "turn": {"id": id, "status": "inProgress", "items": []}},
    }));
    lines
}

/// The text item being streamed, completed: when the adapter is done, for text the agent sent after its last turn.
pub fn settle(state: &mut AcpState) -> Vec<Line> {
    close_text(state)
}

fn plan_status(s: &str) -> &'static str {
    match s {
        "in_progress" => "inProgress",
        "completed" => "completed",
        _ => "pending",
    }
}

fn usage_line(state: &AcpState, last: Tokens) -> Line {
    let mut usage = Map::new();
    usage.insert("total".into(), state.total.to_value());
    usage.insert("last".into(), last.to_value());
    if let Some((_, size)) = state.context {
        usage.insert("modelContextWindow".into(), js_value(size));
    }
    json!({
        "method": "thread/tokenUsage/updated",
        "params": params(state, json!({"tokenUsage": usage})),
    })
}

/// One `session/update` of the session's.
pub fn update(state: &mut AcpState, u: &SessionUpdate) -> Vec<Line> {
    match u {
        SessionUpdate::AgentMessage(t) => chunk(state, TextType::AgentMessage, t),
        SessionUpdate::AgentThought(t) => chunk(state, TextType::Reasoning, t),
        SessionUpdate::ToolCall(f) | SessionUpdate::ToolCallUpdate(f) => on_tool(state, f, false),
        SessionUpdate::Plan(entries) => {
            let mut lines = close_text(state);
            let plan: Vec<Value> = entries
                .iter()
                .map(|e| {
                    json!({
                        "step": str_of(Some(e), "content").unwrap_or_default(),
                        "status": plan_status(str_of(Some(e), "status").unwrap_or_default()),
                    })
                })
                .collect();
            lines.push(json!({"method": "turn/plan/updated", "params": params(state, json!({"plan": plan}))}));
            lines
        }
        SessionUpdate::Usage { used, size } => {
            // The context's size, for the context meter; no tokens of the run's (the prompt's usage counts those).
            state.context = Some((*used, *size));
            vec![usage_line(
                state,
                Tokens {
                    total_tokens: *used,
                    ..Tokens::default()
                },
            )]
        }
        // Only a `session/load`'s history has the user's messages, and the adapter drops that.
        SessionUpdate::UserMessage(_) | SessionUpdate::Other(_) => vec![],
    }
}

/// How a turn ended: the prompt's answer, or its failure (an error, or the agent gone).
#[derive(Debug, Clone, PartialEq)]
pub enum TurnEnd {
    Stopped {
        stop_reason: String,
        usage: Option<PromptUsage>,
    },
    Failed {
        message: String,
    },
}

fn stopped(reason: &str) -> Option<&'static str> {
    match reason {
        "max_tokens" => Some("The agent stopped: it reached its token limit."),
        "max_turn_requests" => {
            Some("The agent stopped: it reached its limit of requests in a turn.")
        }
        "refusal" => Some("The agent refused to go on."),
        _ => None,
    }
}

/// A turn's tokens, as Codex counts them: its input with the cached tokens (ACP's agents differ on whether theirs
/// are).
pub fn turn_tokens(u: &PromptUsage) -> Tokens {
    let input = u.input_tokens.unwrap_or(0.0);
    let cached = u.cached_read_tokens.unwrap_or(0.0);
    let output = u.output_tokens.unwrap_or(0.0);
    let total = u.total_tokens.unwrap_or(input + cached + output);
    // A total that has the cached tokens on top of the input's says the input hasn't them.
    let separate = total >= input + cached + output;
    Tokens {
        input_tokens: if separate { input + cached } else { input },
        cached_input_tokens: cached,
        output_tokens: output,
        reasoning_output_tokens: u.thought_tokens.unwrap_or(0.0),
        total_tokens: total,
    }
}

/// The turn ended: its text completed, its refused calls declined, its tokens, and `turn/completed`.
pub fn end_turn(state: &mut AcpState, end: &TurnEnd) -> Vec<Line> {
    let Some(turn_id) = state.turn_id.clone() else {
        return vec![];
    };
    let mut lines = close_text(state);
    for tool in state.tools.values() {
        if tool.rejected && tool.started && !tool.done {
            let done = Tool {
                done: true,
                ..tool.clone()
            };
            lines.push(item_line(state, "item/completed", codex_item(&done)));
        }
    }
    if let TurnEnd::Stopped {
        usage: Some(usage), ..
    } = end
    {
        let turn = turn_tokens(usage);
        state.total = state.total.plus(&turn);
        let total = state.context.map_or(turn.total_tokens, |(used, _)| used);
        lines.push(usage_line(
            state,
            Tokens {
                total_tokens: total,
                ..turn
            },
        ));
    }
    let (status, message) = match end {
        TurnEnd::Failed { message } => ("failed", message.clone()),
        TurnEnd::Stopped { stop_reason, .. } => (
            match stop_reason.as_str() {
                "end_turn" => "completed",
                "cancelled" => "interrupted",
                _ => "failed",
            },
            stopped(stop_reason)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("The agent stopped ({stop_reason}).")),
        ),
    };
    let error = if status == "failed" {
        json!({"message": message})
    } else {
        Value::Null
    };
    lines.push(json!({
        "method": "turn/completed",
        "params": {"threadId": state.thread_id, "turn": {"id": turn_id, "status": status, "items": [], "error": error}},
    }));
    state.turn_id = None;
    state.tools.clear();
    lines
}

// ---------- permissions ----------

/// A permission request the board (or the adapter) is to answer: its id on the output, and what answering it needs.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub id: u64,
    /// The agent's JSON-RPC id for it.
    pub acp_id: Value,
    pub tool_call_id: String,
    pub options: Vec<PermissionOption>,
    pub question: bool,
}

/// The question id an Antigravity question is asked under.
pub const QUESTION_ID: &str = "answer";

fn label(o: &PermissionOption) -> String {
    match js_trim(o.name.as_deref().unwrap_or_default()) {
        "" => o.option_id.clone(),
        n => n.to_owned(),
    }
}

/// `session/request_permission`: the request line for the board (and the item it's about, started if it wasn't).
pub fn ask_permission(
    state: &mut AcpState,
    acp_id: Value,
    req: &PermissionRequest,
) -> (Vec<Line>, Pending) {
    let id = state.requests + 1;
    let call = &req.tool_call;
    let pending = Pending {
        id,
        acp_id,
        tool_call_id: call.tool_call_id.clone(),
        options: req.options.clone(),
        question: is_question(&call.tool_call_id),
    };
    if pending.question {
        let question = json!({
            "id": QUESTION_ID,
            "header": "Question",
            "question": match js_trim(call.title.as_deref().unwrap_or_default()) {
                "" => "Choose an option.",
                t => t,
            },
            "isOther": false,
            "isSecret": false,
            "options": req.options.iter().map(|o| json!({"label": label(o)})).collect::<Vec<_>>(),
        });
        state.requests = id;
        let line = json!({
            "id": id,
            "method": "item/tool/requestUserInput",
            "params": params(state, json!({
                "itemId": format!("{}:q:{}", state.seed, call.tool_call_id),
                "questions": [question],
            })),
        });
        return (vec![line], pending);
    }
    state.requests = id;
    let mut lines = on_tool(state, call, true);
    let Some(tool) = state.tools.get(&call.tool_call_id) else {
        return (lines, pending);
    };
    let item = codex_item(tool);
    let title = js_trim(tool.fields.title.as_deref().unwrap_or_default()).to_owned();
    let mut rest = Map::new();
    rest.insert("itemId".into(), tool.item_id.clone().into());
    let method = match tool.kind {
        Some(ItemType::CommandExecution) => {
            let command = command_of(&tool.fields, true).unwrap_or_default();
            rest.insert("command".into(), command.clone().into());
            rest.insert(
                "cwd".into(),
                item.get("cwd").cloned().unwrap_or(Value::Null),
            );
            if !(title.is_empty() || title == command || title == format!("`{command}`")) {
                rest.insert("reason".into(), title.into());
            }
            "item/commandExecution/requestApproval"
        }
        Some(ItemType::FileChange) => {
            if !title.is_empty() {
                rest.insert("reason".into(), title.into());
            }
            "item/fileChange/requestApproval"
        }
        kind => {
            let used = tool_use(&item);
            let name = used.as_ref().map_or("tool".to_owned(), |u| u.0.clone());
            rest.insert("tool".into(), name.clone().into());
            rest.insert(
                "title".into(),
                if title.is_empty() { name } else { title }.into(),
            );
            let input = match used.map(|u| u.1) {
                None | Some(Value::Null) => json!({}),
                Some(v) => v,
            };
            rest.insert("input".into(), input);
            // The MCP server and tool it calls, each on its own, and whether the agent itself named the server.
            let mcp = if kind == Some(ItemType::McpToolCall) {
                mcp_of(&tool.fields)
            } else {
                None
            };
            mcp_fields(mcp.as_ref(), &mut rest);
            "acp/requestPermission"
        }
    };
    let line = json!({
        "id": id,
        "method": method,
        "params": params(state, Value::Object(rest)),
        "item": item,
    });
    lines.push(line);
    (lines, pending)
}

/// The agent's answer to a permission request: an option it offered, or cancelled.
pub fn selected(option_id: &str) -> Value {
    json!({"outcome": {"outcome": "selected", "optionId": option_id}})
}

pub fn cancelled() -> Value {
    json!({"outcome": {"outcome": "cancelled"}})
}

fn pick(options: &[PermissionOption], kinds: &[&str]) -> Value {
    kinds
        .iter()
        .find_map(|k| options.iter().find(|o| o.kind.as_deref() == Some(*k)))
        .map_or_else(cancelled, |o| selected(&o.option_id))
}

/// A decision as the adapter takes it: from the board's answer, or its own (no board, a full-access mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    AllowAlways,
    Reject,
}

/// The option for a decision: `allow_once` (or `allow_always`), `reject_once` (or `reject_always`).
pub fn outcome_for(pending: &Pending, decision: Decision) -> Value {
    match decision {
        Decision::Reject => pick(&pending.options, &["reject_once", "reject_always"]),
        Decision::AllowAlways => pick(&pending.options, &["allow_always", "allow_once"]),
        Decision::Allow => pick(&pending.options, &["allow_once", "allow_always"]),
    }
}

/// The board's answer to a request: a `codex_response`'s `result` and `error`, each as given (null included).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Answer {
    pub result: Option<Value>,
    pub error: Option<Value>,
}

/// The board's answer as the agent's outcome; a refusal marks the call declined.
pub fn answer_permission(state: &mut AcpState, pending: &Pending, answer: &Answer) -> Value {
    if pending.question {
        let answers = answer
            .result
            .as_ref()
            .and_then(|r| r.get("answers"))
            .filter(|a| is_record(a))
            .and_then(|a| a.get(QUESTION_ID));
        let chosen = answers
            .filter(|a| is_record(a))
            .and_then(|a| a.get("answers"))
            .and_then(Value::as_array)
            .and_then(|l| l.iter().find_map(Value::as_str));
        let Some(chosen) = chosen else {
            return cancelled();
        };
        let option = pending
            .options
            .iter()
            .find(|o| o.option_id == chosen)
            .or_else(|| pending.options.iter().find(|o| label(o) == chosen));
        return option.map_or_else(cancelled, |o| selected(&o.option_id));
    }
    let decision = str_of(answer.result.as_ref(), "decision");
    let d = match decision {
        Some("accept") if answer.error.is_none() => Decision::Allow,
        Some("acceptForSession") if answer.error.is_none() => Decision::AllowAlways,
        _ => Decision::Reject,
    };
    if d == Decision::Reject {
        rejected(state, &pending.tool_call_id);
    }
    outcome_for(pending, d)
}

/// The call's permission was refused: it ends declined.
pub fn rejected(state: &mut AcpState, tool_call_id: &str) {
    if let Some(t) = state.tools.get_mut(tool_call_id) {
        t.rejected = true;
    }
}

/// The board's request `pending` no longer needs answering (the turn was cancelled).
pub fn resolved_line(state: &AcpState, pending: &Pending) -> Line {
    json!({"method": "serverRequest/resolved", "params": {"threadId": state.thread_id, "requestId": pending.id}})
}

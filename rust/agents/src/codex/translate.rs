//! A Codex run's output to thread events (apps/server/src/agents/codex/translate.ts; docs/plan/07-agents.md, The two
//! drivers; inventory 08, section 3.6): each app-server notification mapped straight onto the thread's items, shaped
//! as the board's Claude items are: tool calls with the board's names (Bash, ApplyPatch, `mcp__<server>__<tool>`,
//! WebSearch and WebFetch, Read, TodoWrite) and Codex's ids; a subagent (a child thread) as an Agent call,
//! `codex-agent-<thread id>`, which its items have as their parent; the agent's messages, reasoning and compactions as
//! items with Codex's ids; a turn's end as a `turn_result` item, `legacy:<write no>`. What a line tells the run is a
//! [`CodexEffect`] for the caller to apply.
//!
//! The state is the thread's tool calls (in full, as JSON in the order the TypeScript builds them, since a call's
//! subagent and metadata go out again in patches as they are), with their place, and the ids of its other items, so a
//! notification read again changes nothing more. [`translate`] takes it by reference and gives a new one: a caller
//! whose write failed keeps the one from before the line. What the board writes itself is taken in with [`observe`];
//! a restarted server rebuilds it with [`state_from_items`].

use std::collections::{HashMap, HashSet};

use huntaway_protocol::contracts::SubagentStatus;
use huntaway_protocol::thread::Item;
use huntaway_shared::approval_rules::BOARD_SERVER_NAMES;
use huntaway_threads::NewEvent;
use huntaway_threads::model::{ItemMeta, ItemMetas};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use super::items::{
    field, has, integer, own_thread, shown_at_start, str_field, subagent_id, tool_output, tool_use,
};
use super::lines::CodexLine;
use crate::claude::TranslateWarning;
use crate::claude::tools::{RESULT_MAX_BYTES, tool_fields, truncate};
use crate::json::{js_trim, same_json};

/// A tool call the thread has, as JSON, and its place in the thread.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub call: Map<String, Value>,
    pub pos: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CodexState {
    /// The thread's tool calls, by id.
    pub calls: HashMap<String, Placed>,
    /// The ids of its other items.
    pub others: HashSet<String>,
    /// The next item's place.
    pub next: i64,
}

/// What the caller knows of a line that the line does not say.
#[derive(Debug, Clone, PartialEq)]
pub struct LineContext {
    /// The task's Codex session: its main thread's id. Notifications from other threads are its subagents'.
    pub session: Option<String>,
    /// The run is a compaction (`/compact`).
    pub compact: bool,
    /// When the line was read: its items' `created_at`, and when a subagent ended.
    pub at: String,
    /// The board's write number for the line: a turn's end is `legacy:<write_no>`.
    pub write_no: i64,
    /// A stop was asked for: the turn it cuts short ends interrupted.
    pub stopping: bool,
    /// The run has seen a turn's end: a compaction's second report of its end is not another.
    pub saw_result: bool,
}

/// What a line tells the run, for the caller to apply.
#[derive(Debug, Clone, PartialEq)]
pub enum CodexEffect {
    /// A main thread started that isn't the task's session yet: the task's and the run's session.
    SessionStarted { session_id: String },
    /// The main thread's turn started: where a rewind takes the thread back to (`runs.agent_at`).
    TurnStarted { turn_id: String },
    /// The main thread's turn ended: `error` is the run's `result_error`, `interrupted` a stop cut it short,
    /// `usage_limit` refused for the usage limit.
    TurnEnded {
        error: Option<String>,
        interrupted: bool,
        usage_limit: bool,
    },
    /// The reply being written starts again.
    PreviewReset,
    /// Text streamed for the reply being written: never stored.
    PreviewText { text: String },
    /// The main thread started a tool call that isn't the board's `wait`, or a collab call: the run's wait ends.
    Working,
    /// A subagent (its Agent call `id`) ended: for the wait tool.
    SubagentEnded {
        id: String,
        status: SubagentStatus,
        summary: Option<String>,
    },
    /// A warning for the thread (`Threads.notice`, level `warning`).
    Notice {
        text: String,
        detail: Option<String>,
    },
    /// The account's rate limits (`account/rateLimits/updated`'s `rateLimits`).
    RateLimits { rate_limits: Value },
    /// The thread's token usage (`thread/tokenUsage/updated`'s params), for the context meter.
    TokenUsage { params: Value },
    /// The main conversation was compacted (`manual` for a `/compact`), for the context meter.
    Compacted { manual: bool },
    /// A tool call finished: it may have changed the task's documents.
    ToolDone,
    /// The model took in a message the run sent (its id).
    Echoed { uuid: String },
    /// A new thread wouldn't take the board's tools as dynamic tools.
    BoardToolsRefused,
}

fn status_text(s: SubagentStatus) -> &'static str {
    match s {
        SubagentStatus::Running => "running",
        SubagentStatus::Completed => "completed",
        SubagentStatus::Failed => "failed",
        SubagentStatus::Stopped => "stopped",
    }
}

impl CodexEffect {
    /// As the TypeScript's tagged object (`{_tag, …}`), for the golden tests.
    pub fn to_json(&self) -> Value {
        match self {
            CodexEffect::SessionStarted { session_id } => {
                json!({"_tag": "SessionStarted", "sessionId": session_id})
            }
            CodexEffect::TurnStarted { turn_id } => {
                json!({"_tag": "TurnStarted", "turnId": turn_id})
            }
            CodexEffect::TurnEnded {
                error,
                interrupted,
                usage_limit,
            } => {
                json!({"_tag": "TurnEnded", "error": error, "interrupted": interrupted, "usageLimit": usage_limit})
            }
            CodexEffect::PreviewReset => json!({"_tag": "PreviewReset"}),
            CodexEffect::PreviewText { text } => json!({"_tag": "PreviewText", "text": text}),
            CodexEffect::Working => json!({"_tag": "Working"}),
            CodexEffect::SubagentEnded {
                id,
                status,
                summary,
            } => {
                json!({"_tag": "SubagentEnded", "id": id, "status": status_text(*status), "summary": summary})
            }
            CodexEffect::Notice { text, detail } => {
                json!({"_tag": "Notice", "text": text, "detail": detail})
            }
            CodexEffect::RateLimits { rate_limits } => {
                json!({"_tag": "RateLimits", "rateLimits": rate_limits})
            }
            CodexEffect::TokenUsage { params } => json!({"_tag": "TokenUsage", "params": params}),
            CodexEffect::Compacted { manual } => {
                json!({"_tag": "Compacted", "trigger": if *manual { "manual" } else { "auto" }})
            }
            CodexEffect::ToolDone => json!({"_tag": "ToolDone"}),
            CodexEffect::Echoed { uuid } => json!({"_tag": "Echoed", "uuid": uuid}),
            CodexEffect::BoardToolsRefused => json!({"_tag": "BoardToolsRefused"}),
        }
    }
}

/// What one line made.
#[derive(Debug, Clone, PartialEq)]
pub struct Translated {
    pub state: CodexState,
    /// To append to the thread, in order.
    pub events: Vec<NewEvent>,
    /// The items whose meta the line set.
    pub metas: ItemMetas,
    pub effects: Vec<CodexEffect>,
    pub warnings: Vec<TranslateWarning>,
}

/// How long a subagent's description is, from its prompt.
const DESCRIPTION_MAX: usize = 200;

/// A string that isn't empty, as the translator reads one (`textOf`).
fn text_of(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}

// ---------- the state ----------

/// A call (as JSON) with `patch`'s fields set (a null one is left as it was, as the TypeScript's spread leaves it).
fn patched_call(call: &Map<String, Value>, patch: &IndexMap<String, Value>) -> Map<String, Value> {
    let mut next = call.clone();
    for (k, v) in patch {
        if k == "id" || k == "type" || v.is_null() {
            continue;
        }
        next.insert(k.clone(), v.clone());
    }
    next
}

fn item_json(item: &Item) -> Map<String, Value> {
    match serde_json::to_value(item) {
        Ok(Value::Object(o)) => o,
        _ => Map::new(),
    }
}

/// An item added (or replacing the one with its id), or a patch to a call.
fn apply(s: &mut CodexState, e: &NewEvent) {
    match e {
        NewEvent::ItemAdded { item } => {
            let id = item.id().to_owned();
            let was = s.calls.get(&id).map(|p| p.pos);
            let known = was.is_some() || s.others.contains(&id);
            let pos = was.unwrap_or(s.next);
            if !known {
                s.next += 1;
            }
            if matches!(item, Item::ToolCall(_)) {
                s.calls.insert(
                    id.clone(),
                    Placed {
                        call: item_json(item),
                        pos,
                    },
                );
                s.others.remove(&id);
            } else {
                s.calls.remove(&id);
                s.others.insert(id);
            }
        }
        NewEvent::ItemUpdated { item_id, patch } => {
            if let Some(was) = s.calls.get_mut(item_id) {
                was.call = patched_call(&was.call, patch);
            }
        }
        _ => {}
    }
}

/// The state after events written to the thread (the board's own, or a line's).
pub fn observe(state: &CodexState, events: &[NewEvent]) -> CodexState {
    let mut s = state.clone();
    for e in events {
        apply(&mut s, e);
    }
    s
}

/// The state that goes on from a thread's stored items, in order (a restarted server's).
pub fn state_from_items(items: &[Item]) -> CodexState {
    let mut s = CodexState::default();
    for item in items {
        apply(&mut s, &NewEvent::added(item.clone()));
    }
    s
}

/// The main conversation's tool calls that have no result yet, in thread order (a turn's end cancels them).
fn open_calls(s: &CodexState) -> Vec<String> {
    let mut open: Vec<&Placed> = s
        .calls
        .values()
        .filter(|p| {
            let c = &p.call;
            !c.contains_key("parent_id")
                && matches!(
                    c.get("status").and_then(Value::as_str),
                    Some("running" | "pending")
                )
                && c.get("kind").and_then(Value::as_str) != Some("subagent")
        })
        .collect();
    open.sort_by_key(|p| p.pos);
    open.iter()
        .filter_map(|p| p.call.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

// ---------- one line ----------

/// One line's working copy of the state and what it makes.
struct Out<'a> {
    s: CodexState,
    ctx: &'a LineContext,
    events: Vec<NewEvent>,
    metas: ItemMetas,
    effects: Vec<CodexEffect>,
}

impl Out<'_> {
    fn push(&mut self, e: NewEvent) {
        apply(&mut self.s, &e);
        self.events.push(e);
    }

    fn has(&self, id: &str) -> bool {
        self.s.calls.contains_key(id) || self.s.others.contains(id)
    }

    fn call(&self, id: &str) -> Option<&Map<String, Value>> {
        self.s.calls.get(id).map(|p| &p.call)
    }

    fn add(&mut self, item: Item) {
        self.push(NewEvent::added(item));
    }

    /// A call, as JSON, added.
    fn add_call_json(&mut self, call: Map<String, Value>) {
        match serde_json::from_value::<Item>(Value::Object(call)) {
            Ok(item) => self.add(item),
            Err(e) => tracing::warn!(
                module = "runs",
                "a Codex tool call didn't make an item: {e}"
            ),
        }
    }

    /// Sets the fields of `patch` that would change on call `id`, if the thread has it.
    fn update(&mut self, id: &str, patch: IndexMap<String, Value>) {
        let Some(it) = self.call(id) else { return };
        let changes: IndexMap<String, Value> = patch
            .into_iter()
            .filter(|(k, v)| {
                k != "id"
                    && k != "type"
                    && if v.is_null() {
                        it.contains_key(k)
                    } else {
                        !same_json(it.get(k).unwrap_or(&Value::Null), v)
                    }
            })
            .collect();
        if changes.is_empty() {
            return;
        }
        self.push(NewEvent::updated(id, changes));
    }
}

fn patch<const N: usize>(entries: [(&str, Value); N]) -> IndexMap<String, Value> {
    entries
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect()
}

/// Whether `name` is the board's `wait` tool (`mcp__huntaway__wait`, or under one of its older names).
fn is_wait_tool(name: &str) -> bool {
    if !name.starts_with("mcp__") || !name.ends_with("__wait") || name.len() < 11 {
        return false;
    }
    BOARD_SERVER_NAMES.contains(&&name[5..name.len() - 6])
}

/// The lines that may need the board's write number: those that may end a turn.
pub fn numbered(line: &CodexLine) -> bool {
    matches!(line, CodexLine::Notification { method, .. } if method == "turn/completed" || method == "thread/compacted")
}

/// What line `line` makes of the thread whose state is `state`, and the state after it.
pub fn translate(state: &CodexState, line: &CodexLine, ctx: &LineContext) -> Translated {
    let mut out = Out {
        s: state.clone(),
        ctx,
        events: vec![],
        metas: ItemMetas::new(),
        effects: vec![],
    };
    match line {
        CodexLine::Echo { uuid } => {
            if let Some(uuid) = uuid {
                out.effects.push(CodexEffect::Echoed { uuid: uuid.clone() });
            }
        }
        CodexLine::BoardTools { dynamic } => {
            if *dynamic == Some(false) {
                out.effects.push(CodexEffect::BoardToolsRefused);
            }
        }
        CodexLine::Notification {
            method,
            params,
            emitted_at_ms,
        } => notification(&mut out, method, params, *emitted_at_ms),
        // Requests are answered and resolutions settled by the line handler; the model is the token counts'.
        CodexLine::Request(_) | CodexLine::Resolved { .. } | CodexLine::Model { .. } => {}
    }
    Translated {
        state: out.s,
        events: out.events,
        metas: out.metas,
        effects: out.effects,
        warnings: vec![],
    }
}

/// A thread's `source.subAgent` (v2) or `source.subagent` (older).
fn sub_agent_of(src: &Value) -> &Value {
    if has(src, "subAgent") {
        field(src, "subAgent")
    } else {
        field(src, "subagent")
    }
}

fn notification(out: &mut Out<'_>, method: &str, p: &Value, emitted_at_ms: Option<f64>) {
    let session = out.ctx.session.clone();
    let own = own_thread(p, session.as_deref());
    // What comes before its items.
    match method {
        "thread/started" => {
            let thread = field(p, "thread");
            let id = str_field(thread, "id");
            let src = field(thread, "source");
            let sub = has(src, "subAgent") || has(src, "subagent");
            let sender = str_field(thread, "parentThreadId").or_else(|| {
                str_field(field(sub_agent_of(src), "thread_spawn"), "parent_thread_id")
            });
            if let Some(id) = id
                && sender.is_none()
                && !sub
                && session.as_deref() != Some(id)
            {
                out.effects.push(CodexEffect::SessionStarted {
                    session_id: id.to_owned(),
                });
            }
        }
        "turn/started" => {
            if own {
                if let Some(turn) = str_field(field(p, "turn"), "id") {
                    out.effects.push(CodexEffect::TurnStarted {
                        turn_id: turn.to_owned(),
                    });
                }
                out.effects.push(CodexEffect::PreviewReset);
            }
        }
        "item/agentMessage/delta" => {
            if own && let Some(t) = str_field(p, "delta") {
                out.effects
                    .push(CodexEffect::PreviewText { text: t.to_owned() });
            }
            return;
        }
        "item/started" => {
            let item = field(p, "item");
            let kind = str_field(item, "type").unwrap_or("");
            // A tool call of its own thread means it's working again.
            let tu = tool_use(item);
            if own
                && (kind == "collabAgentToolCall"
                    || tu.as_ref().is_some_and(|(name, _)| !is_wait_tool(name)))
            {
                out.effects.push(CodexEffect::Working);
            }
            if kind == "agentMessage" && own {
                out.effects.push(CodexEffect::PreviewReset);
            }
        }
        "item/completed" => {
            let kind = str_field(field(p, "item"), "type").unwrap_or("");
            if (kind == "agentMessage" || kind == "plan") && own {
                out.effects.push(CodexEffect::PreviewReset);
            }
        }
        "error" => {
            if field(p, "willRetry") == &Value::Bool(true) {
                let m = str_field(field(p, "error"), "message").unwrap_or("error");
                out.effects.push(CodexEffect::Notice {
                    text: format!("Codex: {m} (retrying)"),
                    detail: None,
                });
            }
            return;
        }
        "warning" => {
            if let Some(m) = str_field(p, "message") {
                out.effects.push(CodexEffect::Notice {
                    text: format!("Codex: {m}"),
                    detail: None,
                });
            }
            return;
        }
        "mcpServer/startupStatus/updated" => {
            if str_field(p, "status") == Some("failed") {
                out.effects.push(CodexEffect::Notice {
                    text: format!(
                        "MCP server {} failed to start",
                        str_field(p, "name").unwrap_or("?")
                    ),
                    detail: str_field(p, "error").map(str::to_owned),
                });
            }
            return;
        }
        "account/rateLimits/updated" => {
            out.effects.push(CodexEffect::RateLimits {
                rate_limits: field(p, "rateLimits").clone(),
            });
            return;
        }
        "thread/tokenUsage/updated" => {
            out.effects
                .push(CodexEffect::TokenUsage { params: p.clone() });
            return;
        }
        _ => {}
    }
    map(out, method, p, emitted_at_ms);
    // What comes after its items.
    if method == "item/completed" {
        let item = field(p, "item");
        let kind = str_field(item, "type").unwrap_or("");
        if kind == "contextCompaction" {
            if own {
                out.effects.push(CodexEffect::Compacted {
                    manual: out.ctx.compact,
                });
            }
        } else if !["agentMessage", "plan", "reasoning"].contains(&kind) && tool_use(item).is_some()
        {
            out.effects.push(CodexEffect::ToolDone);
        }
    } else if method == "turn/completed" && own {
        finish_turn(out, field(p, "turn"));
    } else if method == "thread/compacted" && own && out.ctx.compact {
        // `/compact` ends here when its turn isn't reported.
        finish_turn(out, &json!({ "status": "completed" }));
    }
}

/// What a subagent started with, as the notifications say it (each `None` where the TypeScript passes nothing).
#[derive(Default)]
struct Started<'a> {
    prompt: Option<&'a Value>,
    description: Option<&'a Value>,
    model: Option<&'a Value>,
    subagent_type: Option<&'a Value>,
}

/// The old `map`: the notification's events in the thread.
fn map(out: &mut Out<'_>, method: &str, p: &Value, emitted_at_ms: Option<f64>) {
    let session = out.ctx.session.clone();
    let own = own_thread(p, session.as_deref());
    let thread_id = str_field(p, "threadId");
    let parent = match thread_id {
        Some(t) if !own => Some(subagent_id(t)),
        _ => None,
    };
    match method {
        "thread/started" => {
            let thread = field(p, "thread");
            let Some(id) = str_field(thread, "id") else {
                return;
            };
            // v2 says subAgent; older notifications subagent.
            let src = field(thread, "source");
            let spawn = field(sub_agent_of(src), "thread_spawn");
            let sender = str_field(thread, "parentThreadId")
                .or_else(|| str_field(spawn, "parent_thread_id"));
            if let Some(sender) = sender {
                let role = str_field(thread, "agentRole")
                    .or_else(|| str_field(spawn, "agent_role"))
                    .map(|r| Value::String(r.to_owned()))
                    .unwrap_or(Value::Null);
                subagent_started(
                    out,
                    id,
                    Some(sender),
                    Started {
                        prompt: Some(field(thread, "preview")),
                        description: Some(field(thread, "agentNickname")),
                        subagent_type: Some(&role),
                        model: None,
                    },
                );
            }
        }
        "turn/started" => {
            if !own && let Some(t) = thread_id {
                subagent_status(out, t, SubagentStatus::Running, None);
            }
        }
        "item/started" => {
            let item = field(p, "item");
            let kind = str_field(item, "type").unwrap_or("");
            if !shown_at_start(kind)
                || (kind == "collabAgentToolCall" && str_field(item, "tool") == Some("spawnAgent"))
            {
                return;
            }
            if let (Some(id), Some((name, input))) = (str_field(item, "id"), tool_use(item))
                && !out.has(id)
            {
                add_call(out, id, &name, &input, parent.as_deref(), None);
            }
        }
        "item/completed" => completed(out, p, parent.as_deref()),
        "turn/plan/updated" => {
            // The turn's plan, one call a turn (and thread), as its latest update has it.
            let todos: Vec<Value> = field(p, "plan")
                .as_array()
                .map(|steps| {
                    steps
                        .iter()
                        .map(|s| {
                            let status = match str_field(s, "status") {
                                Some("inProgress") => "in_progress",
                                Some("completed") => "completed",
                                _ => "pending",
                            };
                            json!({ "content": field(s, "step"), "status": status })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let turn = match str_field(p, "turnId") {
                Some(t) => t.to_owned(),
                None => match emitted_at_ms {
                    Some(ms) if ms.fract() == 0.0 => crate::json::js_value(ms).to_string(),
                    _ => String::new(),
                },
            };
            let id = format!("plan-{}-{turn}", thread_id.unwrap_or(""));
            let input = json!({ "todos": todos });
            if out.has(&id) {
                let f = tool_fields("TodoWrite", Some(&input));
                let todos = serde_json::to_value(f.todos.unwrap_or_default()).unwrap_or(json!([]));
                out.update(&id, patch([("input", f.input), ("todos", todos)]));
            } else {
                let mut extra = Map::new();
                extra.insert("status".into(), "completed".into());
                extra.insert("result".into(), json!({ "content": "" }));
                add_call(
                    out,
                    &id,
                    "TodoWrite",
                    &input,
                    parent.as_deref(),
                    Some(extra),
                );
            }
        }
        "turn/completed" => {
            if !own {
                let Some(t) = thread_id else { return };
                let turn = field(p, "turn");
                let status = match str_field(turn, "status") {
                    Some("completed") => SubagentStatus::Completed,
                    Some("interrupted") => SubagentStatus::Stopped,
                    _ => SubagentStatus::Failed,
                };
                let summary = str_field(field(turn, "error"), "message").map(str::to_owned);
                subagent_status(out, t, status, summary.as_deref());
            } else {
                // Codex never completes a call its turn's interruption cut short: it ends with the turn.
                for id in open_calls(&out.s) {
                    out.update(&id, patch([("status", json!("cancelled"))]));
                }
            }
        }
        "thread/status/changed" => {
            if !own
                && str_field(field(p, "status"), "type") == Some("systemError")
                && let Some(t) = thread_id
            {
                subagent_status(out, t, SubagentStatus::Failed, None);
            }
        }
        "thread/closed" => {
            if !own && let Some(t) = thread_id {
                subagent_status(out, t, SubagentStatus::Stopped, None);
            }
        }
        _ => {}
    }
}

/// `toolFields(name, input)` as the TypeScript's object: its keys in its order.
fn fields_json(name: &str, input: &Value) -> Map<String, Value> {
    let f = tool_fields(name, Some(input));
    let mut o = Map::new();
    o.insert("name".into(), f.name.clone().into());
    o.insert("kind".into(), f.kind.as_str().into());
    o.insert("input".into(), f.input.clone());
    if let Some(s) = &f.server {
        o.insert("server".into(), s.clone().into());
    }
    let mut set = |k: &str, v: &Option<String>| {
        if let Some(v) = v {
            o.insert(k.into(), v.clone().into());
        }
    };
    use huntaway_protocol::contracts::ToolKind;
    match f.kind {
        ToolKind::Shell => set("command", &f.command),
        ToolKind::Read => set("path", &f.path),
        ToolKind::Search => {
            set("query", &f.query);
            set("path", &f.path);
        }
        ToolKind::Web => {
            set("url", &f.url);
            set("query", &f.query);
        }
        ToolKind::Subagent => set("title", &f.title),
        _ => {}
    }
    if let Some(c) = &f.changes {
        o.insert(
            "changes".into(),
            serde_json::to_value(c).unwrap_or(json!([])),
        );
    }
    if let Some(t) = &f.todos {
        o.insert("todos".into(), serde_json::to_value(t).unwrap_or(json!([])));
    }
    o
}

/// A tool call, `id`, of tool `name` with `input`, running unless `extra` says.
fn add_call(
    out: &mut Out<'_>,
    id: &str,
    name: &str,
    input: &Value,
    parent: Option<&str>,
    extra: Option<Map<String, Value>>,
) {
    let mut call = Map::new();
    call.insert("id".into(), id.into());
    call.insert("type".into(), "tool_call".into());
    call.extend(fields_json(name, input));
    call.insert("status".into(), "running".into());
    call.insert("created_at".into(), out.ctx.at.clone().into());
    if let Some(extra) = extra {
        call.extend(extra);
    }
    if let Some(p) = parent {
        call.insert("parent_id".into(), p.into());
    }
    out.add_call_json(call);
}

/// An item that's written once, when it's complete: added, or (read again) left as it is.
fn put(out: &mut Out<'_>, item: Value) {
    let id = item
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if out.has(&id) {
        return;
    }
    match serde_json::from_value::<Item>(item) {
        Ok(item) => out.add(item),
        Err(e) => tracing::warn!(module = "runs", "a Codex item didn't read: {e}"),
    }
}

fn completed(out: &mut Out<'_>, p: &Value, parent: Option<&str>) {
    let item = field(p, "item");
    let kind = str_field(item, "type").unwrap_or("");
    let id = str_field(item, "id").unwrap_or("").to_owned();
    subagent_item(out, p);
    let at = out.ctx.at.clone();
    let under = |mut it: Value| {
        if let Some(p) = parent {
            it["parent_id"] = p.into();
        }
        it
    };
    if kind == "agentMessage" || kind == "plan" {
        if let Some(text) = str_field(item, "text")
            && !js_trim(text).is_empty()
        {
            put(
                out,
                under(
                    json!({ "id": id, "type": "assistant_message", "text": text, "created_at": at }),
                ),
            );
        }
    } else if kind == "reasoning" {
        let parts = |k: &str| -> Vec<String> {
            field(item, k)
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut text = parts("summary");
        if text.is_empty() {
            text = parts("content");
        }
        let joined = text.join("\n\n");
        if !js_trim(&joined).is_empty() {
            put(
                out,
                under(json!({ "id": id, "type": "reasoning", "text": joined, "created_at": at })),
            );
        }
    } else if kind == "contextCompaction" {
        let trigger = if out.ctx.compact { "manual" } else { "auto" };
        put(
            out,
            under(json!({ "id": id, "type": "compaction", "trigger": trigger, "created_at": at })),
        );
    } else {
        let Some((name, input)) = tool_use(item) else {
            return;
        };
        if !out.has(&id) {
            add_call(out, &id, &name, &input, parent, None);
        }
        let (text, is_error) = tool_output(item);
        let content = truncate(&text, RESULT_MAX_BYTES);
        let mut result = Map::new();
        result.insert("content".into(), content.clone().into());
        if content != text {
            result.insert("truncated".into(), true.into());
        }
        if kind == "commandExecution"
            && let Some(code) = integer(field(item, "exitCode"))
        {
            result.insert("exit_code".into(), code.into());
        }
        let status = if str_field(item, "status") == Some("declined") {
            "denied"
        } else if is_error {
            "failed"
        } else {
            "completed"
        };
        out.update(
            &id,
            patch([("status", json!(status)), ("result", Value::Object(result))]),
        );
    }
}

/// A subagent (child thread `thread`, spawned by thread `sender`) has started, with what's known of it: its Agent
/// call, the first time, and its details, which can come later than the call.
fn subagent_started(out: &mut Out<'_>, thread: &str, sender: Option<&str>, meta: Started<'_>) {
    let session = out.ctx.session.clone();
    if session.as_deref() == Some(thread) {
        return;
    }
    let id = subagent_id(thread);
    let parent = sender
        .filter(|s| session.as_deref() != Some(*s))
        .map(subagent_id);
    let prompt = meta.prompt.and_then(Value::as_str).unwrap_or("").to_owned();
    let description = truncate(
        if prompt.is_empty() {
            meta.description.and_then(Value::as_str).unwrap_or("")
        } else {
            &prompt
        },
        DESCRIPTION_MAX,
    );
    let had = out.call(&id).cloned();
    if had.is_none() && out.has(&id) {
        return;
    }
    let fresh = had.is_none();
    let it = had.unwrap_or_else(|| {
        let input = json!({
            "description": description,
            "prompt": prompt,
            "model": meta.model.cloned().unwrap_or(Value::Null),
            "subagent_type": meta.subagent_type.cloned().unwrap_or(Value::Null),
            "run_in_background": true,
        });
        let mut c = Map::new();
        c.insert("id".into(), id.clone().into());
        c.insert("type".into(), "tool_call".into());
        c.extend(fields_json("Agent", &input));
        c.insert("status".into(), "running".into());
        c.insert("created_at".into(), out.ctx.at.clone().into());
        if let Some(p) = &parent {
            c.insert("parent_id".into(), p.clone().into());
        }
        c
    });
    let had_sub = it.get("subagent").and_then(Value::as_object);
    let mut s: Map<String, Value> = had_sub.cloned().unwrap_or_else(|| {
        let mut m = Map::new();
        m.insert("status".into(), "running".into());
        m
    });
    let status = had_sub
        .and_then(|h| h.get("status").cloned())
        .unwrap_or_else(|| "running".into());
    s.insert("status".into(), status);
    s.insert("background".into(), true.into());
    if let Some(t) = meta.subagent_type.and_then(text_of) {
        s.insert("agent_type".into(), t.into());
    }
    let model = meta
        .model
        .and_then(text_of)
        .or_else(|| it.get("input").and_then(|i| text_of(field(i, "model"))))
        .map(str::to_owned);
    if let Some(m) = model {
        s.insert("model".into(), m.into());
    }
    // What the board shows as its description and prompt, as the latest says them.
    let mut said: Map<String, Value> = it
        .get("metadata")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if !description.is_empty() {
        said.insert("description".into(), description.clone().into());
    }
    if !prompt.is_empty() {
        said.insert("prompt".into(), prompt.clone().into());
    }
    let mut p = IndexMap::new();
    p.insert("subagent".to_owned(), Value::Object(s));
    if !said.is_empty() {
        p.insert("metadata".to_owned(), Value::Object(said));
    }
    if it.get("status").and_then(Value::as_str) == Some("running") && !it.contains_key("result") {
        p.insert("status".to_owned(), "completed".into());
    }
    if fresh {
        out.add_call_json(patched_call(&it, &p));
        // Codex's id for it, as the messages path's task_started gave it.
        out.metas.insert(
            id,
            ItemMeta {
                subagent_task: Some(thread.to_owned()),
                ..ItemMeta::default()
            },
        );
    } else {
        out.update(&id, p);
    }
}

/// Child thread `thread`'s subagent is running again, or has ended (`status`, with its report or error, `summary`).
fn subagent_status(out: &mut Out<'_>, thread: &str, status: SubagentStatus, summary: Option<&str>) {
    let id = subagent_id(thread);
    let Some(it) = out.call(&id).cloned() else {
        return;
    };
    if status != SubagentStatus::Running {
        out.effects.push(CodexEffect::SubagentEnded {
            id: id.clone(),
            status,
            summary: summary.map(|s| truncate(s, RESULT_MAX_BYTES)),
        });
    }
    let Some(s) = it.get("subagent").and_then(Value::as_object) else {
        return;
    };
    let mut next = s.clone();
    if status == SubagentStatus::Running {
        next.insert("status".into(), "running".into());
        next.shift_remove("summary");
        next.shift_remove("ended_at");
    } else {
        if s.get("status").and_then(Value::as_str) == Some("running") {
            next.insert("status".into(), status_text(status).into());
            if next.get("ended_at").is_none_or(Value::is_null) {
                next.insert("ended_at".into(), out.ctx.at.clone().into());
            }
        }
        if s.get("background") == Some(&Value::Bool(true))
            && let Some(summary) = summary.filter(|s| !s.is_empty())
        {
            next.insert("summary".into(), truncate(summary, RESULT_MAX_BYTES).into());
        }
    }
    out.update(&id, patch([("subagent", Value::Object(next))]));
}

/// Codex's collab agent states, as subagents' statuses.
fn state_status(s: &str) -> Option<SubagentStatus> {
    Some(match s {
        "pendingInit" | "running" => SubagentStatus::Running,
        "completed" => SubagentStatus::Completed,
        "errored" | "notFound" => SubagentStatus::Failed,
        "shutdown" | "interrupted" => SubagentStatus::Stopped,
        _ => return None,
    })
}

/// Codex's collab tool calls and its hosted subAgentActivity items say how its children are getting on: each child
/// is one Agent call.
fn subagent_item(out: &mut Out<'_>, p: &Value) {
    let session = out.ctx.session.clone();
    let item = field(p, "item");
    let sender = str_field(item, "senderThreadId").or_else(|| str_field(p, "threadId"));
    let kind = str_field(item, "type");
    if kind == Some("subAgentActivity") {
        let Some(thread) = str_field(item, "agentThreadId") else {
            return;
        };
        if session.as_deref() == Some(thread) {
            return;
        }
        let k = str_field(item, "kind");
        if k == Some("started") {
            subagent_started(
                out,
                thread,
                sender,
                Started {
                    model: Some(field(item, "model")),
                    description: Some(field(item, "agentPath")),
                    ..Started::default()
                },
            );
        }
        let status = match k {
            Some("started") => Some(SubagentStatus::Running),
            Some("completed") => Some(SubagentStatus::Completed),
            Some("interrupted") => Some(SubagentStatus::Stopped),
            _ => None,
        };
        if let Some(status) = status {
            subagent_status(out, thread, status, None);
        }
        return;
    }
    if kind != Some("collabAgentToolCall") {
        return;
    }
    let tool = str_field(item, "tool").unwrap_or("");
    let receivers: Vec<&str> = field(item, "receiverThreadIds")
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter(|t| session.as_deref() != Some(*t))
                .collect()
        })
        .unwrap_or_default();
    let failed = str_field(item, "status") == Some("failed");
    for thread in receivers {
        if tool == "spawnAgent" && !failed {
            subagent_started(
                out,
                thread,
                sender,
                Started {
                    prompt: Some(field(item, "prompt")),
                    model: Some(field(item, "model")),
                    ..Started::default()
                },
            );
        }
        if !failed {
            let status = match tool {
                "resumeAgent" | "sendInput" | "followupTask" => Some(SubagentStatus::Running),
                "closeAgent" | "interruptAgent" => Some(SubagentStatus::Stopped),
                _ => None,
            };
            if let Some(status) = status {
                subagent_status(out, thread, status, None);
            }
        }
    }
    let Some(states) = field(item, "agentsStates").as_object() else {
        return;
    };
    let mut threads: Vec<&String> = states.keys().collect();
    threads.sort();
    for thread in threads {
        if session.as_deref() == Some(thread.as_str()) {
            continue;
        }
        let st = &states[thread];
        if let Some(status) = state_status(str_field(st, "status").unwrap_or("")) {
            subagent_status(out, thread, status, str_field(st, "message"));
        }
    }
}

/// The main thread's turn ended: the run's result, and the turn's `turn_result` item, as a Claude result line saying the
/// same would make. A compaction may report its end twice: the second is ignored.
fn finish_turn(out: &mut Out<'_>, turn: &Value) {
    let ctx = out.ctx;
    if ctx.compact && ctx.saw_result {
        return;
    }
    let status = str_field(turn, "status").unwrap_or("completed");
    let error: Option<String> = match status {
        "completed" => None,
        "interrupted" => Some("The turn was interrupted".into()),
        other => Some(
            str_field(field(turn, "error"), "message")
                .map(str::to_owned)
                .unwrap_or_else(|| format!("the turn ended as {other}")),
        ),
    };
    let usage_limit =
        str_field(field(turn, "error"), "codexErrorInfo") == Some("usageLimitExceeded");
    let interrupted = ctx.stopping && error.is_some();
    out.effects.push(CodexEffect::TurnEnded {
        error: error.clone(),
        interrupted,
        usage_limit,
    });
    let ok = error.is_none();
    let subtype = if ok {
        "success"
    } else {
        "error_during_execution"
    };
    let text = error.clone().filter(|e| !e.is_empty());
    let duration = integer(field(turn, "durationMs")).filter(|d| *d >= 0);
    let id = format!("legacy:{}", ctx.write_no);
    let mut item = Map::new();
    item.insert("id".into(), id.clone().into());
    item.insert("type".into(), "turn_result".into());
    item.insert("ok".into(), ok.into());
    item.insert("created_at".into(), ctx.at.clone().into());
    if interrupted {
        item.insert("interrupted".into(), true.into());
    }
    // An interrupted turn's result says nothing more than that.
    if !ok && (text.is_some() || !interrupted) {
        item.insert(
            "error".into(),
            text.clone().unwrap_or_else(|| subtype.to_owned()).into(),
        );
    }
    if let Some(d) = duration {
        item.insert("duration_ms".into(), d.into());
    }
    item.insert(
        "metadata".into(),
        json!({ "subtype": subtype, "num_turns": if ctx.compact { 0 } else { 1 }, "total_cost_usd": 0 }),
    );
    match serde_json::from_value::<Item>(Value::Object(item)) {
        Ok(item) => out.add(item),
        Err(e) => tracing::warn!(module = "runs", "a Codex turn's result didn't read: {e}"),
    }
    let meta = ItemMeta {
        result_text: text,
        compact: ctx.compact.then_some(true),
        ..ItemMeta::default()
    };
    if !meta.is_empty() {
        out.metas.insert(id, meta);
    }
}

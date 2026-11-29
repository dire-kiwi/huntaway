//! Claude Code's lines to thread events (apps/server/src/agents/claude/translate.ts; docs/plan/07-agents.md, The two
//! drivers; inventory 08, section 3.5). [`translate`] is a pure function of the state and one decoded line. Besides the
//! thread's events and the metas of the items they make, it says what the line tells the run ([`LineEffect`]s), for
//! the caller to apply. What the board writes itself is not the translator's: [`observe`] takes it in, and
//! `request_for_prompt` makes a prompt's request.
//!
//! Ids are stable: tool calls keep Claude's ids (but for a second call with one id, `legacy:<n>:<block>`), and the
//! other items are `legacy:<n>` or `legacy:<n>:<block>`, where `n` is the board's write number for the line, and
//! `legacy:<n>:result` for a turn's result text that no message said.

use huntaway_protocol::domain::thread_permission::model_name;
use huntaway_protocol::thread::{
    AssistantMessage, Compaction, CompactionTrigger, Item, Notice, NoticeLevel, Reasoning,
    ThreadRequest, ToolCall, ToolKind, ToolResult, ToolStatus, TurnResult,
};
use huntaway_threads::NewEvent;
use huntaway_threads::model::{ItemMeta, ItemMetas};
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Map, Value};

use super::lines::{
    AssistantBlock, AssistantLine, ClaudeLine, CompactBoundaryLine, CompactMetadata,
    ModelFallbackLine, NotificationLine, ResultLine, StreamEventLine, TaskLine, ToolResultBlock,
    ToolUseBlock, UserBlock, UserContent, UserLine,
};
use super::state::{Call, Draft, EarlyResult, Job, TranslateWarning, same_session};
use super::subagents::{
    agent_result_meta, status as subagent_status, subagent_result, subagent_resumed,
    subagent_started, subagent_task,
};
use super::tools::{is_truncated, result_text, tool_fields};
use crate::json::{
    field, flat, js_trim, js_value, json_text, same_json, same_map, str_field, uint,
};

pub use super::state::{TranslatorState, observe, state_from_items};

/// What the caller knows of a line that the line does not say.
#[derive(Debug, Clone, PartialEq)]
pub struct LineContext {
    /// The board's write number for the line: the items it makes that have no agent's id are `legacy:<write_no>…`.
    pub write_no: i64,
    /// When it was read: its items' `created_at`, and when a subagent ended.
    pub at: String,
    /// For a `result` line: what the run knows of the turn it ends. Without it: no cost, not stopped, not a compaction.
    pub turn: Option<TurnFacts>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TurnFacts {
    /// What the turn added to the session's cost.
    pub cost: f64,
    /// A stop was asked for and this is the turn it cut short.
    pub stopping: bool,
    /// The run is a compaction's (`kind: "compact"`).
    pub compact: bool,
}

/// Where a turn was seen to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnFrom {
    Init,
    MessageStart,
    Assistant,
}

/// Why the session moved to another model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackReason {
    Refusal,
    Error,
}

/// What a line tells the run, for the caller to apply. Serializes as the TypeScript's (`{"_tag": …}`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "_tag")]
pub enum LineEffect {
    /// `system/init`: the session the run is in, and whether it works in Code Mode (HE-107).
    SessionStarted {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "codeMode")]
        code_mode: bool,
    },
    /// A turn is going.
    TurnStarted { from: TurnFrom },
    /// `result`: the turn ended.
    TurnEnded {
        error: Option<String>,
        interrupted: bool,
        #[serde(rename = "usageLimit")]
        usage_limit: bool,
    },
    /// The reply being written starts again: a new message or content block.
    PreviewReset,
    /// Text streamed for the reply being written: never stored.
    PreviewText { text: String },
    /// Claude Code took in a message the run sent (`isReplay`).
    Echoed {
        uuid: Option<String>,
        #[serde(rename = "taskNotification")]
        task_notification: Option<String>,
    },
    /// The main conversation's latest message, where a rewind can resume it (`runs.agent_at`).
    AgentAt { uuid: String },
    /// How much of a usage window is left.
    RateLimit { info: Value },
    /// The conversation was compacted, for the context meter.
    Compacted { metadata: Option<CompactMetadata> },
    /// Claude Code moved the session to another model (HE-59).
    ModelFallback {
        from: String,
        to: String,
        reason: FallbackReason,
    },
    /// The main conversation's assistant spoke, from model `model`.
    ModelAnswered { model: String },
}

/// What one line made.
#[derive(Debug, Clone, PartialEq)]
pub struct Translated {
    pub state: TranslatorState,
    /// To append to the thread, in order.
    pub events: Vec<NewEvent>,
    /// The items whose meta the line set, with all of their meta now.
    pub metas: ItemMetas,
    pub effects: Vec<LineEffect>,
    pub warnings: Vec<TranslateWarning>,
}

/// Claude Code's tool that runs a Code Mode script: an `init` that lists it is a Code Mode session's (HE-107).
pub const REPL_TOOL: &str = "REPL";

/// How Claude Code's result for a call that was stopped starts (a denied call's is the denial's message).
const REJECTED: &str = "The user doesn't want to proceed with this tool use.";
const INTERRUPTED: &str = "[Request interrupted";

/// One step's builder: the draft state and what the line makes.
struct Step<'a> {
    d: Draft,
    effects: Vec<LineEffect>,
    ctx: &'a LineContext,
}

impl Step<'_> {
    fn id(&self) -> String {
        format!("legacy:{}", self.ctx.write_no)
    }

    fn id_of(&self, suffix: impl std::fmt::Display) -> String {
        format!("legacy:{}:{suffix}", self.ctx.write_no)
    }

    fn at(&self) -> Option<String> {
        Some(self.ctx.at.clone())
    }
}

/// A nullable optional string as `str` reads it: a string that isn't empty.
fn text_of(v: &Option<Option<String>>) -> Option<&str> {
    flat(v).map(String::as_str).filter(|s| !s.is_empty())
}

fn nonempty(v: &Option<String>) -> Option<&str> {
    v.as_deref().filter(|s| !s.is_empty())
}

/// What line `line` makes of the thread whose state is `state`, and the state after it.
pub fn translate(state: &TranslatorState, line: &ClaudeLine, ctx: &LineContext) -> Translated {
    let mut step = Step {
        d: Draft::new(state),
        effects: vec![],
        ctx,
    };
    match line {
        ClaudeLine::Init(l) => {
            if let Some(session) = nonempty(&l.session_id) {
                let code_mode = matches!(&l.tools, Some(Value::Array(t)) if t.iter().any(|x| x.as_str() == Some(REPL_TOOL)));
                step.effects.push(LineEffect::SessionStarted {
                    session_id: session.into(),
                    code_mode,
                });
            }
            step.effects.push(LineEffect::TurnStarted {
                from: TurnFrom::Init,
            });
        }
        ClaudeLine::CompactBoundary(l) => compact_boundary(&mut step, l),
        ClaudeLine::ModelFallback(l) => model_fallback(&mut step, l),
        ClaudeLine::Notification(l) => notification(&mut step, l),
        ClaudeLine::Task(l) => job(&mut step, l),
        ClaudeLine::BackgroundTasks(_) => {}
        ClaudeLine::StreamEvent(l) => stream_event(&mut step, l),
        ClaudeLine::Assistant(l) => assistant(&mut step, l),
        ClaudeLine::User(l) => user(&mut step, l),
        ClaudeLine::Result(l) => result(&mut step, l),
        ClaudeLine::RateLimit(l) => {
            if let Some(info) = &l.rate_limit_info {
                step.effects
                    .push(LineEffect::RateLimit { info: info.clone() });
            }
        }
        ClaudeLine::ControlRequest(_)
        | ClaudeLine::ControlCancel(_)
        | ClaudeLine::ControlResponse(_) => {}
    }
    Translated {
        state: step.d.s,
        events: step.d.events,
        metas: step.d.metas,
        effects: step.effects,
        warnings: step.d.warnings,
    }
}

fn notice(id: String, level: NoticeLevel, text: String, at: Option<String>) -> Notice {
    Notice {
        id,
        parent_id: None,
        created_at: at,
        metadata: None,
        r#type: Default::default(),
        level,
        text,
        code: None,
        detail: None,
    }
}

/// Claude Code moved to another model (HE-59): a warning in the thread, and for the session's own model a
/// `ModelFallback` for the task to show.
fn model_fallback(step: &mut Step, line: &ModelFallbackLine) {
    let (from, to) = (
        model_name(&line.original_model),
        model_name(&line.fallback_model),
    );
    let refusal = line.subtype == "model_refusal_fallback";
    let local = refusal && flat(&line.scope).map(String::as_str) == Some("local");
    let text = if !refusal {
        format!("{from} failed, so {to} answers this turn.")
    } else if local {
        format!("{from}'s safeguards stopped a subagent's answer, so {to} answered it.")
    } else {
        format!("{from}'s safeguards flagged this session, so {to} answers it from here.")
    };
    let content = flat(&line.content).cloned().unwrap_or_default();
    let mut n = notice(step.id(), NoticeLevel::Warning, text, step.at());
    if !content.is_empty() {
        n.detail = Some(content);
    }
    step.d.add(Item::Notice(n));
    if !local {
        step.effects.push(LineEffect::ModelFallback {
            from: line.original_model.clone(),
            to: line.fallback_model.clone(),
            reason: if refusal {
                FallbackReason::Refusal
            } else {
                FallbackReason::Error
            },
        });
    }
}

/// Claude Code's notice about Code Mode (HE-107); its other notifications aren't shown.
fn notification(step: &mut Step, line: &NotificationLine) {
    let text = flat(&line.text).cloned().unwrap_or_default();
    if !flat(&line.key).is_some_and(|k| k.starts_with("code-mode")) || text.is_empty() {
        return;
    }
    let level = match flat(&line.color).map(String::as_str) {
        Some("error") => NoticeLevel::Error,
        Some("warning") => NoticeLevel::Warning,
        _ => NoticeLevel::Info,
    };
    let n = notice(step.id(), level, text, step.at());
    step.d.add(Item::Notice(n));
}

// ---------- what a line tells the run ----------

/// The run's `result_error` for a turn's result: its text, its errors, or what it ended with; None if it went well.
pub fn result_error(line: &ResultLine) -> Option<String> {
    let subtype = flat(&line.subtype);
    if flat(&line.is_error) != Some(&true) && subtype.is_none_or(|s| s == "success") {
        return None;
    }
    if let Some(r) = flat(&line.result) {
        return Some(r.clone());
    }
    if let Some(Value::Array(errors)) = &line.errors {
        return Some(
            errors
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    let named = subtype.map_or(Value::Null, |s| Value::String(s.clone()));
    Some(format!("run ended with {}", json_text(&named)))
}

/// A result's cost as `RunRepo.add_cost` takes it.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnCost {
    /// The session's running total.
    pub total: f64,
    pub session: Option<String>,
    /// A model counted it (`modelUsage` names one).
    pub counted: bool,
}

/// A result's cost: the session's running total, its session, and whether a model counted it.
pub fn turn_cost(line: &ResultLine) -> Option<TurnCost> {
    let total = *flat(&line.total_cost_usd)?;
    Some(TurnCost {
        total,
        session: line.session_id.clone(),
        counted: matches!(&line.model_usage, Some(Value::Object(o)) if !o.is_empty()),
    })
}

fn origin_kind(origin: &Option<Value>) -> Option<&Value> {
    origin.as_ref().and_then(|o| field(o, "kind"))
}

/// What the run knows that tells a result of its own from another's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunFacts {
    pub saw_result: bool,
    /// It waits for Claude Code to take its prompt in.
    pub awaiting: bool,
}

/// Whether a result ends no turn of the run's (the follower skips it): a leftover background task's notification
/// dealt with before the run's first result (HA-404), or, while the run waits for Claude Code to take its prompt in, a
/// turn it took on its own or on other messages (HA-405).
pub fn is_foreign_result(line: &ResultLine, run: RunFacts) -> bool {
    let notification =
        origin_kind(&line.origin).and_then(Value::as_str) == Some("task-notification");
    if notification && flat(&line.num_turns) == Some(&0.0) && !run.saw_result {
        return true;
    }
    if !run.awaiting {
        return false;
    }
    if line.origin.as_ref().is_some_and(|o| !o.is_null()) {
        return true;
    }
    flat(&line.user_message_uuids).is_some_and(|u| !u.is_empty())
}

/// The background task whose outcome an echoed user message gives the agent: Claude Code's `<task-notification>`.
fn task_notification(line: &UserLine) -> Option<String> {
    if origin_kind(&line.origin).and_then(Value::as_str) != Some("task-notification")
        || flat(&line.parent_tool_use_id).is_some()
    {
        return None;
    }
    let text = match &line.message.content {
        UserContent::Text(t) => t.clone(),
        UserContent::Blocks(b) => b
            .iter()
            .map(|b| match b {
                UserBlock::Text { text } => text.as_str(),
                _ => "",
            })
            .collect(),
    };
    static TASK_ID: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new("<task-id>([^<]+)</task-id>").expect("a regex")
    });
    let id = TASK_ID.captures(&text)?.get(1)?.as_str();
    Some(js_trim(id).to_owned())
}

/// A turn refused for the usage limit says when the limit resets.
fn usage_limit_info(step: &mut Step, api_error: &Option<Value>, params: &Option<Value>) {
    let info = params.as_ref().and_then(|p| field(p, "rate_limit_info"));
    if api_error.as_ref().and_then(Value::as_str) == Some("usage_limit_reached")
        && let Some(info @ Value::Object(_)) = info
    {
        let mut wrapped = Map::new();
        wrapped.insert("rate_limit_info".into(), info.clone());
        step.effects.push(LineEffect::RateLimit {
            info: Value::Object(wrapped),
        });
    }
}

fn stream_event(step: &mut Step, line: &StreamEventLine) {
    // Only the main conversation streams a preview.
    if flat(&line.parent_tool_use_id).is_some() {
        return;
    }
    let event = &line.event;
    match event.r#type.as_str() {
        "message_start" => {
            step.effects.push(LineEffect::TurnStarted {
                from: TurnFrom::MessageStart,
            });
            step.effects.push(LineEffect::PreviewReset);
        }
        "content_block_start" => step.effects.push(LineEffect::PreviewReset),
        "content_block_delta" => {
            if let Some(d) = &event.delta
                && d.r#type.as_deref() == Some("text_delta")
                && let Some(text) = &d.text
            {
                step.effects
                    .push(LineEffect::PreviewText { text: text.clone() });
            }
        }
        _ => {}
    }
}

// ---------- parents ----------

/// The item of the subagent call that `parent` (a tool_use id) names, for an item's `parent_id`, made in `session`.
/// `Some(None)` for the main conversation; None (with a warning) if there's no telling which call it is.
fn parent_for(
    step: &mut Step,
    parent: Option<&str>,
    session: Option<&str>,
) -> Option<Option<String>> {
    let Some(parent) = parent else {
        return Some(None);
    };
    let all = step.d.calls_with(parent);
    if all.is_empty() {
        return Some(Some(parent.to_owned()));
    }
    let found: Vec<&Call> = all
        .iter()
        .filter(|c| same_session(c.session.as_deref(), session))
        .collect();
    if found.len() != 1 {
        step.d.warn(
            "ambiguous_parent",
            format!(
                "its parent call {parent} could be any of {} calls with the id",
                found.len()
            ),
        );
        return None;
    }
    let c = found[0];
    if c.kind != ToolKind::Subagent {
        step.d.warn(
            "parent_not_subagent",
            format!(
                "its parent {parent} is a {} call, not a subagent's",
                c.kind.as_str()
            ),
        );
    }
    Some(Some(c.item.clone()))
}

// ---------- the lines ----------

fn compact_boundary(step: &mut Step, line: &CompactBoundaryLine) {
    let meta = flat(&line.compact_metadata).cloned();
    step.effects.push(LineEffect::Compacted {
        metadata: meta.clone(),
    });
    // A subagent's own conversation compacted.
    let Some(parent) = parent_for(
        step,
        text_of(&line.parent_tool_use_id),
        nonempty(&line.session_id),
    ) else {
        return;
    };
    let trigger = meta
        .as_ref()
        .and_then(|m| match flat(&m.trigger).map(String::as_str) {
            Some("auto") => Some(CompactionTrigger::Auto),
            Some("manual") => Some(CompactionTrigger::Manual),
            _ => None,
        });
    let number =
        |v: Option<&Option<Option<f64>>>| uint(v.and_then(flat).map(|n| js_value(*n)).as_ref());
    let before = number(meta.as_ref().map(|m| &m.pre_tokens));
    let after = number(meta.as_ref().map(|m| &m.post_tokens));
    let item = Compaction {
        id: step.id(),
        parent_id: parent,
        created_at: step.at(),
        metadata: after.map(|a| IndexMap::from([("post_tokens".to_owned(), js_value(a))])),
        r#type: Default::default(),
        trigger,
        summary: None,
        tokens_before: before,
    };
    step.d.add(Item::Compaction(item));
}

fn assistant(step: &mut Step, line: &AssistantLine) {
    usage_limit_info(step, &line.api_error, &line.api_error_params);
    let parent_raw = text_of(&line.parent_tool_use_id).map(str::to_owned);
    if parent_raw.is_none() {
        step.effects.push(LineEffect::TurnStarted {
            from: TurnFrom::Assistant,
        });
    }
    // Synthetic messages (an error, a stop) are `<synthetic>`'s, no model's.
    if parent_raw.is_none()
        && let Some(model) = nonempty(&line.message.model)
        && !model.starts_with('<')
    {
        step.effects.push(LineEffect::ModelAnswered {
            model: model.into(),
        });
    }
    // Thinking blocks with no text were never kept, and the blocks' indexes (in ids) are of those left.
    let blocks: Vec<&AssistantBlock> = line
        .message
        .content
        .iter()
        .filter(|b| match b {
            AssistantBlock::Thinking { thinking } => !thinking.is_empty(),
            AssistantBlock::Other { r#type } => r#type != "thinking",
            _ => true,
        })
        .collect();
    if blocks.is_empty() {
        return;
    }
    if let Some(uuid) = &line.uuid
        && parent_raw.is_none()
    {
        step.effects
            .push(LineEffect::AgentAt { uuid: uuid.clone() });
    }
    let session = nonempty(&line.session_id).map(str::to_owned);
    if let Some(s) = &session {
        step.d.s.session = Some(s.clone());
    }
    let Some(parent) = parent_for(step, parent_raw.as_deref(), session.as_deref()) else {
        return;
    };
    // An API error (a usage limit, say) Claude Code shows as the assistant's text.
    if flat(&line.is_api_error_message) == Some(&true) {
        let text: Vec<&str> = blocks
            .iter()
            .filter_map(|b| match b {
                AssistantBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        let code = [&line.api_error, &line.error]
            .into_iter()
            .find_map(|v| v.as_ref().and_then(Value::as_str).filter(|s| !s.is_empty()))
            .unwrap_or("api_error");
        let mut n = notice(step.id(), NoticeLevel::Error, text.join("\n"), step.at());
        n.code = Some(code.into());
        n.parent_id = parent;
        step.d.add(Item::Notice(n));
        return;
    }
    let mut texts: Vec<String> = vec![];
    for (i, block) in blocks.iter().enumerate() {
        match block {
            AssistantBlock::Text { text } => {
                if js_trim(text).is_empty() {
                    continue;
                }
                step.d.add(Item::AssistantMessage(AssistantMessage {
                    id: step.id_of(i),
                    parent_id: parent.clone(),
                    created_at: step.at(),
                    metadata: None,
                    r#type: Default::default(),
                    text: text.clone(),
                }));
                texts.push(text.clone());
            }
            AssistantBlock::Thinking { thinking } => {
                if js_trim(thinking).is_empty() {
                    continue;
                }
                step.d.add(Item::Reasoning(Reasoning {
                    id: step.id_of(i),
                    parent_id: parent.clone(),
                    created_at: step.at(),
                    metadata: None,
                    r#type: Default::default(),
                    text: thinking.clone(),
                }));
            }
            AssistantBlock::ToolUse(b) => tool_use(step, line, i, b, parent.clone()),
            AssistantBlock::Other { r#type } => {
                if r#type != "redacted_thinking" {
                    step.d.warn(
                        "unknown_block",
                        format!(
                            "an assistant block of type {}",
                            json_text(&Value::String(r#type.clone()))
                        ),
                    );
                }
            }
        }
    }
    if parent.is_none() && !texts.is_empty() {
        step.d.s.last_text = Some(texts.join("\n"));
    }
}

fn tool_use(
    step: &mut Step,
    line: &AssistantLine,
    i: usize,
    block: &ToolUseBlock,
    parent: Option<String>,
) {
    let call_id = block.id.clone();
    // A call keeps its id as its item's, but for the first: one with an id an earlier call has is
    // `legacy:<n>:<block>`.
    let id = if !call_id.is_empty() && step.d.call(&call_id).is_none() {
        call_id.clone()
    } else {
        step.id_of(i)
    };
    if id != call_id {
        step.d.warn(
            "duplicate_call",
            format!(
                "tool call {} is there twice; this one is {id}",
                json_text(&Value::String(call_id.clone()))
            ),
        );
    }
    let fields = tool_fields(&block.name, Some(&block.input));
    let item = ToolCall {
        id: id.clone(),
        parent_id: parent.clone(),
        created_at: step.at(),
        metadata: None,
        r#type: Default::default(),
        name: fields.name.clone(),
        kind: fields.kind,
        input: fields.input.clone(),
        status: ToolStatus::Running,
        result: None,
        title: fields.title.clone(),
        command: fields.command.clone(),
        path: fields.path.clone(),
        changes: fields.changes.clone(),
        query: fields.query.clone(),
        url: fields.url.clone(),
        server: fields.server.clone(),
        todos: fields.todos.clone(),
        subagent: None,
    };
    step.d.add(Item::ToolCall(item));
    let session = nonempty(&line.session_id).map(str::to_owned);
    let parent_raw = text_of(&line.parent_tool_use_id).map(str::to_owned);
    let c = Call {
        item: id.clone(),
        call_id: call_id.clone(),
        kind: fields.kind,
        status: ToolStatus::Running,
        title: fields.title.clone(),
        has_result: false,
        subagent: None,
        model: str_field(&block.input, "model").map(str::to_owned),
        parent_raw: parent_raw.clone(),
        session: session.clone(),
        input: fields.input.clone(),
        metadata: None,
        subagent_task: None,
        shown_tasks: vec![],
    };
    step.d.put_call(c.clone());
    // What came before it: a prompt that named it by its id, before its subagent was known, and a prompt or result
    // waiting for it.
    if let Some(p) = &parent {
        let named: Vec<ThreadRequest> = step
            .d
            .s
            .requests
            .values()
            .filter(|r| r.tool_call_id() == Some(id.as_str()) && r.parent_id().is_none())
            .cloned()
            .collect();
        for mut r in named {
            set_request_parent(&mut r, Some(p.clone()));
            step.d.open(r);
        }
    }
    let prompts = step
        .d
        .s
        .waiting_prompts
        .get(&call_id)
        .cloned()
        .unwrap_or_default();
    if let Some(p) = prompts
        .iter()
        .position(|w| same_json(&w.input, &fields.input))
    {
        let waiting = prompts[p].clone();
        let rest: Vec<_> = prompts
            .into_iter()
            .enumerate()
            .filter(|(j, _)| *j != p)
            .map(|(_, w)| w)
            .collect();
        if rest.is_empty() {
            step.d.s.waiting_prompts.remove(&call_id);
        } else {
            step.d.s.waiting_prompts.insert(call_id.clone(), rest);
        }
        if let Some(mut r) = step.d.s.requests.get(&waiting.request).cloned() {
            set_request_call(&mut r, id.clone());
            if parent.is_some() {
                set_request_parent(&mut r, parent.clone());
            }
            step.d.open(r);
        }
    }
    let early = step.d.s.early.get(&call_id).cloned().unwrap_or_default();
    if let Some(e) = early.iter().position(|x| {
        x.parent_raw == parent_raw && same_session(x.session.as_deref(), session.as_deref())
    }) {
        let held = early[e].clone();
        let rest: Vec<EarlyResult> = early
            .into_iter()
            .enumerate()
            .filter(|(j, _)| *j != e)
            .map(|(_, x)| x)
            .collect();
        if rest.is_empty() {
            step.d.s.early.remove(&call_id);
        } else {
            step.d.s.early.insert(call_id.clone(), rest);
        }
        tool_result(step, &held.at, &c, &held.block, &held.meta);
    }
}

fn set_request_parent(r: &mut ThreadRequest, parent: Option<String>) {
    match r {
        ThreadRequest::Permission(x) => x.parent_id = parent,
        ThreadRequest::Question(x) => x.parent_id = parent,
        ThreadRequest::Plan(x) => x.parent_id = parent,
    }
}

fn set_request_call(r: &mut ThreadRequest, call: String) {
    match r {
        ThreadRequest::Permission(x) => x.tool_call_id = Some(call),
        ThreadRequest::Question(x) => x.tool_call_id = Some(call),
        ThreadRequest::Plan(x) => x.tool_call_id = Some(call),
    }
}

fn user(step: &mut Step, line: &UserLine) {
    usage_limit_info(step, &line.api_error, &line.api_error_params);
    // The echo of a message the run sent: the board writes a steered message itself when it sees it.
    if flat(&line.is_replay) == Some(&true) {
        step.effects.push(LineEffect::Echoed {
            uuid: line.uuid.clone(),
            task_notification: task_notification(line),
        });
        return;
    }
    if let UserContent::Blocks(b) = &line.message.content
        && b.is_empty()
    {
        return;
    }
    let parent_raw = text_of(&line.parent_tool_use_id).map(str::to_owned);
    if let Some(uuid) = &line.uuid
        && parent_raw.is_none()
    {
        step.effects
            .push(LineEffect::AgentAt { uuid: uuid.clone() });
    }
    let session = nonempty(&line.session_id).map(str::to_owned);
    if let Some(s) = &session {
        step.d.s.session = Some(s.clone());
    }
    let synthetic = flat(&line.is_synthetic) == Some(&true);
    let blocks = match &line.message.content {
        UserContent::Text(content) => {
            // The summary a compacted conversation goes on from: the latest compaction of the same conversation.
            let Some(parent) = parent_for(step, parent_raw.as_deref(), session.as_deref()) else {
                return;
            };
            let id = step
                .d
                .s
                .compaction
                .get(parent.as_deref().unwrap_or(""))
                .cloned();
            match id {
                Some(id) if synthetic => {
                    step.d.update(
                        &id,
                        IndexMap::from([("summary".to_owned(), Value::String(content.clone()))]),
                    );
                }
                _ => step.d.warn(
                    "unplaced_text",
                    "user text from Claude Code that isn't a compaction's summary",
                ),
            }
            return;
        }
        UserContent::Blocks(b) => b,
    };
    for block in blocks {
        match block {
            UserBlock::ToolResult(b) => {
                let id = b.tool_use_id.clone().unwrap_or_default();
                result_for(step, line, &id, b);
            }
            UserBlock::Text { text } => {
                if synthetic {
                    continue; // What Claude Code adds for the model after an image, say.
                }
                let interrupted = text.starts_with(INTERRUPTED);
                if parent_raw.is_some() && !interrupted {
                    continue; // A subagent's prompt, which its call's input has.
                }
                if !interrupted {
                    step.d.warn(
                        "unplaced_text",
                        "user text from Claude Code that isn't a tool's result",
                    );
                    continue;
                }
                let Some(parent) = parent_for(step, parent_raw.as_deref(), session.as_deref())
                else {
                    continue;
                };
                let mut n = notice(step.id(), NoticeLevel::Info, text.clone(), step.at());
                n.code = Some("interrupted".into());
                n.parent_id = parent;
                step.d.add(Item::Notice(n));
            }
            UserBlock::Other { r#type } => step.d.warn(
                "unknown_block",
                format!(
                    "a user block of type {}",
                    json_text(&Value::String(r#type.clone()))
                ),
            ),
        }
    }
}

/// A tool_result block for call `id`: for the call with the id in the same subagent and session that's still waiting
/// for its result. With no call with the id yet, it waits for it.
fn result_for(step: &mut Step, line: &UserLine, id: &str, block: &ToolResultBlock) {
    let parent_raw = text_of(&line.parent_tool_use_id).map(str::to_owned);
    let session = nonempty(&line.session_id).map(str::to_owned);
    let meta = agent_result_meta(line.tool_use_result.as_ref());
    let all = step.d.calls_with(id);
    let found: Vec<&Call> = all
        .iter()
        .filter(|c| {
            c.parent_raw == parent_raw
                && same_session(c.session.as_deref(), session.as_deref())
                && !c.has_result
        })
        .collect();
    if found.len() == 1 {
        let c = found[0].clone();
        let at = step.ctx.at.clone();
        tool_result(step, &at, &c, block, &meta);
    } else if found.len() > 1 {
        step.d.warn(
            "ambiguous_call",
            format!(
                "a result for call {id}, which {} calls with the id are waiting for",
                found.len()
            ),
        );
    } else if !all.is_empty() {
        step.d.warn(
            "unmatched_result",
            format!("a result for call {id}, which no call with the id is waiting for"),
        );
    } else {
        // Before its call: given to it when it comes.
        let held = EarlyResult {
            write_no: step.ctx.write_no,
            at: step.ctx.at.clone(),
            block: block.clone(),
            meta,
            parent_raw,
            session,
        };
        step.d.s.early.entry(id.to_owned()).or_default().push(held);
    }
}

/// A tool_result block for call `c` (`meta`: what was kept of its line's tool_use_result), read `at`.
fn tool_result(
    step: &mut Step,
    at: &str,
    c: &Call,
    block: &ToolResultBlock,
    meta: &Map<String, Value>,
) {
    let text = result_text(block.content.as_ref());
    let is_error = flat(&block.is_error) == Some(&true);
    // Claude Code's result for a call a stop cut short (a denied call's is the denial's message).
    let interrupted = text.starts_with(INTERRUPTED) || text.starts_with(REJECTED);
    let status = if !is_error {
        ToolStatus::Completed
    } else if step.d.denied(&c.item) {
        ToolStatus::Denied
    } else if interrupted {
        ToolStatus::Cancelled
    } else {
        ToolStatus::Failed
    };
    let result = ToolResult {
        content: text.clone(),
        truncated: is_truncated(&text).then_some(true),
        exit_code: None,
    };
    let mut patch: IndexMap<String, Value> = IndexMap::new();
    patch.insert("status".into(), Value::String(status.as_str().into()));
    patch.insert(
        "result".into(),
        serde_json::to_value(&result).unwrap_or(Value::Null),
    );
    if c.has_result {
        step.d.warn(
            "second_result",
            format!(
                "call {} has a result already; this one replaces it",
                c.call_id
            ),
        );
    }
    let mut next = Call {
        status,
        has_result: true,
        ..c.clone()
    };
    if c.kind == ToolKind::Subagent
        && let Some(s) =
            subagent_result(c.subagent.as_ref(), is_error, interrupted, meta, &text, at)
    {
        patch.insert("subagent".into(), Value::Object(s.clone()));
        next.subagent = Some(s);
    }
    step.d.put_call(next);
    step.d.update(&c.item, patch);
}

/// A task_* line: how a subagent (or a Bash command's run) is getting on. Claude Code's say which task by `task_id`,
/// and started ones which call by `tool_use_id`.
fn job(step: &mut Step, line: &TaskLine) {
    let task = flat(&line.task_id).cloned().unwrap_or_default();
    let tool_use_id = flat(&line.tool_use_id).cloned().unwrap_or_default();
    let calls = step.d.calls_with(&tool_use_id);
    let only = (calls.len() == 1).then(|| calls[0].clone());
    if line.subtype == "task_started" {
        let kind = flat(&line.task_type).cloned();
        if let Some(kind) = kind.as_deref()
            && kind != "local_agent"
        {
            if !task.is_empty() {
                step.d.set_job(&task, Job::Shown);
            }
            if let Some(o) = &only
                && !task.is_empty()
            {
                let mut c = o.clone();
                c.shown_tasks.push(task.clone());
                step.d.put_call(c);
            }
            if kind != "local_bash" {
                step.d.warn(
                    "unknown_task_type",
                    format!(
                        "a background task of type {}",
                        json_text(&Value::String(kind.into()))
                    ),
                );
            }
            return;
        }
        // A subagent the thread has, started again by another call (SendMessage continues one that ended, HE-115).
        let known = if task.is_empty() {
            None
        } else {
            step.d.s.jobs.get(&task).cloned()
        };
        if let Some(Job::Agent(agent)) = &known
            && Some(agent) != only.as_ref().map(|o| &o.item)
        {
            if let Some(c) = step.d.call(agent).cloned()
                && let Some(s) = &c.subagent
                && subagent_status(s) != Some("running")
            {
                let next = subagent_resumed(s);
                step.d.put_call(Call {
                    subagent: Some(next.clone()),
                    ..c.clone()
                });
                step.d.update(
                    &c.item,
                    IndexMap::from([("subagent".to_owned(), Value::Object(next))]),
                );
            }
            return;
        }
        let Some(o) = only else {
            if !task.is_empty() {
                step.d.set_job(&task, Job::Shown);
            }
            if calls.is_empty() {
                step.d.warn(
                    "missing_parent",
                    format!(
                        "a subagent started by call {}, which isn't in the thread",
                        json_text(&Value::String(tool_use_id.clone()))
                    ),
                );
            } else {
                step.d.warn(
                    "ambiguous_call",
                    format!(
                        "a subagent started by call {tool_use_id}, which {} calls have as their id",
                        calls.len()
                    ),
                );
            }
            return;
        };
        started_job(step, line, &o, &task);
        return;
    }
    let mut found = step.d.s.jobs.get(&task).cloned();
    if found.is_none()
        && let Some(o) = &only
        && o.subagent.is_some()
    {
        found = Some(Job::Agent(o.item.clone()));
    }
    let agent = match found {
        None => {
            step.d.warn(
                "unknown_task",
                format!(
                    "a {} for a background task that never started ({})",
                    line.subtype,
                    json_text(&Value::String(task.clone()))
                ),
            );
            return;
        }
        Some(Job::Shown) => return,
        Some(Job::Agent(a)) => a,
    };
    let Some(c) = step.d.call(&agent).cloned() else {
        return;
    };
    let Some(s) = &c.subagent else {
        return;
    };
    let next = subagent_task(s, line, &step.ctx.at);
    if same_map(&next, s) {
        return;
    }
    step.d.put_call(Call {
        subagent: Some(next.clone()),
        ..c.clone()
    });
    step.d.update(
        &c.item,
        IndexMap::from([("subagent".to_owned(), Value::Object(next))]),
    );
}

fn started_job(step: &mut Step, line: &TaskLine, c: &Call, task: &str) {
    // Started again (it says so when a child's details come late): how it's getting on stays.
    let started = subagent_started(c.subagent.as_ref(), line, c.model.as_deref());
    let s = match &c.subagent {
        None => started,
        Some(was) => {
            let mut s = started;
            if let Some(st) = was.get("status") {
                s.insert("status".into(), st.clone());
            }
            s
        }
    };
    let mut patch: IndexMap<String, Value> = IndexMap::new();
    patch.insert("subagent".into(), Value::Object(s.clone()));
    let mut next = Call {
        subagent: Some(s.clone()),
        ..c.clone()
    };
    // A Skill forked into an agent has no Agent call: its call becomes the subagent's.
    if c.kind != ToolKind::Subagent {
        patch.insert("kind".into(), Value::String("subagent".into()));
        next.kind = ToolKind::Subagent;
        if let Some(title) = text_of(&line.description)
            && c.title.as_deref().is_none_or(str::is_empty)
        {
            patch.insert("title".into(), Value::String(title.into()));
            next.title = Some(title.into());
        }
    }
    // What the board shows as its description and prompt, as the latest task_started says them.
    let mut said: Map<String, Value> = c
        .metadata
        .as_ref()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    for (k, v) in [("description", &line.description), ("prompt", &line.prompt)] {
        if let Some(v) = text_of(v) {
            said.insert(k.into(), Value::String(v.into()));
        }
    }
    let had: Map<String, Value> = c
        .metadata
        .as_ref()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    if !same_map(&said, &had) {
        patch.insert("metadata".into(), Value::Object(said.clone()));
        next.metadata = Some(said.into_iter().collect());
    }
    // A background subagent's call is done once it has started it. Claude Code says so with a result too, later.
    if s.get("background") == Some(&Value::Bool(true))
        && c.status == ToolStatus::Running
        && !c.has_result
    {
        patch.insert("status".into(), Value::String("completed".into()));
        next.status = ToolStatus::Completed;
    }
    if !task.is_empty() {
        next.subagent_task = Some(task.into());
        step.d.set_job(task, Job::Agent(c.item.clone()));
    }
    step.d.put_call(next);
    step.d.update(&c.item, patch);
}

fn result(step: &mut Step, line: &ResultLine) {
    let facts = step.ctx.turn.unwrap_or_default();
    let error = result_error(line);
    // The turn a stop cut short.
    let interrupted = facts.stopping && error.is_some();
    step.effects.push(LineEffect::TurnEnded {
        error: error.clone(),
        interrupted,
        usage_limit: line.api_error.as_ref().and_then(Value::as_str) == Some("usage_limit_reached"),
    });
    let subtype = flat(&line.subtype);
    let ok = subtype.map(String::as_str) == Some("success") && flat(&line.is_error) != Some(&true);
    // What the turn ended by saying, if no message of its said it.
    let said = step.d.s.last_text.take();
    let text = text_of(&line.result).map(str::to_owned);
    if let Some(t) = &text
        && ok
        && !js_trim(t).is_empty()
        && said.as_deref().map(js_trim) != Some(js_trim(t))
    {
        let id = step.id_of("result");
        step.d.add(Item::AssistantMessage(AssistantMessage {
            id: id.clone(),
            parent_id: None,
            created_at: step.at(),
            metadata: Some(IndexMap::from([(
                "from_result".to_owned(),
                Value::Bool(true),
            )])),
            r#type: Default::default(),
            text: t.clone(),
        }));
        step.d.set_meta(
            &id,
            ItemMeta {
                from_result: Some(true),
                ..ItemMeta::default()
            },
        );
    }
    let id = step.id();
    let duration_ms = uint(flat(&line.duration_ms).map(|n| js_value(*n)).as_ref());
    let mut metadata: IndexMap<String, Value> = IndexMap::new();
    if let Some(s) = subtype {
        metadata.insert("subtype".into(), Value::String(s.clone()));
    }
    if let Some(n) = flat(&line.num_turns) {
        metadata.insert("num_turns".into(), js_value(*n));
    }
    metadata.insert("total_cost_usd".into(), js_value(facts.cost));
    let error_text = if !ok && (text.is_some() || !interrupted) {
        Some(
            text.clone()
                .or_else(|| subtype.filter(|s| !s.is_empty()).cloned())
                .unwrap_or_else(|| "error".into()),
        )
    } else {
        None
    };
    let item = TurnResult {
        id: id.clone(),
        parent_id: None,
        created_at: step.at(),
        metadata: Some(metadata),
        r#type: Default::default(),
        ok,
        interrupted: interrupted.then_some(true),
        error: error_text,
        duration_ms,
    };
    step.d.add(Item::TurnResult(item));
    // What its result said, whichever way the turn went, and whether it was a compaction's.
    step.d.set_meta(
        &id,
        ItemMeta {
            result_text: text,
            compact: facts.compact.then_some(true),
            ..ItemMeta::default()
        },
    );
}

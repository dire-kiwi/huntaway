//! What a thread shows, built from its items (apps/web/src/components/task/thread/itemModel.ts and threadModel.ts): the
//! rows of the main conversation, each subagent's own rows, the subagents, the tool calls' results and which subagent
//! made each call. Pure, so its cases run without a window.
//!
//! The items are the wire's JSON (huntaway-client's thread window keeps them so); what the board put on them
//! (`metadata`) and a tool's input are read field by field as fields.ts reads them, anything else reading as nothing.
//! An item that came from one message keeps that message's id in its key (`legacy:<id>[:<block>]` is `<id>[.<block>]`).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use serde_json::Value;

/// A field of a JSON object, if it is one.
pub fn field<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.as_object()?.get(k)
}

/// A string field.
pub fn str_of<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    field(v, k)?.as_str()
}

/// `x` as text, if it's a string, a number or a boolean; else empty (fields.ts's `shown`).
pub fn shown(x: Option<&Value>) -> String {
    match x {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => js_number(n.as_f64().unwrap_or(0.)),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// A number as JavaScript's `String(n)` writes it, for the numbers a tool's input has.
fn js_number(n: f64) -> String {
    if n.fract() == 0. && n.abs() < 1e21 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// `x` as a number, if it's one or a string of one (fields.ts's `numberOf`).
pub fn number_of(x: Option<&Value>) -> Option<f64> {
    match x? {
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()),
        Value::String(s) if !s.trim().is_empty() => {
            s.trim().parse::<f64>().ok().filter(|f| f.is_finite())
        }
        _ => None,
    }
}

/// A list field's items, or none.
pub fn list_of(x: Option<&Value>) -> &[Value] {
    x.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// The message an item (or a request) came from, if its id says (`legacy:<id>[:<block>]`).
pub fn message_id_of(id: &str) -> Option<i64> {
    let rest = id.strip_prefix("legacy:")?;
    let digits = rest.split(':').next()?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if rest.len() > digits.len() && rest.len() == digits.len() + 1 {
        // `legacy:12:` has an empty block, which the pattern `(?::(.+))?` doesn't take.
        return None;
    }
    digits.parse().ok()
}

/// The key of the row made of an item: `<id>` or `<id>.<block>` for one that came from a message, else its id.
pub fn key_of(id: &str) -> String {
    if message_id_of(id).is_none() {
        return id.to_owned();
    }
    let rest = &id["legacy:".len()..];
    match rest.split_once(':') {
        Some((n, block)) => format!("{n}.{block}"),
        None => rest.to_owned(),
    }
}

/// A tool call's tool's name as the harness gave it (an MCP tool's item has its server apart).
pub fn tool_name(item: &Value) -> String {
    let name = str_of(item, "name").unwrap_or("");
    match (str_of(item, "kind"), str_of(item, "server")) {
        (Some("mcp"), Some(server)) if !server.is_empty() => format!("mcp__{server}__{name}"),
        (Some("app"), _) => format!("mcp__app__{name}"),
        _ => name.to_owned(),
    }
}

/// The board's `html_render` (`mcp__issue_agent__` is the board's server before the rename to Huntaway).
pub fn is_html_render(name: &str) -> bool {
    name == "mcp__huntaway__html_render" || name == "mcp__issue_agent__html_render"
}

/// A call that generated or edited an image, on the board's `images` server (HE-148, HE-153).
pub fn is_generated_image(name: &str) -> bool {
    use huntaway_shared::images::{EDIT_IMAGE_TOOL, GENERATE_IMAGE_TOOL, IMAGES_SERVER};
    name.strip_prefix("mcp__")
        .and_then(|n| n.strip_prefix(IMAGES_SERVER))
        .and_then(|n| n.strip_prefix("__"))
        .is_some_and(|tool| tool == GENERATE_IMAGE_TOOL || tool == EDIT_IMAGE_TOOL)
}

/// The tools that ask the user a question (`QUESTION_TOOLS`).
pub const QUESTION_TOOLS: [&str; 2] = ["AskUserQuestion", "request_user_input"];

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub content: String,
    pub is_error: bool,
}

/// A tool call: its input is the agent's, read field by field by the rows that show it.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub input: Value,
    pub result: Option<ToolResult>,
}

/// What a permission prompt's card reads (its request's metadata, or what an older request says): itemModel.ts'
/// `PromptData`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PromptData {
    pub request_id: String,
    /// pending, allowed, denied or expired.
    pub status: String,
    pub tool_name: String,
    pub tool_use_id: Option<String>,
    /// One of the board's own approvals: `project`, `delete_task`, `automation` or `workflow`.
    pub kind: Option<String>,
    pub input: Value,
    /// The agent that asks (`codex`, `acp`; Claude when none).
    pub agent: Option<String>,
    /// The approval rule that asked first, by its tool.
    pub rule: Option<String>,
    /// When a routine run's prompt is denied if nobody answers it.
    pub expires_at: Option<String>,
    pub note: Option<String>,
    /// Answered by the user's message, after its run ended.
    pub late: bool,
    /// What a plan sent back was told.
    pub feedback: Option<String>,
    /// The mode an approved plan carried on in.
    pub mode: Option<String>,
    /// A question prompt's answers, question by question.
    pub answers: Option<Vec<Vec<String>>>,
    /// Allowed as the user edited its input (a draft mail): `input` is what it ran with.
    pub edited: bool,
}

/// A turn's end, as Claude's result message has it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResultData {
    pub subtype: String,
    pub is_error: bool,
    pub interrupted: bool,
    pub duration_ms: Option<f64>,
    pub num_turns: Option<f64>,
    pub total_cost_usd: Option<f64>,
}

/// A compaction: what started it, and the context's tokens before and after.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CompactMeta {
    pub trigger: Option<String>,
    pub pre_tokens: Option<f64>,
    pub post_tokens: Option<f64>,
}

/// A routine's report (API 110).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReportData {
    pub automation: Option<String>,
    pub task_id: Option<String>,
    pub key: Option<String>,
    pub outcome: Option<String>,
    pub text: Option<String>,
}

/// A row of a conversation (threadModel.ts's `Item`).
#[derive(Debug, Clone, PartialEq)]
// A permission prompt's data is the biggest; rows are kept behind `Rc`s.
#[allow(clippy::large_enum_variant)]
pub enum Row {
    User {
        key: String,
        text: String,
        auto: bool,
        steered: bool,
    },
    Event {
        key: String,
        level: String,
        text: String,
        detail: Option<String>,
    },
    Permission {
        key: String,
        data: PromptData,
    },
    /// A board question (request_user_input, a merge approval): its request, for G3.3's card.
    Question {
        key: String,
        id: i64,
        request: Value,
    },
    /// A quiz question's card in a learning thread.
    Quiz {
        key: String,
        id: i64,
        request: Value,
    },
    /// A connection card in the assistant's thread.
    Connection {
        key: String,
        id: i64,
        request: Value,
    },
    Text {
        key: String,
        text: String,
    },
    Thinking {
        key: String,
        text: String,
    },
    Tools {
        key: String,
        calls: Vec<Rc<Call>>,
    },
    /// An agent's HTML page: its `html_render` call, shown as the page.
    Html {
        key: String,
        call: Rc<Call>,
    },
    /// An image the agent generated or edited (HE-148): its call, shown as the image.
    Image {
        key: String,
        call: Rc<Call>,
    },
    Result {
        key: String,
        data: ResultData,
    },
    Compact {
        key: String,
        meta: CompactMeta,
        summary: Option<String>,
        result: Option<ResultData>,
    },
    Report {
        key: String,
        data: ReportData,
    },
    /// The assistant's suggestions of what to do with tasks: the notice, for G3.3's card.
    Suggestions {
        key: String,
        item_id: String,
        data: Value,
    },
}

impl Row {
    pub fn key(&self) -> &str {
        match self {
            Row::User { key, .. }
            | Row::Event { key, .. }
            | Row::Permission { key, .. }
            | Row::Question { key, .. }
            | Row::Quiz { key, .. }
            | Row::Connection { key, .. }
            | Row::Text { key, .. }
            | Row::Thinking { key, .. }
            | Row::Tools { key, .. }
            | Row::Html { key, .. }
            | Row::Image { key, .. }
            | Row::Result { key, .. }
            | Row::Compact { key, .. }
            | Row::Report { key, .. }
            | Row::Suggestions { key, .. } => key,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentStatus {
    Running,
    Completed,
    Failed,
    Stopped,
}

/// A subagent the agent started (subagentView.ts's `Subagent`), from its call.
#[derive(Debug, Clone, PartialEq)]
pub struct Subagent {
    /// The launching call's id.
    pub id: String,
    pub description: String,
    pub prompt: String,
    pub agent_type: Option<String>,
    pub model: Option<String>,
    pub background: bool,
    pub status: SubagentStatus,
    /// Its latest progress line while running.
    pub activity: Option<String>,
    /// A background subagent's final report.
    pub summary: Option<String>,
    pub tool_uses: Option<f64>,
    /// One of its calls waits on a permission prompt.
    pub awaiting_approval: bool,
    pub started_at: String,
    pub ended_at: Option<String>,
    /// The subagent that started this one.
    pub parent: Option<String>,
}

impl Subagent {
    /// Its title (`subagentTitle`).
    pub fn title(&self) -> String {
        if !self.description.is_empty() {
            return self.description.clone();
        }
        let units: Vec<u16> = self
            .prompt
            .split('\n')
            .next()
            .unwrap_or("")
            .encode_utf16()
            .take(80)
            .collect();
        let first = String::from_utf16_lossy(&units);
        if !first.is_empty() {
            return first;
        }
        self.agent_type
            .clone()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Subagent".into())
    }

    /// What it is, beside its title: its type, unless it's the general one.
    pub fn kind(&self) -> &str {
        match self.agent_type.as_deref() {
            Some(t) if t != "general-purpose" && !t.is_empty() => t,
            _ => "Subagent",
        }
    }

    /// How long it took, once it ended (`duration`): `12s`, `3m 4s`.
    pub fn duration(&self) -> Option<String> {
        let ms = millis_of(self.ended_at.as_deref()?)? - millis_of(&self.started_at)?;
        if ms < 0 {
            return None;
        }
        let sec = (ms as f64 / 1000.).round() as i64;
        Some(if sec < 60 {
            format!("{sec}s")
        } else {
            format!("{}m {}s", sec / 60, sec % 60)
        })
    }

    /// `n tool uses`, if it says.
    pub fn tool_uses_text(&self) -> Option<String> {
        let n = self.tool_uses?;
        Some(format!(
            "{} tool use{}",
            js_number(n),
            if n == 1. { "" } else { "s" }
        ))
    }
}

/// Milliseconds since the epoch of an ISO time (`2026-11-29T12:25:00.035Z`), as `Date.parse` reads the board's.
pub fn millis_of(iso: &str) -> Option<i64> {
    let b = iso.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| iso.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let mut ms = 0;
    let mut rest = &iso[19..];
    if let Some(frac) = rest.strip_prefix('.') {
        let digits: String = frac.chars().take_while(char::is_ascii_digit).collect();
        rest = &frac[digits.len()..];
        let mut d3 = digits.clone();
        d3.truncate(3);
        while d3.len() < 3 {
            d3.push('0');
        }
        ms = d3.parse().ok()?;
    }
    let offset_min = match rest {
        "" | "Z" => 0,
        r if r.len() == 6 && (r.starts_with('+') || r.starts_with('-')) => {
            let sign = if r.starts_with('-') { -1 } else { 1 };
            sign * (r[1..3].parse::<i64>().ok()? * 60 + r[4..6].parse::<i64>().ok()?)
        }
        _ => return None,
    };
    // Days from the civil date (Howard Hinnant's algorithm).
    let (y2, m2) = if mo <= 2 {
        (y - 1, mo + 9)
    } else {
        (y, mo - 3)
    };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * m2 + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + mi - offset_min) * 60_000 + s * 1000 + ms)
}

/// What a thread shows (threadModel.ts's `ThreadModel`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThreadModel {
    pub items: Vec<Rc<Row>>,
    pub results: HashMap<String, ToolResult>,
    pub subagents: HashMap<String, Rc<Subagent>>,
    /// The subagents' ids in the order they were started.
    pub subagent_order: Vec<String>,
    /// A call made inside a subagent → that subagent.
    pub call_parent: HashMap<String, String>,
    /// The id of the latest message sent to the agent in the main conversation, or 0.
    pub last_sent: i64,
    /// Each subagent's own rows, prompts included, by its call's id.
    pub child_items: HashMap<String, Vec<Rc<Row>>>,
}

fn meta(x: &Value) -> &Value {
    static EMPTY: Value = Value::Null;
    field(x, "metadata").unwrap_or(&EMPTY)
}

fn call_of(it: &Value) -> Call {
    Call {
        id: str_of(it, "id").unwrap_or("").to_owned(),
        name: tool_name(it),
        input: field(it, "input").cloned().unwrap_or(Value::Null),
        result: result_of(it),
    }
}

fn result_of(it: &Value) -> Option<ToolResult> {
    let r = field(it, "result")?;
    if r.is_null() {
        return None;
    }
    Some(ToolResult {
        content: str_of(r, "content").unwrap_or("").to_owned(),
        is_error: str_of(it, "status") != Some("completed"),
    })
}

fn result_data(it: &Value) -> ResultData {
    let md = meta(it);
    let ok = field(it, "ok").and_then(Value::as_bool).unwrap_or(false);
    ResultData {
        subtype: str_of(md, "subtype").map_or_else(
            || if ok { "success" } else { "error" }.to_owned(),
            str::to_owned,
        ),
        is_error: !ok,
        interrupted: field(it, "interrupted")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        duration_ms: field(it, "duration_ms").and_then(Value::as_f64),
        num_turns: number_of(field(md, "num_turns")),
        total_cost_usd: number_of(field(md, "total_cost_usd")),
    }
}

fn compact_meta(it: &Value) -> CompactMeta {
    CompactMeta {
        trigger: str_of(it, "trigger")
            .filter(|t| !t.is_empty())
            .map(str::to_owned),
        pre_tokens: field(it, "tokens_before").and_then(Value::as_f64),
        post_tokens: number_of(field(meta(it), "post_tokens")),
    }
}

fn report_data(it: &Value) -> ReportData {
    let md = meta(it);
    if md.is_null() {
        return ReportData {
            text: str_of(it, "text").map(str::to_owned),
            ..ReportData::default()
        };
    }
    let s = |k| str_of(md, k).map(str::to_owned);
    ReportData {
        automation: s("automation"),
        task_id: s("task_id"),
        key: s("key"),
        outcome: s("outcome"),
        text: s("text"),
    }
}

/// A permission request's status for one from before its metadata.
fn status_of(r: &Value) -> String {
    let Some(res) = field(r, "resolution").filter(|v| !v.is_null()) else {
        return "pending".into();
    };
    match str_of(res, "outcome") {
        Some("allow" | "answer") => {
            let legacy_question = str_of(r, "type") == Some("question")
                && str_of(r, "id").is_some_and(|i| i.starts_with("legacy:"));
            if legacy_question {
                "answered"
            } else {
                "allowed"
            }
            .into()
        }
        Some("deny") => "denied".into(),
        _ => "expired".into(),
    }
}

fn prompt_data(r: &Value) -> PromptData {
    let md = meta(r);
    let id = str_of(r, "id").unwrap_or("").to_owned();
    let kind = str_of(r, "type").unwrap_or("");
    if md.is_object() {
        let input = if kind == "permission" {
            field(r, "input")
        } else {
            field(md, "input")
        };
        let s = |k: &str| str_of(md, k).map(str::to_owned);
        return PromptData {
            request_id: str_of(md, "request_id").map_or(id, str::to_owned),
            status: str_of(md, "status").map_or_else(|| status_of(r), str::to_owned),
            tool_name: str_of(md, "tool_name").unwrap_or("").to_owned(),
            tool_use_id: s("tool_use_id"),
            kind: s("kind"),
            input: input.cloned().unwrap_or(Value::Null),
            agent: s("agent").or_else(|| field(md, "codex").map(|_| "codex".to_owned())),
            rule: field(md, "rule").map(|r| shown(field(r, "tool"))),
            expires_at: s("expires_at"),
            note: s("note"),
            late: field(md, "late").and_then(Value::as_bool) == Some(true),
            edited: field(md, "edited").and_then(Value::as_bool) == Some(true),
            feedback: s("feedback"),
            mode: s("mode"),
            answers: field(md, "answers").and_then(Value::as_array).map(|all| {
                all.iter()
                    .map(|a| {
                        list_of(Some(a))
                            .iter()
                            .filter_map(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect()
                    })
                    .collect()
            }),
        };
    }
    let base = |tool_name: String, input: Value| PromptData {
        request_id: id.clone(),
        status: status_of(r),
        tool_name,
        tool_use_id: str_of(r, "tool_call_id")
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        kind: None,
        input,
        ..PromptData::default()
    };
    match kind {
        "permission" => {
            let name = if str_of(r, "kind") == Some("app") {
                str_of(r, "name").unwrap_or("").to_owned()
            } else {
                tool_name(r)
            };
            base(name, field(r, "input").cloned().unwrap_or(Value::Null))
        }
        "plan" => base(
            "ExitPlanMode".into(),
            serde_json::json!({ "plan": field(r, "plan") }),
        ),
        _ => {
            let qs: Vec<Value> = list_of(field(r, "questions"))
                .iter()
                .map(|q| {
                    serde_json::json!({
                        "question": field(q, "question"),
                        "header": field(q, "header"),
                        "options": field(q, "options").filter(|o| !o.is_null()).cloned().unwrap_or(Value::Array(vec![])),
                        "multiSelect": field(q, "multi_select").and_then(Value::as_bool).unwrap_or(false),
                    })
                })
                .collect();
            base(
                "AskUserQuestion".into(),
                serde_json::json!({ "questions": qs }),
            )
        }
    }
}

/// One of the board's own questions (request_user_input, a merge approval), not a permission prompt.
fn board_question(r: &Value) -> bool {
    str_of(r, "type") == Some("question")
        && str_of(r, "id").and_then(message_id_of).is_some()
        && str_of(meta(r), "tool_name").is_none_or(str::is_empty)
}

/// A request's message id, which orders it among the items and keys its row.
fn request_message(r: &Value) -> Option<i64> {
    match field(meta(r), "message_id") {
        Some(Value::Number(n)) => n.as_i64(),
        _ => str_of(r, "id").and_then(message_id_of),
    }
}

/// The rows of one conversation (the main one, or a subagent's).
#[derive(Default)]
struct Rows {
    items: Vec<Row>,
}

impl Rows {
    fn tool(&mut self, call: Call) {
        if is_html_render(&call.name) {
            let key = key_of(&call.id);
            self.items.push(Row::Html {
                key,
                call: Rc::new(call),
            });
            return;
        }
        if is_generated_image(&call.name) {
            let key = key_of(&call.id);
            self.items.push(Row::Image {
                key,
                call: Rc::new(call),
            });
            return;
        }
        if let Some(Row::Tools { calls, .. }) = self.items.last_mut() {
            calls.push(Rc::new(call));
        } else {
            self.items.push(Row::Tools {
                key: key_of(&call.id),
                calls: vec![Rc::new(call)],
            });
        }
    }

    fn item(&mut self, it: &Value) {
        let id = str_of(it, "id").unwrap_or("");
        let key = key_of(id);
        let text = || str_of(it, "text").unwrap_or("").to_owned();
        match str_of(it, "type").unwrap_or("") {
            "user_message" => self.items.push(Row::User {
                key,
                text: text(),
                auto: field(meta(it), "auto").and_then(Value::as_bool) == Some(true),
                steered: field(it, "steered").and_then(Value::as_bool) == Some(true),
            }),
            "assistant_message" => {
                // A turn's result text that no message said: its turn's end shows instead.
                if field(meta(it), "from_result")
                    .is_some_and(|v| v.as_bool() != Some(false) && !v.is_null())
                {
                    return;
                }
                self.items.push(Row::Text { key, text: text() });
            }
            "reasoning" => self.items.push(Row::Thinking { key, text: text() }),
            "tool_call" => self.tool(call_of(it)),
            "notice" => {
                let code = str_of(it, "code");
                match code {
                    // Claude Code's "[Request interrupted…]": nothing's drawn for it.
                    Some("interrupted") => {}
                    Some("routine_report") => self.items.push(Row::Report {
                        key,
                        data: report_data(it),
                    }),
                    Some("task_suggestions") => {
                        let md = meta(it);
                        if md.is_object() {
                            self.items.push(Row::Suggestions {
                                key,
                                item_id: id.to_owned(),
                                data: md.clone(),
                            });
                        } else {
                            self.items.push(Row::Event {
                                key,
                                level: "info".into(),
                                text: text(),
                                detail: None,
                            });
                        }
                    }
                    // An API error Claude Code gave as the assistant's text (the board's own events have no code).
                    Some(c) if !c.is_empty() => self.items.push(Row::Text {
                        key: format!("{key}.0"),
                        text: text(),
                    }),
                    _ => {
                        let level = str_of(it, "level").unwrap_or("info");
                        self.items.push(Row::Event {
                            key,
                            level: if level == "warning" {
                                "warn".into()
                            } else {
                                level.to_owned()
                            },
                            text: text(),
                            detail: str_of(it, "detail").map(str::to_owned),
                        });
                    }
                }
            }
            "compaction" => self.items.push(Row::Compact {
                key,
                meta: compact_meta(it),
                summary: str_of(it, "summary")
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                result: None,
            }),
            "turn_result" => {
                let data = result_data(it);
                // A `/compact` run's turn is just the compaction.
                if let Some(Row::Compact { result, .. }) = self.items.last_mut()
                    && data.num_turns == Some(0.)
                    && !data.is_error
                    && data.subtype == "success"
                {
                    *result = Some(data);
                } else {
                    self.items.push(Row::Result { key, data });
                }
            }
            _ => {}
        }
    }

    fn request(&mut self, r: &Value) {
        let n = request_message(r);
        let key = n.map_or_else(
            || str_of(r, "id").unwrap_or("").to_owned(),
            |n| n.to_string(),
        );
        let id = n.unwrap_or(0);
        if board_question(r) {
            let md = meta(r);
            let row = if field(md, "quiz").is_some_and(Value::is_object) {
                Row::Quiz {
                    key,
                    id,
                    request: r.clone(),
                }
            } else if field(md, "connection").is_some() {
                Row::Connection {
                    key,
                    id,
                    request: r.clone(),
                }
            } else {
                Row::Question {
                    key,
                    id,
                    request: r.clone(),
                }
            };
            self.items.push(row);
        } else {
            self.items.push(Row::Permission {
                key,
                data: prompt_data(r),
            });
        }
    }
}

/// Whether request `r` goes before item `it`: its message was stored before the item's (by message id where both have
/// one, else by when they were stored; a request stored in the same millisecond as an item goes after it).
fn before(r: &Value, rid: Option<i64>, it: &Value) -> bool {
    let iid = str_of(it, "id").and_then(message_id_of);
    if let (Some(rid), Some(iid)) = (rid, iid) {
        return rid < iid;
    }
    match (str_of(r, "created_at"), str_of(it, "created_at")) {
        (Some(a), Some(b)) if !a.is_empty() && !b.is_empty() => a < b,
        _ => false,
    }
}

fn subagent_of(it: &Value, running: bool, waiting: &HashSet<&str>) -> Subagent {
    let s = field(it, "subagent").filter(|v| v.is_object());
    let input = field(it, "input").unwrap_or(&Value::Null);
    let sub = |k| s.and_then(|s| field(s, k)).filter(|v| !v.is_null());
    let call_status = str_of(it, "status").unwrap_or("");
    let mut status = match sub("status").and_then(Value::as_str) {
        Some("running") => SubagentStatus::Running,
        Some("completed") => SubagentStatus::Completed,
        Some("failed") => SubagentStatus::Failed,
        Some("stopped") => SubagentStatus::Stopped,
        _ => match call_status {
            "running" | "pending" => SubagentStatus::Running,
            "completed" => SubagentStatus::Completed,
            _ => SubagentStatus::Failed,
        },
    };
    // One that never said it ended, in a run that has: stopped with it.
    if !running && status == SubagentStatus::Running {
        status = SubagentStatus::Stopped;
    }
    let said = meta(it);
    let prompt = field(said, "prompt")
        .filter(|v| !v.is_null())
        .or_else(|| field(input, "prompt"));
    let id = str_of(it, "id").unwrap_or("").to_owned();
    let nonempty = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    Subagent {
        description: str_of(said, "description")
            .or_else(|| str_of(it, "title"))
            .or_else(|| str_of(input, "description"))
            .unwrap_or("")
            .to_owned(),
        prompt: prompt.and_then(Value::as_str).unwrap_or("").to_owned(),
        background: sub("background")
            .or_else(|| field(input, "run_in_background"))
            .is_some_and(|v| v.as_bool().unwrap_or(!v.is_null())),
        status,
        started_at: str_of(it, "created_at").unwrap_or("").to_owned(),
        parent: str_of(it, "parent_id").map(str::to_owned),
        agent_type: nonempty(sub("agent_type")).or_else(|| nonempty(field(input, "subagent_type"))),
        model: nonempty(sub("model")).or_else(|| nonempty(field(input, "model"))),
        activity: nonempty(sub("activity")),
        summary: nonempty(sub("summary")),
        tool_uses: sub("tool_uses").and_then(Value::as_f64),
        ended_at: nonempty(sub("ended_at")),
        awaiting_approval: waiting.contains(id.as_str()),
        id,
    }
}

/// `next`'s rows, each swapped for `prev`'s where it's the same, so what didn't change is the same `Rc`.
fn reuse(next: Vec<Row>, prev: Option<&[Rc<Row>]>) -> Vec<Rc<Row>> {
    let old: HashMap<&str, &Rc<Row>> = prev.unwrap_or(&[]).iter().map(|r| (r.key(), r)).collect();
    next.into_iter()
        .map(|row| match old.get(row.key()) {
            Some(was) if ***was == row => Rc::clone(was),
            _ => Rc::new(row),
        })
        .collect()
}

/// The model of a thread from its items and requests (a window: `context` is how many of its first items are context
/// items, the subagent calls its items belong to, from before it), reusing what's unchanged from `prev`.
pub fn build(
    items: &[impl std::borrow::Borrow<Value>],
    requests: &[impl std::borrow::Borrow<Value>],
    context: usize,
    running: bool,
    prev: Option<&ThreadModel>,
) -> ThreadModel {
    // The main conversation's rows first, then each subagent's, in the order they're first met.
    let mut convos: Vec<Rows> = vec![Rows::default()];
    let mut kids: Vec<String> = vec![];
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut rows_of = |parent: Option<&str>, convos: &mut Vec<Rows>| -> usize {
        let Some(p) = parent else { return 0 };
        *at.entry(p.to_owned()).or_insert_with(|| {
            convos.push(Rows::default());
            kids.push(p.to_owned());
            convos.len() - 1
        })
    };
    let mut results = HashMap::new();
    let mut call_parent = HashMap::new();
    let mut calls: Vec<&Value> = vec![];
    let mut last_sent = 0;
    // Requests go in among the items, in the order their messages were stored.
    let mut reqs: Vec<(usize, &Value, Option<i64>)> = requests
        .iter()
        .enumerate()
        .map(|(i, r)| (i, r.borrow(), request_message(r.borrow())))
        .collect();
    reqs.sort_by(|a, b| {
        let by = match (a.2, b.2) {
            (Some(x), Some(y)) => x.cmp(&y),
            _ => str_of(a.1, "created_at")
                .unwrap_or("")
                .cmp(str_of(b.1, "created_at").unwrap_or("")),
        };
        by.then(a.0.cmp(&b.0))
    });
    // A subagent's prompts are answered in the main conversation, and shown in its own thread too.
    let place = |r: &Value,
                 convos: &mut Vec<Rows>,
                 rows_of: &mut dyn FnMut(Option<&str>, &mut Vec<Rows>) -> usize| {
        convos[0].request(r);
        if let Some(p) = str_of(r, "parent_id") {
            let i = rows_of(Some(p), convos);
            convos[i].request(r);
        }
    };
    let mut next = 0;
    for (i, it) in items.iter().enumerate() {
        let it = it.borrow();
        if i >= context {
            while let Some((_, r, rid)) = reqs.get(next).copied() {
                if !before(r, rid, it) {
                    break;
                }
                place(r, &mut convos, &mut rows_of);
                next += 1;
            }
        }
        let parent = str_of(it, "parent_id");
        if i >= context || parent.is_some() {
            let at = rows_of(parent, &mut convos);
            convos[at].item(it);
        }
        match str_of(it, "type") {
            Some("tool_call") => {
                calls.push(it);
                let id = str_of(it, "id").unwrap_or("");
                if let Some(r) = result_of(it) {
                    results.insert(id.to_owned(), r);
                }
                if let Some(p) = parent {
                    call_parent.insert(id.to_owned(), p.to_owned());
                }
            }
            Some("user_message") if parent.is_none() => {
                if let Some(n) = str_of(it, "id").and_then(message_id_of) {
                    last_sent = last_sent.max(n);
                }
            }
            _ => {}
        }
    }
    for (_, r, _) in reqs.iter().skip(next).copied() {
        place(r, &mut convos, &mut rows_of);
    }
    drop(rows_of);

    // The subagents with a prompt waiting.
    let waiting: HashSet<&str> = requests
        .iter()
        .map(std::borrow::Borrow::borrow)
        .filter(|r| field(r, "resolution").is_none_or(Value::is_null))
        .filter_map(|r| str_of(r, "parent_id"))
        .collect();
    let mut subagents = HashMap::new();
    let mut subagent_order = vec![];
    for it in calls {
        if str_of(it, "kind") != Some("subagent") {
            continue;
        }
        let s = subagent_of(it, running, &waiting);
        let old = prev
            .and_then(|p| p.subagents.get(&s.id))
            .filter(|o| ***o == s)
            .cloned();
        if !subagents.contains_key(&s.id) {
            subagent_order.push(s.id.clone());
        }
        subagents.insert(s.id.clone(), old.unwrap_or_else(|| Rc::new(s)));
    }
    let mut convos = convos.into_iter();
    let main = convos.next().unwrap_or_default();
    let child_items = kids
        .into_iter()
        .zip(convos)
        .map(|(id, rows)| {
            let made = reuse(
                rows.items,
                prev.and_then(|p| p.child_items.get(&id)).map(Vec::as_slice),
            );
            (id, made)
        })
        .collect();
    ThreadModel {
        items: reuse(main.items, prev.map(|p| p.items.as_slice())),
        results,
        subagents,
        subagent_order,
        call_parent,
        last_sent,
        child_items,
    }
}

/// A subagent and the subagents that started it, innermost first.
pub fn lineage(subagents: &HashMap<String, Rc<Subagent>>, id: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut cur = Some(id.to_owned());
    while let Some(c) = cur {
        if out.contains(&c) {
            break;
        }
        cur = subagents.get(&c).and_then(|s| s.parent.clone());
        out.push(c);
    }
    out
}

/// A turn whose steps fold (turnFold.ts's `FoldedTurn`): a finished one, or (in a learning thread) the one still going.
#[derive(Debug, Clone, PartialEq)]
pub struct FoldedTurn {
    /// The key of its first tool group, where its row goes.
    pub at: String,
    /// The keys of the rows that fold into it.
    pub folded: HashSet<String>,
    /// Its tool calls' ids.
    pub calls: Vec<String>,
    /// Its end; None for a learning thread's turn still going.
    pub result: Option<ResultData>,
    /// A step waited for approval.
    pub waited: bool,
    /// A step failed, or was refused.
    pub failed: bool,
}

/// A permission prompt for a tool call (not a question, a plan or one of the board's own approvals).
fn is_tool_prompt(d: &PromptData) -> bool {
    d.kind.is_none()
        && d.tool_name != "ExitPlanMode"
        && !QUESTION_TOOLS.contains(&d.tool_name.as_str())
}

/// The thread's finished turns that have tool calls (turnFold.ts's `finishedTurns`); `learning`: its reasoning folds
/// too, and so does the turn still going.
pub fn finished_turns(items: &[Rc<Row>], learning: bool) -> Vec<FoldedTurn> {
    let mut out = vec![];
    let empty = || FoldedTurn {
        at: String::new(),
        folded: HashSet::new(),
        calls: vec![],
        result: None,
        waited: false,
        failed: false,
    };
    let mut t = empty();
    let mut at: Option<String> = None;
    for it in items {
        match &**it {
            Row::User { steered, .. } => {
                if !steered {
                    t = empty();
                    at = None;
                }
            }
            Row::Tools { key, calls } => {
                at.get_or_insert_with(|| key.clone());
                t.folded.insert(key.clone());
                for c in calls {
                    t.calls.push(c.id.clone());
                    if c.result.as_ref().is_some_and(|r| r.is_error) {
                        t.failed = true;
                    }
                }
            }
            Row::Thinking { key, .. } if learning => {
                at.get_or_insert_with(|| key.clone());
                t.folded.insert(key.clone());
            }
            Row::Permission { key, data } if is_tool_prompt(data) => {
                t.waited = true;
                if data.status == "denied" {
                    t.failed = true;
                }
                if data.status != "pending" {
                    t.folded.insert(key.clone());
                }
            }
            Row::Result { key, data } => {
                if let Some(a) = at.take() {
                    t.folded.insert(key.clone());
                    out.push(FoldedTurn {
                        at: a,
                        result: Some(data.clone()),
                        ..std::mem::replace(&mut t, empty())
                    });
                }
                t = empty();
            }
            Row::Compact {
                result: Some(_), ..
            } => {
                t = empty();
                at = None;
            }
            _ => {}
        }
    }
    if learning && let Some(a) = at {
        out.push(FoldedTurn { at: a, ..t });
    }
    out
}

/// The longest a turn's "Worked for" is believed.
const MAX_WORK_MS: f64 = 12. * 60. * 60. * 1000.;

/// How long a turn worked, for its row: None when it doesn't say or it's out of range.
pub fn worked_ms(result: &ResultData) -> Option<f64> {
    result
        .duration_ms
        .filter(|ms| *ms >= 1000. && *ms < MAX_WORK_MS)
}

/// The subagent's final report, without the harness frame around a foreground result.
pub fn report_text(s: &Subagent, result: Option<&ToolResult>) -> Option<String> {
    let Some(result) = result.filter(|_| !s.background) else {
        return s.summary.clone();
    };
    let marker = "The report follows:\n";
    match result.content.find(marker) {
        None => Some(result.content.clone()),
        Some(i) => Some(
            result.content[i + marker.len()..]
                .split('\n')
                .map(|l| l.strip_prefix("  ").unwrap_or(l))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    }
}

#[cfg(test)]
mod tests {
    // The cases of apps/web's itemModel.test.ts and turnFold.test.ts that the rows here draw.
    use super::*;
    use serde_json::json;

    fn model(items: Value, requests: Value) -> ThreadModel {
        let items = items.as_array().unwrap();
        let requests = requests.as_array().unwrap();
        build(items, requests, 0, false, None)
    }

    fn keys(m: &ThreadModel) -> Vec<String> {
        m.items.iter().map(|r| r.key().to_owned()).collect()
    }

    #[test]
    fn keys_of_items_from_messages() {
        assert_eq!(key_of("legacy:12"), "12");
        assert_eq!(key_of("legacy:12:0"), "12.0");
        assert_eq!(key_of("toolu_1"), "toolu_1");
        assert_eq!(message_id_of("legacy:7:a"), Some(7));
        assert_eq!(message_id_of("legacy:x"), None);
    }

    #[test]
    fn a_generated_or_edited_image_is_a_row_of_its_own_another_servers_isnt() {
        let call = |id: &str, name: &str, server: &str| json!({"id": id, "type": "tool_call", "name": name, "kind": "mcp", "server": server, "input": {}, "status": "completed"});
        let m = model(
            json!([
                call("a", "list_images", "images"),
                call("b", "generate_image", "images"),
                call("c", "edit_image", "images"),
                call("d", "generate_image", "mine"),
                call("e", "edit_image", "mine"),
            ]),
            json!([]),
        );
        let types: Vec<&str> = m
            .items
            .iter()
            .map(|row| match &**row {
                Row::Tools { .. } => "tools",
                Row::Image { .. } => "image",
                _ => "other",
            })
            .collect();
        assert_eq!(types, ["tools", "image", "image", "tools"]);
    }

    #[test]
    fn groups_tool_calls_and_skips_what_isnt_drawn() {
        let m = model(
            json!([
                {"id": "legacy:1", "type": "user_message", "text": "Go", "metadata": {"auto": true}},
                {"id": "legacy:2:0", "type": "assistant_message", "text": "On it"},
                {"id": "t1", "type": "tool_call", "name": "Read", "kind": "read", "input": {}, "status": "completed", "result": {"content": "x"}},
                {"id": "t2", "type": "tool_call", "name": "Bash", "kind": "shell", "input": {}, "status": "failed", "result": {"content": "no"}},
                {"id": "t3", "type": "tool_call", "name": "html_render", "kind": "mcp", "server": "huntaway", "input": {}, "status": "completed"},
                {"id": "legacy:3", "type": "notice", "level": "info", "code": "interrupted", "text": "[Request interrupted]"},
                {"id": "legacy:4", "type": "notice", "level": "warning", "text": "Careful"},
                {"id": "legacy:5:0", "type": "assistant_message", "text": "said", "metadata": {"from_result": true}},
                {"id": "legacy:6", "type": "turn_result", "ok": true, "duration_ms": 1500, "metadata": {"num_turns": 2, "total_cost_usd": 0.5}}
            ]),
            json!([]),
        );
        assert_eq!(keys(&m), ["1", "2.0", "t1", "t3", "4", "6"]);
        let Row::User { auto, .. } = &*m.items[0] else {
            panic!()
        };
        assert!(auto);
        let Row::Tools { calls, .. } = &*m.items[2] else {
            panic!()
        };
        assert_eq!(calls.len(), 2);
        assert!(calls[1].result.as_ref().unwrap().is_error);
        assert!(matches!(&*m.items[3], Row::Html { .. }));
        let Row::Event { level, .. } = &*m.items[4] else {
            panic!()
        };
        assert_eq!(level, "warn");
        let Row::Result { data, .. } = &*m.items[5] else {
            panic!()
        };
        assert_eq!(
            (data.subtype.as_str(), data.num_turns, data.total_cost_usd),
            ("success", Some(2.), Some(0.5))
        );
        assert_eq!(m.last_sent, 1);
    }

    #[test]
    fn puts_requests_among_the_items_by_their_messages() {
        let m = model(
            json!([
                {"id": "legacy:1", "type": "user_message", "text": "Go"},
                {"id": "legacy:5:0", "type": "assistant_message", "text": "Done"}
            ]),
            json!([{"id": "r1", "type": "permission", "kind": "shell", "name": "Bash", "input": {"command": "ls"}, "metadata": {"message_id": 3, "tool_name": "Bash", "status": "allowed"}}]),
        );
        assert_eq!(keys(&m), ["1", "3", "5.0"]);
        let Row::Permission { data, .. } = &*m.items[1] else {
            panic!()
        };
        assert_eq!(
            (data.status.as_str(), data.tool_name.as_str()),
            ("allowed", "Bash")
        );
    }

    #[test]
    fn subagents_rows_are_their_own() {
        let m = model(
            json!([
                {"id": "a1", "type": "tool_call", "name": "Agent", "kind": "subagent", "created_at": "2026-11-29T12:25:00.000Z", "input": {"description": "Look", "prompt": "Read it", "subagent_type": "general-purpose"}, "status": "completed", "result": {"content": "ok"}, "subagent": {"status": "completed", "tool_uses": 2, "ended_at": "2026-11-29T12:26:05.000Z"}},
                {"id": "t1", "parent_id": "a1", "type": "tool_call", "name": "Read", "kind": "read", "input": {}, "status": "completed", "result": {"content": "x"}},
                {"id": "legacy:9:0", "parent_id": "a1", "type": "assistant_message", "text": "Found it"}
            ]),
            json!([]),
        );
        assert_eq!(keys(&m), ["a1"]);
        let s = &m.subagents["a1"];
        assert_eq!(
            (s.title(), s.kind(), s.duration().as_deref()),
            ("Look".into(), "Subagent", Some("1m 5s"))
        );
        assert_eq!(s.tool_uses_text().as_deref(), Some("2 tool uses"));
        assert_eq!(m.child_items["a1"].len(), 2);
        assert_eq!(m.call_parent["t1"], "a1");
        // Built again from the same items, the rows are the same objects.
        let items =
            vec![json!({"id": "legacy:9:0", "type": "assistant_message", "text": "Found it"})];
        let a = build(&items, &[] as &[Value], 0, false, None);
        let b = build(&items, &[] as &[Value], 0, false, Some(&a));
        assert!(Rc::ptr_eq(&a.items[0], &b.items[0]));
    }

    #[test]
    fn folds_finished_turns_with_tool_calls() {
        let m = model(
            json!([
                {"id": "legacy:1", "type": "user_message", "text": "Go"},
                {"id": "t1", "type": "tool_call", "name": "Read", "kind": "read", "input": {}, "status": "completed", "result": {"content": "x"}},
                {"id": "legacy:3:0", "type": "assistant_message", "text": "Done"},
                {"id": "legacy:4", "type": "turn_result", "ok": true, "duration_ms": 61000},
                {"id": "legacy:5", "type": "user_message", "text": "Again"},
                {"id": "legacy:6:0", "type": "assistant_message", "text": "No tools"},
                {"id": "legacy:7", "type": "turn_result", "ok": true}
            ]),
            json!([]),
        );
        let turns = finished_turns(&m.items, false);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].at, "t1");
        assert!(turns[0].folded.contains("4") && turns[0].folded.contains("t1"));
        assert_eq!(worked_ms(turns[0].result.as_ref().unwrap()), Some(61000.));
    }

    #[test]
    fn reads_iso_times() {
        assert_eq!(millis_of("1970-01-01T00:00:01.5Z"), Some(1500));
        assert_eq!(
            millis_of("2026-11-29T12:25:00.035Z"),
            Some(1_795_955_100_035)
        );
    }
}

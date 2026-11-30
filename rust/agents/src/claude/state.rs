//! The Claude translator's state (apps/server/src/agents/claude/state.ts; docs/plan/07-agents.md, The two drivers):
//! what it knows of a thread to place what the agent says next. `translate` takes a state and returns a new one,
//! leaving the one it was given as it was, so a caller whose write of the events failed keeps the state from before
//! the line. [`Draft`] is one step's working copy, with the events, metas and warnings it makes.

use std::collections::HashMap;

use huntaway_protocol::contracts::ThreadMetadata;
use huntaway_protocol::thread::{
    Item, RequestResolution, RequestResolutionOutcome, ThreadRequest, ToolKind, ToolStatus,
};
use huntaway_threads::NewEvent;
use huntaway_threads::model::{ItemMeta, ItemMetas};
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Map, Value};

use super::lines::ToolResultBlock;
use super::subagents::Subagent;
use crate::json::str_field;

/// A tool call so far.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub item: String,
    /// The agent's id for it (the item's, but for a second call with one id).
    pub call_id: String,
    pub kind: ToolKind,
    pub status: ToolStatus,
    pub title: Option<String>,
    pub has_result: bool,
    pub subagent: Option<Subagent>,
    /// The model its input asks for (a subagent's).
    pub model: Option<String>,
    /// The tool_use id of the subagent call it was made in, as its line said.
    pub parent_raw: Option<String>,
    pub session: Option<String>,
    pub input: Value,
    /// Its item's metadata (a subagent's description and prompt, as its task_started says them).
    pub metadata: Option<ThreadMetadata>,
    pub subagent_task: Option<String>,
    pub shown_tasks: Vec<String>,
}

/// What a task_* line's `task_id` is about: a subagent's call, or a task another item shows (a Bash command's run).
#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    Agent(String),
    Shown,
}

/// A tool result that came before its call: given to it when it comes.
#[derive(Debug, Clone, PartialEq)]
pub struct EarlyResult {
    pub write_no: i64,
    pub at: String,
    pub block: ToolResultBlock,
    pub meta: Map<String, Value>,
    pub parent_raw: Option<String>,
    pub session: Option<String>,
}

/// A prompt for a call id the thread has, none of whose calls asked it: it waits for one with its input.
#[derive(Debug, Clone, PartialEq)]
pub struct WaitingPrompt {
    pub request: String,
    pub input: Value,
    /// It is linked to the one call with the id for now.
    pub linked: bool,
}

/// What the translator knows of a thread. [`TranslatorState::default`] is a thread with nothing in it yet
/// (`emptyState`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TranslatorState {
    /// The tool calls, by item id.
    pub calls: HashMap<String, Call>,
    /// The items of the calls with each tool_use id, in order.
    pub by_call: HashMap<String, Vec<String>>,
    /// Claude's task ids (task_started) and what they are.
    pub jobs: HashMap<String, Job>,
    /// The thread's requests, as written (by the board), in the order they were first opened.
    pub requests: IndexMap<String, ThreadRequest>,
    /// By parent ("" for the main conversation), the latest item if it is a compaction, which a summary goes into.
    pub compaction: HashMap<String, String>,
    /// The session the agent's lines were last in.
    pub session: Option<String>,
    /// What the main conversation's latest assistant message said since the turn started.
    pub last_text: Option<String>,
    /// Results that came before their call, by its id. Held in memory only: a rebuilt state has none.
    pub early: HashMap<String, Vec<EarlyResult>>,
    /// Prompts waiting for a call with their id and input, by the id. Held in memory only, as `early`.
    pub waiting_prompts: HashMap<String, Vec<WaitingPrompt>>,
}

/// Why a line made less than it might have. Worth a debug log, nothing more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TranslateWarning {
    pub code: String,
    pub text: String,
}

/// Whether two sessions can be the same one: they are, or one isn't known.
pub fn same_session(a: Option<&str>, b: Option<&str>) -> bool {
    a.is_none() || b.is_none() || a == b
}

/// A call's meta: what the board keeps of it beside its item.
pub fn call_meta(c: &Call) -> ItemMeta {
    ItemMeta {
        call_id: (c.call_id != c.item).then(|| c.call_id.clone()),
        session: c.session.clone(),
        subagent_task: c.subagent_task.clone(),
        shown_tasks: (!c.shown_tasks.is_empty()).then(|| c.shown_tasks.clone()),
        ..ItemMeta::default()
    }
}

/// One step's working copy of the state, and what the step makes.
#[derive(Debug, Clone)]
pub struct Draft {
    pub s: TranslatorState,
    pub events: Vec<NewEvent>,
    pub metas: ItemMetas,
    pub warnings: Vec<TranslateWarning>,
}

impl Draft {
    pub fn new(state: &TranslatorState) -> Draft {
        Draft {
            s: state.clone(),
            events: vec![],
            metas: ItemMetas::new(),
            warnings: vec![],
        }
    }

    pub fn warn(&mut self, code: &str, text: impl Into<String>) {
        self.warnings.push(TranslateWarning {
            code: code.into(),
            text: text.into(),
        });
    }

    /// Item `item` is added at the end: it is the latest of its conversation, a compaction or not.
    pub fn note_item(&mut self, item: &Item) {
        let parent = item.parent_id().unwrap_or("").to_owned();
        if matches!(item, Item::Compaction(_)) {
            self.s.compaction.insert(parent, item.id().to_owned());
        } else {
            self.s.compaction.remove(&parent);
        }
    }

    pub fn add(&mut self, item: Item) {
        self.note_item(&item);
        self.events.push(NewEvent::added(item));
    }

    pub fn update(&mut self, id: &str, patch: IndexMap<String, Value>) {
        self.events.push(NewEvent::updated(id, patch));
    }

    pub fn set_meta(&mut self, id: &str, meta: ItemMeta) {
        if !meta.is_empty() {
            self.metas.insert(id.to_owned(), meta);
        }
    }

    /// Opens `request`, or replaces the one with its id in place.
    pub fn open(&mut self, request: ThreadRequest) {
        self.s
            .requests
            .insert(request.id().to_owned(), request.clone());
        self.events.push(NewEvent::opened(request));
    }

    pub fn call(&self, item: &str) -> Option<&Call> {
        self.s.calls.get(item)
    }

    pub fn calls_with(&self, call_id: &str) -> Vec<Call> {
        self.s
            .by_call
            .get(call_id)
            .map(|ids| ids.iter().filter_map(|id| self.call(id).cloned()).collect())
            .unwrap_or_default()
    }

    /// Call `c` as it is now, added if it is new. Its meta is the step's if it changed.
    pub fn put_call(&mut self, c: Call) {
        let was = self.s.calls.get(&c.item).map(call_meta);
        if was.is_none() {
            self.s
                .by_call
                .entry(c.call_id.clone())
                .or_default()
                .push(c.item.clone());
        }
        let meta = call_meta(&c);
        let item = c.item.clone();
        self.s.calls.insert(item.clone(), c);
        if was.unwrap_or_default() != meta {
            self.set_meta(&item, meta);
        }
    }

    pub fn set_job(&mut self, task: &str, job: Job) {
        self.s.jobs.insert(task.to_owned(), job);
    }

    /// Whether the call's prompt was denied (or its plan sent back), so its error result is a denial.
    pub fn denied(&self, item: &str) -> bool {
        self.s.requests.values().any(|r| {
            r.tool_call_id() == Some(item)
                && !matches!(r, ThreadRequest::Question(_))
                && r.resolution()
                    .is_some_and(|x| x.outcome == RequestResolutionOutcome::Deny)
        })
    }

    /// The item of the call that made the subagent `c` is in, for a request's `parent_id`.
    pub fn parent_of(&self, c: &Call) -> Option<String> {
        let raw = c.parent_raw.as_ref()?;
        Some(
            self.calls_with(raw)
                .into_iter()
                .find(|x| same_session(x.session.as_deref(), c.session.as_deref()))
                .map_or_else(|| raw.clone(), |x| x.item),
        )
    }
}

/// A subagent state as the protocol's struct has it, as a JSON object.
pub fn subagent_map(s: &impl Serialize) -> Option<Subagent> {
    match serde_json::to_value(s) {
        Ok(Value::Object(o)) => Some(o),
        _ => None,
    }
}

// ---------- what the board writes, and rebuilding from the store ----------

/// What a stored item and its meta say of the state.
fn know(d: &mut Draft, item: &Item, meta: Option<&ItemMeta>) {
    d.note_item(item);
    if matches!(item, Item::UserMessage(_)) {
        d.s.last_text = None;
    }
    let Item::ToolCall(t) = item else {
        return;
    };
    let parent = t.parent_id.as_deref().and_then(|p| d.call(p)).cloned();
    let c = Call {
        item: t.id.clone(),
        call_id: meta
            .and_then(|m| m.call_id.clone())
            .unwrap_or_else(|| t.id.clone()),
        kind: t.kind,
        status: t.status,
        title: t.title.clone(),
        has_result: t.result.is_some(),
        subagent: t.subagent.as_ref().and_then(subagent_map),
        model: str_field(&t.input, "model").map(str::to_owned),
        parent_raw: match parent {
            Some(p) => Some(p.call_id),
            None => t.parent_id.clone(),
        },
        session: meta.and_then(|m| m.session.clone()),
        input: t.input.clone(),
        metadata: t.metadata.clone(),
        subagent_task: meta.and_then(|m| m.subagent_task.clone()),
        shown_tasks: meta.and_then(|m| m.shown_tasks.clone()).unwrap_or_default(),
    };
    d.put_call(c);
    if let Some(session) = meta.and_then(|m| m.session.clone()) {
        d.s.session = Some(session);
    }
    if let Some(task) = meta.and_then(|m| m.subagent_task.as_deref()) {
        d.set_job(task, Job::Agent(t.id.clone()));
    }
    for job in meta.and_then(|m| m.shown_tasks.as_deref()).unwrap_or(&[]) {
        d.set_job(job, Job::Shown);
    }
}

fn resolved(d: &mut Draft, id: &str, resolution: &RequestResolution) {
    if let Some(r) = d.s.requests.get_mut(id) {
        r.set_resolution(Some(resolution.clone()));
    }
}

/// The state after events the board wrote into the thread itself (the user's messages, notices, requests and their
/// answers): a user message starts what a turn says afresh, any item ends a compaction's claim to the summary, and
/// requests are what links prompts to calls and makes a denied call's error a denial.
pub fn observe(state: &TranslatorState, events: &[NewEvent], metas: &ItemMetas) -> TranslatorState {
    let mut d = Draft::new(state);
    for e in events {
        match e {
            NewEvent::ItemAdded { item } => know(&mut d, item, metas.get(item.id())),
            NewEvent::RequestOpened { request } => {
                d.s.requests
                    .insert(request.id().to_owned(), request.clone());
            }
            NewEvent::RequestResolved {
                request_id,
                resolution,
            } => resolved(&mut d, request_id, resolution),
            NewEvent::ItemUpdated { .. } => {}
        }
    }
    d.s
}

/// The `legacy:<n>` write number an item id carries (`/^legacy:(\d+)/`).
fn write_of(id: &str) -> Option<u64> {
    let rest = id.strip_prefix("legacy:")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    // `Number` of a long run of digits is a float; compare long ones as text.
    digits.parse().ok().or(Some(u64::MAX))
}

/// The state that goes on from a thread's stored items (in order), requests and metas. What a live state held for
/// lines that had not found their call yet is not in the store, so a rebuilt state does not have it.
pub fn state_from_items(
    items: &[Item],
    requests: &[ThreadRequest],
    meta: impl Fn(&str) -> Option<ItemMeta>,
) -> TranslatorState {
    let mut base = TranslatorState::default();
    for r in requests {
        base.requests.insert(r.id().to_owned(), r.clone());
    }
    let mut d = Draft::new(&base);
    for item in items {
        let m = meta(item.id());
        know(&mut d, item, m.as_ref());
    }
    // What the latest turn has said so far: its latest main assistant message with text, all of that message's blocks.
    let mut last_text = None;
    let ends = |i: &Item| matches!(i, Item::UserMessage(_) | Item::TurnResult(_));
    for i in (0..items.len()).rev() {
        let item = &items[i];
        if ends(item) {
            break;
        }
        let Item::AssistantMessage(m) = item else {
            continue;
        };
        if m.parent_id.is_some() {
            continue;
        }
        let write = write_of(&m.id);
        let mut texts: Vec<&str> = vec![];
        for it in items[..=i].iter().rev() {
            if ends(it) {
                break;
            }
            if let Item::AssistantMessage(a) = it
                && a.parent_id.is_none()
                && write.is_some()
                && write_of(&a.id) == write
            {
                texts.insert(0, &a.text);
            }
        }
        last_text = Some(if texts.is_empty() {
            m.text.clone()
        } else {
            texts.join("\n")
        });
        break;
    }
    TranslatorState { last_text, ..d.s }
}

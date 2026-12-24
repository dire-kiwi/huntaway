//! What a thread's lines are read against: its tool calls, its subagents' tasks and its requests. It is made again from the
//! thread when it isn't at hand.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use super::tools::string;
use crate::threads::store::{Meta, Metas, Written, text, write_no_of};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Call {
    pub item: String,
    pub call_id: String,
    pub kind: String,
    pub status: String,
    pub title: Option<String>,
    pub has_result: bool,
    pub subagent: Option<Value>,
    pub model: Option<String>,
    /// The call it was made inside of, in Claude Code's words.
    pub parent_raw: Option<String>,
    pub session: Option<String>,
    pub input: Value,
    pub metadata: Option<Value>,
    pub subagent_task: Option<String>,
    pub shown_tasks: Vec<String>,
}
impl Call {
    fn meta(&self) -> Meta {
        Meta {
            call_id: (self.call_id != self.item).then(|| self.call_id.clone()),
            session: self.session.clone(),
            subagent_task: self.subagent_task.clone(),
            shown_tasks: (!self.shown_tasks.is_empty()).then(|| self.shown_tasks.clone()),
            ..Meta::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    /// A subagent's: the item of the call that started it.
    Agent(String),
    /// Something the thread shows another way.
    Shown,
}

/// A result that came before its call did.
#[derive(Clone, Debug)]
pub struct Early {
    pub at: String,
    pub block: Value,
    pub about: Value,
    pub parent_raw: Option<String>,
    pub session: Option<String>,
}

/// A prompt whose call isn't here yet.
#[derive(Clone, Debug)]
pub struct WaitingPrompt {
    pub request: String,
    pub input: Value,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub calls: HashMap<String, Call>,
    by_call: HashMap<String, Vec<String>>,
    pub jobs: HashMap<String, Job>,
    pub requests: BTreeMap<String, Value>,
    /// Each subagent's last item when that is a compaction, whose summary comes after it.
    pub compaction: HashMap<String, String>,
    pub session: Option<String>,
    pub last_text: Option<String>,
    pub early: HashMap<String, Vec<Early>>,
    pub waiting_prompts: HashMap<String, Vec<WaitingPrompt>>,
}

pub fn same_session(a: Option<&str>, b: Option<&str>) -> bool {
    a.is_none() || b.is_none() || a == b
}

impl State {
    pub fn note_item(&mut self, item: &Value) {
        let parent = text(item, "parent_id").to_owned();
        if text(item, "type") == "compaction" {
            self.compaction.insert(parent, text(item, "id").to_owned());
        } else {
            self.compaction.remove(&parent);
        }
    }

    pub fn calls_with(&self, call_id: &str) -> Vec<&Call> {
        self.by_call.get(call_id).into_iter().flatten().filter_map(|id| self.calls.get(id)).collect()
    }

    /// Keeps a call; answers what the board knows of it when that changed.
    pub fn put_call(&mut self, call: Call) -> Option<Meta> {
        let meta = call.meta();
        let before = self.calls.get(&call.item).map(Call::meta);
        if before.is_none() {
            self.by_call.entry(call.call_id.clone()).or_default().push(call.item.clone());
        }
        self.calls.insert(call.item.clone(), call);
        (before.unwrap_or_default() != meta).then_some(meta)
    }

    pub fn denied(&self, item: &str) -> bool {
        self.requests.values().any(|r| r["tool_call_id"] == item && r["type"] != "question" && r["resolution"]["outcome"] == "deny")
    }

    pub fn parent_of(&self, call: &Call) -> Option<String> {
        let raw = call.parent_raw.as_deref()?;
        let found = self.calls_with(raw).into_iter().find(|x| same_session(x.session.as_deref(), call.session.as_deref()));
        Some(found.map_or_else(|| raw.to_owned(), |c| c.item.clone()))
    }

    fn know(&mut self, item: &Value, meta: Option<&Meta>) {
        self.note_item(item);
        match text(item, "type") {
            "user_message" => self.last_text = None,
            "tool_call" => {
                let id = text(item, "id").to_owned();
                let parent = item["parent_id"].as_str();
                let given = meta.cloned().unwrap_or_default();
                self.put_call(Call {
                    call_id: given.call_id.unwrap_or_else(|| id.clone()),
                    kind: text(item, "kind").to_owned(),
                    status: text(item, "status").to_owned(),
                    title: item["title"].as_str().map(str::to_owned),
                    has_result: item.get("result").is_some(),
                    subagent: item.get("subagent").cloned(),
                    model: string(&item["input"], "model"),
                    parent_raw: parent.map(|p| self.calls.get(p).map_or_else(|| p.to_owned(), |c| c.call_id.clone())),
                    session: given.session.clone(),
                    input: item["input"].clone(),
                    metadata: item.get("metadata").cloned(),
                    subagent_task: given.subagent_task.clone(),
                    shown_tasks: given.shown_tasks.clone().unwrap_or_default(),
                    item: id.clone(),
                });
                if given.session.is_some() {
                    self.session = given.session;
                }
                if let Some(task) = given.subagent_task {
                    self.jobs.insert(task, Job::Agent(id));
                }
                for job in given.shown_tasks.unwrap_or_default() {
                    self.jobs.insert(job, Job::Shown);
                }
            }
            _ => {}
        }
    }

    /// Takes in what others wrote to the thread.
    pub fn observe<'a>(&mut self, events: impl IntoIterator<Item = &'a Value>, metas: &Metas) {
        for e in events {
            match text(e, "type") {
                "item.added" => self.know(&e["item"], metas.get(text(&e["item"], "id"))),
                "request.opened" => {
                    self.requests.insert(text(&e["request"], "id").to_owned(), e["request"].clone());
                }
                "request.resolved" => {
                    if let Some(r) = self.requests.get_mut(text(e, "request_id")) {
                        r["resolution"] = e["resolution"].clone();
                    }
                }
                _ => {}
            }
        }
    }

    pub fn from_items<'a>(items: &[(&'a Value, Option<&'a Meta>)], requests: impl IntoIterator<Item = Value>) -> Self {
        let mut state = Self { requests: requests.into_iter().map(|r| (text(&r, "id").to_owned(), r)).collect(), ..Self::default() };
        for (item, meta) in items {
            state.know(item, *meta);
        }
        state.last_text = last_text(items.iter().map(|(i, _)| *i).rev());
        state
    }
}

/// What the agent said last in the turn that is going.
fn last_text<'a>(newest_first: impl Iterator<Item = &'a Value>) -> Option<String> {
    let turn: Vec<&Value> = newest_first.take_while(|i| !matches!(text(i, "type"), "user_message" | "turn_result")).collect();
    let own = |i: &&&Value| text(i, "type") == "assistant_message" && i["parent_id"].is_null();
    let last = turn.iter().find(own)?;
    let Some(write) = write_no_of(text(last, "id")) else { return Some(text(last, "text").to_owned()) };
    let texts: Vec<&str> = turn.iter().filter(own).filter(|i| write_no_of(text(i, "id")) == Some(write)).map(|i| text(i, "text")).collect();
    Some(texts.into_iter().rev().collect::<Vec<_>>().join("\n"))
}

/// A line being taken in: what it changes, and what it writes.
pub struct Draft<'a> {
    pub s: &'a mut State,
    pub written: Written,
    pub warnings: Vec<(&'static str, String)>,
}
impl<'a> Draft<'a> {
    pub fn new(s: &'a mut State) -> Self {
        Self { s, written: Written::default(), warnings: vec![] }
    }
    pub fn warn(&mut self, code: &'static str, text: String) {
        self.warnings.push((code, text));
    }
    pub fn add(&mut self, item: Value) {
        self.s.note_item(&item);
        self.written.add(item);
    }
    pub fn set_meta(&mut self, id: &str, meta: Meta) {
        if meta != Meta::default() {
            self.written.metas.insert(id.to_owned(), meta);
        }
    }
    pub fn open(&mut self, request: Value) {
        self.s.requests.insert(text(&request, "id").to_owned(), request.clone());
        self.written.events.push(serde_json::json!({"type": "request.opened", "request": request}));
    }
    pub fn put_call(&mut self, call: Call) {
        let item = call.item.clone();
        if let Some(meta) = self.s.put_call(call) {
            self.set_meta(&item, meta);
        }
    }
    pub fn call(&self, item: &str) -> Option<Call> {
        self.s.calls.get(item).cloned()
    }
    pub fn calls_with(&self, call_id: &str) -> Vec<Call> {
        self.s.calls_with(call_id).into_iter().cloned().collect()
    }
}

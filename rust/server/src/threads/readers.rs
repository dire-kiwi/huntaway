//! What the board reads out of a thread: what its agent said last, what the user answered, which tools it called.

use std::collections::VecDeque;

use rusqlite::Connection;
use serde_json::{Value, json};

use super::store::{self, Entry, Meta, Scan, text, write_no_of};
use crate::error::Res;

const SAID: &[&str] = &["user_message", "assistant_message", "turn_result", "notice"];
const FIRST_READ: i64 = 64;

/// The id a tool call has in its agent's words.
pub fn call_id(e: &Entry) -> &str {
    e.meta.call_id.as_deref().unwrap_or_else(|| e.id())
}

/// A tool's name as Claude Code has it.
pub fn tool_name(call: &Value) -> String {
    let name = text(call, "name");
    match call["server"].as_str() {
        _ if text(call, "kind") == "app" => format!("mcp__app__{name}"),
        Some(server) => format!("mcp__{server}__{name}"),
        None => name.to_owned(),
    }
}

/// A message to an agent: its text, and who it is from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UserMessage {
    pub text: String,
    pub meta: Meta,
}
impl UserMessage {
    /// What of it is the user's.
    pub fn users(&self) -> Option<&str> {
        if self.meta.auto || self.meta.from_agent {
            return None;
        }
        Some(self.meta.user_text.as_deref().unwrap_or(&self.text).trim()).filter(|t| !t.is_empty())
    }
}
fn message(e: &Entry) -> Option<UserMessage> {
    (e.kind() == "user_message").then(|| UserMessage { text: text(&e.item, "text").to_owned(), meta: e.meta.clone() })
}
fn users_text(e: &Entry) -> Option<String> {
    message(e).as_ref().and_then(UserMessage::users).map(str::to_owned)
}

#[derive(Clone, Debug, PartialEq)]
enum Said {
    User { text: Option<String>, pos: i64 },
    Agent(String),
    Ended { text: Option<String>, pos: i64 },
}

/// What was said, newest first: an agent's message in several items is one.
struct Saying<'a, I> {
    entries: I,
    /// Whether turns that ended with no text count.
    ends: bool,
    agent: Option<(Option<i64>, Vec<&'a str>)>,
    next: VecDeque<Said>,
}
fn said<'a, I: Iterator<Item = &'a Entry>>(entries: I, ends: bool) -> Saying<'a, I> {
    Saying { entries, ends, agent: None, next: VecDeque::new() }
}
impl<'a, I: Iterator<Item = &'a Entry>> Iterator for Saying<'a, I> {
    type Item = Said;

    fn next(&mut self) -> Option<Said> {
        let whole = |(_, texts): (Option<i64>, Vec<&str>)| Said::Agent(texts.into_iter().rev().collect::<Vec<_>>().join("\n"));
        loop {
            if let Some(said) = self.next.pop_front() {
                return Some(said);
            }
            let Some(e) = self.entries.next() else { return self.agent.take().map(whole) };
            let item = &e.item;
            let own = e.kind() == "assistant_message" && !e.meta.from_result;
            if let Some((from, texts)) = &mut self.agent {
                let n = write_no_of(e.id());
                if own && n.is_some() && n == *from {
                    texts.push(text(item, "text"));
                    continue;
                }
                self.next.extend(self.agent.take().map(whole));
            }
            match e.kind() {
                "user_message" => self.next.push_back(Said::User { text: users_text(e), pos: e.pos }),
                "assistant_message" if own => self.agent = Some((write_no_of(e.id()), vec![text(item, "text")])),
                "turn_result" => {
                    let text = e.meta.result_text.clone().filter(|t| !t.is_empty());
                    if text.is_some() || self.ends {
                        self.next.push_back(Said::Ended { text, pos: e.pos });
                    }
                }
                "notice" => {
                    let told = text(item, "text");
                    if text(item, "level") == "error" && !matches!(text(item, "code"), "" | "routine_report") && !told.is_empty() {
                        self.next.push_back(Said::Agent(told.to_owned()));
                    }
                }
                _ => {}
            }
        }
    }
}

type Entries<'a, 'b> = &'b mut dyn Iterator<Item = &'a Entry>;

/// Reads from the newest item back, for as far as `read` takes them.
fn scan<A>(c: &Connection, task: &str, wanted: Scan<'_>, read: impl Fn(Entries<'_, '_>) -> A) -> Res<A> {
    let mut limit = FIRST_READ;
    loop {
        let rows = store::newest(c, task, wanted, limit)?;
        let mut left = rows.iter();
        let mut past = false;
        let done = read(&mut std::iter::from_fn(|| {
            let next = left.next();
            past |= next.is_none();
            next
        }));
        if !past || (rows.len() as i64) < limit {
            return Ok(done);
        }
        limit *= 4;
    }
}
fn everything_said() -> Scan<'static> {
    Scan { types: SAID, ..Scan::default() }
}

fn last_text(said: Said) -> Option<Option<String>> {
    match said {
        Said::User { .. } => None,
        Said::Agent(text) => Some(Some(text)),
        Said::Ended { text, .. } => Some(text),
    }
}
/// What the agent said last.
pub fn last_assistant_text(c: &Connection, task: &str) -> Res<Option<String>> {
    scan(c, task, everything_said(), |e| said(e, false).find_map(last_text).flatten())
}
/// What the agent said last, when nobody has said anything to it since.
pub fn said_since_asked(c: &Connection, task: &str) -> Res<Option<String>> {
    scan(c, task, everything_said(), |e| said(e, false).next().and_then(last_text).flatten())
}
/// What the agent said last in the turn that ended with this write.
pub fn said_in_turn(c: &Connection, task: &str, write_no: i64) -> Res<Option<String>> {
    let Some(end) = store::item(c, task, &store::write_id(write_no))?.filter(|e| e.kind() == "turn_result") else { return Ok(None) };
    scan(c, task, Scan { upto: Some(end.pos), ..everything_said() }, |e| {
        for s in said(e, true) {
            match s {
                Said::User { .. } => return None,
                Said::Agent(text) => return Some(text),
                Said::Ended { pos, .. } if pos != end.pos => return None,
                Said::Ended { text: None, .. } => {}
                Said::Ended { text, .. } => return text,
            }
        }
        None
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnEnd {
    Reply,
    Compact,
    Failed,
}
fn turn_end(e: &Entry) -> TurnEnd {
    if e.meta.compact {
        TurnEnd::Compact
    } else if e.item["ok"] == true && e.item["interrupted"] != true {
        TurnEnd::Reply
    } else {
        TurnEnd::Failed
    }
}
/// The write that ended the last turn, and how.
pub fn last_turn_end(c: &Connection, task: &str) -> Res<Option<(i64, TurnEnd)>> {
    let last = store::newest(c, task, Scan { types: &["turn_result"], ..Scan::default() }, 1)?.pop();
    Ok(last.and_then(|e| Some((write_no_of(e.id())?, turn_end(&e)))))
}

/// The user's messages, each with what the agent had said before it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UserReplies {
    pub replies: Vec<(Option<String>, String)>,
    /// What the agent said after the last of them.
    pub since: Option<String>,
    /// How many there are before these.
    pub earlier: usize,
}
fn replies_of(entries: Entries<'_, '_>, limit: Option<usize>) -> (UserReplies, Option<i64>) {
    let full = |n: usize| limit.is_some_and(|l| n >= l);
    let (mut replies, mut since, mut latest, mut pending, mut cut) = (vec![], None, true, None::<(i64, String)>, None);
    for s in said(entries, false) {
        match s {
            Said::User { text: None, .. } => {}
            Said::User { text: Some(text), pos } => {
                latest = false;
                if let Some((_, text)) = pending.take() {
                    replies.push((None, text));
                }
                if full(replies.len()) {
                    cut = Some(pos + 1);
                    break;
                }
                pending = Some((pos, text));
            }
            Said::Agent(text) if latest => {
                since = Some(text);
                latest = false;
            }
            Said::Agent(said) => {
                if let Some((at, text)) = pending.take() {
                    replies.push((Some(said), text));
                    if full(replies.len()) {
                        cut = Some(at);
                        break;
                    }
                }
            }
            Said::Ended { .. } => {}
        }
    }
    if let Some((_, text)) = pending {
        replies.push((None, text));
    }
    replies.reverse();
    (UserReplies { replies, since, earlier: 0 }, cut)
}
pub fn user_replies(c: &Connection, task: &str, limit: Option<usize>) -> Res<UserReplies> {
    let (mut found, cut) = scan(c, task, everything_said(), |e| replies_of(e, limit))?;
    if cut.is_some() {
        let before = Scan { types: &["user_message"], before: cut, ..Scan::default() };
        found.earlier = scan(c, task, before, |e| e.filter(|e| users_text(e).is_some()).count())?;
    }
    Ok(found)
}

fn user_wrote(e: &Entry) -> bool {
    !e.meta.auto && !e.meta.from_agent
}
pub fn user_wrote_since(c: &Connection, task: &str, since: &str) -> Res<bool> {
    scan(c, task, Scan { types: &["user_message"], after: Some(since), ..Scan::default() }, |mut e| Iterator::any(&mut e, user_wrote))
}
pub fn user_last_wrote(c: &Connection, task: &str) -> Res<Option<String>> {
    let theirs = |e: &&Entry| user_wrote(e) && !e.meta.routine;
    scan(c, task, Scan { types: &["user_message"], ..Scan::default() }, |mut e| Iterator::find(&mut e, theirs).map(|e| e.created_at.clone()))
}
pub fn user_message(c: &Connection, task: &str, write_no: i64) -> Res<Option<UserMessage>> {
    Ok(store::item(c, task, &store::write_id(write_no))?.as_ref().and_then(message))
}
pub fn last_user_message(c: &Connection, task: &str) -> Res<Option<UserMessage>> {
    Ok(store::newest(c, task, Scan { types: &["user_message"], ..Scan::default() }, 1)?.first().and_then(message))
}

/// A tool call and what came of it, in Claude Code's words.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolUse {
    pub id: String,
    pub name: String,
    pub input: Value,
    /// What it answered, and whether that is an error.
    pub result: Option<(String, bool)>,
}
fn tool_use(e: &Entry) -> ToolUse {
    let result = e.item["result"]["content"].as_str().map(|t| (t.to_owned(), text(&e.item, "status") != "completed"));
    ToolUse { id: call_id(e).to_owned(), name: tool_name(&e.item), input: e.item["input"].clone(), result }
}
impl ToolUse {
    pub fn blocks(&self) -> (Value, Option<Value>) {
        let call = json!({"type": "tool_use", "id": self.id, "name": self.name, "input": self.input});
        (call, self.result.as_ref().map(|(content, error)| json!({"type": "tool_result", "tool_use_id": self.id, "content": content, "is_error": error})))
    }
}
pub fn tool_calls_since(c: &Connection, task: &str, since: Option<&str>) -> Res<Vec<ToolUse>> {
    Ok(store::tool_calls_since(c, task, since)?.iter().map(tool_use).collect())
}
fn call_with(c: &Connection, task: &str, id: &str, ok: impl Fn(&Value) -> bool) -> Res<Option<ToolUse>> {
    let calls = Scan { types: &["tool_call"], id: Some(id), ..Scan::default() };
    scan(c, task, calls, |mut e| Iterator::find(&mut e, |e| call_id(e) == id && ok(&e.item)).map(tool_use))
}
pub fn tool_call(c: &Connection, task: &str, id: &str) -> Res<Option<ToolUse>> {
    call_with(c, task, id, |_| true)
}
/// The call that started a subagent, by its own id or its task's.
pub fn subagent_call(c: &Connection, task: &str, call: Option<&str>, subagent_task: Option<&str>) -> Res<Option<String>> {
    let id = match (call, subagent_task) {
        (Some(id), _) => Some(id.to_owned()),
        (None, Some(of)) => {
            let started = Scan { types: &["tool_call"], subagent_task: Some(of), ..Scan::default() };
            store::newest(c, task, started, 1)?.first().map(|e| call_id(e).to_owned())
        }
        (None, None) => None,
    };
    let Some(id) = id else { return Ok(None) };
    Ok(call_with(c, task, &id, |t| matches!(tool_name(t).as_str(), "Agent" | "Task"))?.map(|_| id))
}

pub fn user_messages_between(c: &Connection, profile: &str, from: &str, to: &str) -> Res<Vec<(String, String, UserMessage)>> {
    let rows = store::user_messages_between(c, profile, from, to)?;
    Ok(rows.iter().filter_map(|(task, e)| Some((e.created_at.clone(), task.clone(), message(e)?))).collect())
}
/// The board's open questions in a thread, each with the write that asked it.
pub fn open_questions(c: &Connection, task: &str) -> Res<Vec<(i64, Value)>> {
    let own = |r: Value| {
        let id = text(&r, "id");
        write_no_of(id).filter(|n| store::write_id(*n) == id).map(|n| (n, r.clone()))
    };
    Ok(store::open_questions(c, task)?.into_iter().filter_map(own).collect())
}

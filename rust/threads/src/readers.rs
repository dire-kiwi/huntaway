//! The board's readers of a task's thread (ThreadReaders.ts; inventory 08, section 3.8): what review, summaries,
//! titles, the wait tool, pull-request watching, `last_message`, prompts, checkpoints, Telegram and analytics read of a
//! thread, each with its old meaning. They read items in place, newest first, and only the item types they need (tool
//! results are most of a thread). Who sent a user message is in its meta (`auto`, `from_agent`, `user_text`…), a
//! turn's result text is its turn result's `result_text`, a subagent's id is its call's `subagent_task`, the agent's
//! API errors are error notices with a `code`, and an item a write made names it in its id (`legacy:<n>[:<block>]`)
//! and its `write_no`. The scans are pure functions of the entries, newest first ([`said`] and the `*_of` functions),
//! below the service, which feeds them as many as they read.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::Arc;

use huntaway_platform::db::Db;
use huntaway_protocol::thread::{
    Item, Notice, NoticeLevel, QuestionRequest, ThreadRequest, ToolCall, ToolKind, ToolStatus,
};
use huntaway_store::rows::thread as rows;
use serde_json::{Value, json};

use crate::model::{Entry, WriteNo, write_no_of};
use crate::store::{self, Scan};

pub type Result<T> = huntaway_store::Result<T>;

/// How a turn ended: `Reply`, as it should; `Compact`, a compaction's end, which answers nothing; `Failed`, an error,
/// the usage limit, or stopped part way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnEnd {
    Reply,
    Compact,
    Failed,
}

/// The user's own messages, each with what the agent said last before it (None for nothing).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UserReplies {
    /// Oldest first: `(what the agent said before, what the user wrote)`.
    pub replies: Vec<(Option<String>, String)>,
    /// What the agent has said since the latest of them.
    pub since: Option<String>,
    /// How many of the user's messages a limit left out.
    pub earlier: usize,
}

/// A user message as the readers give it: its text, and what the board knows of who sent it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UserMessageData {
    pub text: String,
    pub auto: Option<bool>,
    pub from_agent: Option<bool>,
    pub user_text: Option<String>,
    pub start: Option<bool>,
    pub routine: Option<bool>,
    pub review_round: Option<f64>,
}

/// A tool call as Claude's `tool_use` block has it, with its `tool_result` once it has one (as their JSON).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolUseRecord {
    pub call: Value,
    pub result: Option<Value>,
}

/// A board question still waiting for its answer (`legacy:<n>`), with the write that asked it.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenQuestion {
    pub write_no: WriteNo,
    pub request: QuestionRequest,
}

// ---- the pure part --------------------------------------------------------------------------------------------

/// What was said: user messages, the agent's messages, turns' results and notices (not tool calls, the bulk of a
/// thread).
pub const SAID: &[&str] = &["user_message", "assistant_message", "turn_result", "notice"];

/// The harness's id for a tool call: its item's, but for a second call with one id (whose item is `legacy:…`).
pub fn call_id_of(e: &Entry) -> &str {
    e.meta.call_id.as_deref().unwrap_or(e.item.id())
}

/// A tool's name as the harness gave it (`mcp__<server>__<tool>` for an MCP tool), from its item's fields.
pub fn tool_name(t: &ToolCall) -> String {
    if t.kind == ToolKind::App {
        return format!("mcp__app__{}", t.name);
    }
    match &t.server {
        Some(s) => format!("mcp__{s}__{}", t.name),
        None => t.name.clone(),
    }
}

/// A user message as the readers give it.
pub fn user_data(e: &Entry) -> UserMessageData {
    let m = &e.meta;
    UserMessageData {
        text: match &e.item {
            Item::UserMessage(u) => u.text.clone(),
            _ => String::new(),
        },
        auto: m.auto,
        from_agent: m.from_agent,
        user_text: m.user_text.clone(),
        start: m.start,
        routine: m.routine,
        review_round: m.review_round,
    }
}

/// JavaScript's `trim` (its whitespace is Unicode's White_Space, and the BOM).
fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// The user's own words in a user message, trimmed: not the board's messages, nor other agents'. None for none.
pub fn users_text(e: &Entry) -> Option<String> {
    let Item::UserMessage(u) = &e.item else {
        return None;
    };
    if e.meta.auto == Some(true) || e.meta.from_agent == Some(true) {
        return None;
    }
    let text = js_trim(e.meta.user_text.as_deref().unwrap_or(&u.text));
    (!text.is_empty()).then(|| text.to_owned())
}

/// Something said, as [`said`] sees it.
#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    /// A user message (anyone's), with the user's own words if they wrote it.
    User { text: Option<String>, pos: i64 },
    /// One of the agent's messages (a message's text blocks, joined by newlines), or an API error in its place.
    Agent { text: String },
    /// What a turn's result said: None if it said nothing, which only `ends` gives.
    Ended { text: Option<String>, pos: i64 },
}

/// What was said, newest first, from entries of [`SAID`] types newest first ([`said`]).
pub struct SaidIter<I> {
    entries: I,
    ends: bool,
    /// The agent's message being joined: its write and its texts, newest first.
    agent: Option<(Option<WriteNo>, Vec<String>)>,
    queue: VecDeque<Said>,
    done: bool,
}

/// What was said, newest first, from entries of [`SAID`] types newest first. The text blocks of one of the agent's
/// messages are items of their own (`legacy:<n>:<block>`), which come together: they are joined, as the message had
/// them. A result's text that no message said (a `from_result` assistant message) is left to its turn result. With
/// `ends`, every turn's end is given, those whose result said nothing too.
pub fn said<'a, I: IntoIterator<Item = &'a Entry>>(
    entries: I,
    ends: bool,
) -> SaidIter<I::IntoIter> {
    SaidIter {
        entries: entries.into_iter(),
        ends,
        agent: None,
        queue: VecDeque::new(),
        done: false,
    }
}

fn joined(mut texts: Vec<String>) -> Said {
    texts.reverse();
    Said::Agent {
        text: texts.join("\n"),
    }
}

impl<'a, I: Iterator<Item = &'a Entry>> Iterator for SaidIter<I> {
    type Item = Said;

    fn next(&mut self) -> Option<Said> {
        loop {
            if let Some(s) = self.queue.pop_front() {
                return Some(s);
            }
            if self.done {
                return None;
            }
            let Some(e) = self.entries.next() else {
                self.done = true;
                return self.agent.take().map(|(_, texts)| joined(texts));
            };
            let item = &e.item;
            let from_result = e.meta.from_result == Some(true);
            if let Some((message, texts)) = &mut self.agent {
                let m = write_no_of(item.id());
                if let Item::AssistantMessage(a) = item
                    && !from_result
                    && m.is_some()
                    && m == *message
                {
                    texts.push(a.text.clone());
                    continue;
                }
                if let Some((_, texts)) = self.agent.take() {
                    self.queue.push_back(joined(texts));
                }
            }
            match item {
                Item::UserMessage(_) => self.queue.push_back(Said::User {
                    text: users_text(e),
                    pos: e.pos,
                }),
                Item::AssistantMessage(a) => {
                    if !from_result {
                        self.agent = Some((write_no_of(&a.id), vec![a.text.clone()]));
                    }
                }
                Item::TurnResult(_) => {
                    let text = e.meta.result_text.clone().unwrap_or_default();
                    if !text.is_empty() || self.ends {
                        self.queue.push_back(Said::Ended {
                            text: (!text.is_empty()).then_some(text),
                            pos: e.pos,
                        });
                    }
                }
                // The agent's API errors (a usage limit, say), which it gives as its text, have a code; the board's
                // own events have none, and an interrupt's is info. A routine's report (a failed run's is an error)
                // is the board's.
                Item::Notice(n) => {
                    if n.level == NoticeLevel::Error
                        && n.code.as_deref().is_some_and(|c| c != "routine_report")
                        && !n.text.is_empty()
                    {
                        self.queue.push_back(Said::Agent {
                            text: n.text.clone(),
                        });
                    }
                }
                // Not said: not scanned either.
                Item::Reasoning(_) | Item::ToolCall(_) | Item::Compaction(_) => {}
            }
        }
    }
}

/// `last_assistant_text` of entries of [`SAID`] types, newest first.
pub fn last_assistant_text_of<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Option<String> {
    said(entries, false).find_map(|s| match s {
        Said::Agent { text } => Some(Some(text)),
        Said::Ended { text, .. } => Some(text),
        Said::User { .. } => None,
    })?
}

/// `said_since_asked` of entries of [`SAID`] types, newest first.
pub fn said_since_asked_of<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Option<String> {
    match said(entries, false).next()? {
        Said::User { .. } => None,
        Said::Agent { text } => Some(text),
        Said::Ended { text, .. } => text,
    }
}

/// `said_in_turn` of entries of [`SAID`] types at or before the turn's end (at `end`), newest first.
pub fn said_in_turn_of<'a>(
    entries: impl IntoIterator<Item = &'a Entry>,
    end: i64,
) -> Option<String> {
    for s in said(entries, true) {
        match s {
            Said::User { .. } => return None,
            Said::Agent { text } => return Some(text),
            Said::Ended { text, pos } => {
                // The turn before's end.
                if pos != end {
                    return None;
                }
                if text.is_some() {
                    return text;
                }
            }
        }
    }
    None
}

/// How the turn that `e` (a turn result) ended went.
pub fn turn_end_of(e: &Entry) -> TurnEnd {
    if e.meta.compact == Some(true) {
        return TurnEnd::Compact;
    }
    match &e.item {
        Item::TurnResult(t) if t.ok && t.interrupted != Some(true) => TurnEnd::Reply,
        _ => TurnEnd::Failed,
    }
}

/// `user_replies` of entries of [`SAID`] types, newest first, but for `earlier`: also gives where a limit cut them
/// (the replies before this position were left out), for the caller to count.
pub fn user_replies_of<'a>(
    entries: impl IntoIterator<Item = &'a Entry>,
    limit: Option<usize>,
) -> (UserReplies, Option<i64>) {
    let mut replies: Vec<(Option<String>, String)> = Vec::new();
    let mut since = None;
    // Nothing from the user yet (going back), so what the agent says is what it said `since`.
    let mut latest = true;
    // The reply found last (its position and text), until what the agent said before it is.
    let mut pending: Option<(i64, String)> = None;
    // Where a limit cut them.
    let mut cut = None;
    for s in said(entries, false) {
        match s {
            Said::User { text, pos } => {
                let Some(text) = text else { continue };
                latest = false;
                // Nothing from the agent between the two.
                if let Some((_, p)) = pending.take() {
                    replies.push((None, p));
                }
                if limit.is_some_and(|l| replies.len() >= l) {
                    cut = Some(pos + 1);
                    break;
                }
                pending = Some((pos, text));
            }
            Said::Agent { text } if latest || pending.is_some() => {
                if latest {
                    since = Some(text);
                    latest = false;
                } else if let Some((at, p)) = pending.take() {
                    replies.push((Some(text), p));
                    if limit.is_some_and(|l| replies.len() >= l) {
                        cut = Some(at);
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    if let Some((_, p)) = pending {
        replies.push((None, p));
    }
    replies.reverse();
    (
        UserReplies {
            replies,
            since,
            earlier: 0,
        },
        cut,
    )
}

// ---- the service ----------------------------------------------------------------------------------------------

/// How many entries a scan reads first; it reads four times as many each time a reader wants more.
const FIRST_READ: i64 = 64;

/// Entries that say when they were read to the end.
struct Watched<'a> {
    rows: std::slice::Iter<'a, Entry>,
    past: &'a Cell<bool>,
}

impl<'a> Iterator for Watched<'a> {
    type Item = &'a Entry;

    fn next(&mut self) -> Option<&'a Entry> {
        let next = self.rows.next();
        if next.is_none() {
            self.past.set(true);
        }
        next
    }
}

/// The board's readers of a thread (inventory 08, 3.8), over the server's database.
pub struct ThreadReaders {
    db: Arc<Db>,
}

impl ThreadReaders {
    pub fn new(db: Arc<Db>) -> ThreadReaders {
        ThreadReaders { db }
    }

    /// `read` of the thread's entries matching `scan`, newest first: it is given the newest few, and as many again
    /// (and more) each time it reads past the last of them while the thread has more.
    fn scan<A>(&self, task: &str, scan: Scan<'_>, read: impl Fn(Watched<'_>) -> A) -> Result<A> {
        let mut limit = FIRST_READ;
        loop {
            let rows = self.db.read(|c| {
                store::newest(
                    c,
                    task,
                    &Scan {
                        limit,
                        ..scan.clone()
                    },
                )
            })?;
            let past = Cell::new(false);
            let result = read(Watched {
                rows: rows.iter(),
                past: &past,
            });
            if !past.get() || (rows.len() as i64) < limit {
                return Ok(result);
            }
            limit *= 4;
        }
    }

    fn first(&self, task: &str, scan: Scan<'_>) -> Result<Option<Entry>> {
        Ok(self
            .db
            .read(|c| store::newest(c, task, &Scan { limit: 1, ..scan }))?
            .into_iter()
            .next())
    }

    fn of_types(types: &'static [&'static str]) -> Scan<'static> {
        Scan {
            types,
            ..Scan::default()
        }
    }

    /// The last thing the agent said: its latest message, what its latest turn's result said, or an API error in its
    /// place.
    pub fn last_assistant_text(&self, task: &str) -> Result<Option<String>> {
        self.scan(task, Self::of_types(SAID), |e| last_assistant_text_of(e))
    }

    /// What the agent said after the latest message it was sent (anyone's): None if nothing yet. Not trimmed.
    pub fn said_since_asked(&self, task: &str) -> Result<Option<String>> {
        self.scan(task, Self::of_types(SAID), |e| said_since_asked_of(e))
    }

    /// What the agent said in the turn that ended with turn result `legacy:<n>`: its result's text, or its latest
    /// message since the latest message it was sent and the turn before's end. Telegram's reply. None if there is no
    /// such end.
    pub fn said_in_turn(&self, task: &str, n: WriteNo) -> Result<Option<String>> {
        let Some(end) = self
            .db
            .read(|c| store::item(c, task, &format!("legacy:{n}")))?
        else {
            return Ok(None);
        };
        if !matches!(end.item, Item::TurnResult(_)) {
            return Ok(None);
        }
        let scan = Scan {
            types: SAID,
            upto: Some(end.pos),
            ..Scan::default()
        };
        self.scan(task, scan, |e| said_in_turn_of(e, end.pos))
    }

    /// The latest turn's end: its result's write number and how it went.
    pub fn last_turn_end(&self, task: &str) -> Result<Option<(WriteNo, TurnEnd)>> {
        let Some(e) = self.first(task, Self::of_types(&["turn_result"]))? else {
            return Ok(None);
        };
        Ok(write_no_of(e.item.id()).map(|n| (n, turn_end_of(&e))))
    }

    /// The user's own messages (the latest `limit` if given), each with what the agent said last before it.
    pub fn user_replies(&self, task: &str, limit: Option<usize>) -> Result<UserReplies> {
        let (mut replies, cut) =
            self.scan(task, Self::of_types(SAID), |e| user_replies_of(e, limit))?;
        let Some(cut) = cut else { return Ok(replies) };
        let scan = Scan {
            types: &["user_message"],
            before: Some(cut),
            ..Scan::default()
        };
        replies.earlier = self.scan(task, scan, |e| {
            e.filter(|e| users_text(e).is_some()).count()
        })?;
        Ok(replies)
    }

    /// Whether the user (not the board, not another agent) sent the agent a message after `since`.
    pub fn user_wrote_since(&self, task: &str, since: &str) -> Result<bool> {
        let scan = Scan {
            types: &["user_message"],
            after: Some(since),
            ..Scan::default()
        };
        self.scan(task, scan, |mut e| {
            e.any(|e| e.meta.auto != Some(true) && e.meta.from_agent != Some(true))
        })
    }

    /// When the user (not the board, another agent or a routine) last sent the agent a message; None if never.
    pub fn user_last_wrote(&self, task: &str) -> Result<Option<String>> {
        self.scan(task, Self::of_types(&["user_message"]), |mut e| {
            e.find(|e| {
                e.meta.auto != Some(true)
                    && e.meta.from_agent != Some(true)
                    && e.meta.routine != Some(true)
            })
            .map(|e| e.created_at.clone())
        })
    }

    /// Whether the agent was sent a message (anyone's) at or after `at`.
    pub fn user_messaged_since(&self, task: &str, at: &str) -> Result<bool> {
        self.db.read(|c| rows::user_messaged_since(c, task, at))
    }

    /// Whether the conversation has moved on since write `n` (a question's or a prompt's): a message was sent after
    /// it.
    pub fn moved_on(&self, task: &str, n: WriteNo) -> Result<bool> {
        self.db.read(|c| rows::user_message_after(c, task, n))
    }

    /// The write number of the first user message (anyone's): a rewind to before it starts afresh.
    pub fn first_user_message(&self, task: &str) -> Result<Option<WriteNo>> {
        self.db.read(|c| rows::first_user_message(c, task))
    }

    /// User message `legacy:<n>`; None if there is none.
    pub fn user_message(&self, task: &str, n: WriteNo) -> Result<Option<UserMessageData>> {
        let e = self
            .db
            .read(|c| store::item(c, task, &format!("legacy:{n}")))?;
        Ok(e.filter(|e| matches!(e.item, Item::UserMessage(_)))
            .map(|e| user_data(&e)))
    }

    /// The last message the agent was sent (anyone's); None for none.
    pub fn last_user_message(&self, task: &str) -> Result<Option<UserMessageData>> {
        Ok(self
            .first(task, Self::of_types(&["user_message"]))?
            .map(|e| user_data(&e)))
    }

    /// The tool calls made after `since` (all for None), subagents' too, oldest first, as Claude's blocks.
    pub fn tool_calls_since(&self, task: &str, since: Option<&str>) -> Result<Vec<ToolUseRecord>> {
        let entries = self.db.read(|c| store::tool_calls_since(c, task, since))?;
        Ok(entries
            .iter()
            .filter_map(|e| {
                let Item::ToolCall(t) = &e.item else {
                    return None;
                };
                let id = call_id_of(e);
                let result = t.result.as_ref().map(|r| {
                    json!({
                        "type": "tool_result",
                        "tool_use_id": id,
                        "content": r.content,
                        "is_error": t.status != ToolStatus::Completed,
                    })
                });
                Some(ToolUseRecord {
                    call: json!({"type": "tool_use", "id": id, "name": tool_name(t), "input": t.input}),
                    result,
                })
            })
            .collect())
    }

    /// The latest call with harness id `id`, if it passes `ok`.
    fn call_with_id(
        &self,
        task: &str,
        id: &str,
        ok: impl Fn(&ToolCall) -> bool,
    ) -> Result<Option<Entry>> {
        let scan = Scan {
            types: &["tool_call"],
            id: Some(id),
            ..Scan::default()
        };
        self.scan(task, scan, |mut e| {
            e.find(|e| matches!(&e.item, Item::ToolCall(t) if call_id_of(e) == id && ok(t)))
                .cloned()
        })
    }

    /// The name and input of tool call `id` (the harness's id), the latest with it.
    pub fn tool_use(&self, task: &str, id: &str) -> Result<Option<(String, Value)>> {
        Ok(self
            .call_with_id(task, id, |_| true)?
            .and_then(|e| match e.item {
                Item::ToolCall(t) => Some((tool_name(&t), t.input)),
                _ => None,
            }))
    }

    /// The Agent or Task call a subagent's lifecycle line is about: the call it names (`tool_use_id`), or the one
    /// whose subagent is its `task_id`. None for none, or for a call that is no Agent or Task (a forked skill, a
    /// background shell).
    pub fn subagent_call(
        &self,
        task: &str,
        tool_use_id: Option<&str>,
        task_id: Option<&str>,
    ) -> Result<Option<String>> {
        let id = match tool_use_id {
            Some(id) => id.to_owned(),
            None => {
                let Some(task_id) = task_id else {
                    return Ok(None);
                };
                let scan = Scan {
                    types: &["tool_call"],
                    subagent_task: Some(task_id),
                    ..Scan::default()
                };
                let Some(started) = self.first(task, scan)? else {
                    return Ok(None);
                };
                call_id_of(&started).to_owned()
            }
        };
        let call = self.call_with_id(task, &id, |t| {
            ["Agent", "Task"].contains(&tool_name(t).as_str())
        })?;
        Ok(call.map(|_| id))
    }

    /// The user messages of the profile's tasks made at `from` or later and before `to`, oldest first (prompt
    /// analytics): when, whose, and the message.
    pub fn user_messages_between(
        &self,
        profile: &str,
        from: &str,
        to: &str,
    ) -> Result<Vec<(String, String, UserMessageData)>> {
        let found = self
            .db
            .read(|c| store::user_messages_between(c, profile, from, to))?;
        Ok(found
            .into_iter()
            .map(|(task, e)| (e.created_at.clone(), task, user_data(&e)))
            .collect())
    }

    /// The board's questions (`legacy:<n>`) still waiting for an answer, oldest first.
    pub fn open_questions(&self, task: &str) -> Result<Vec<OpenQuestion>> {
        let found = self.db.read(|c| store::open_questions(c, task))?;
        Ok(found
            .into_iter()
            .filter_map(|r| {
                let n = r
                    .request
                    .id()
                    .strip_prefix("legacy:")
                    .filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|d| d.parse().ok())?;
                match r.request {
                    ThreadRequest::Question(q) => Some(OpenQuestion {
                        write_no: n,
                        request: q,
                    }),
                    _ => None,
                }
            })
            .collect())
    }

    /// Whether MCP call `call_id` has asked its question already (it is run again if a restart cuts it short).
    pub fn asked(&self, task: &str, call_id: &str) -> Result<bool> {
        self.db.read(|c| rows::asked_in(c, task, call_id))
    }

    /// The routines' reports in the assistant's thread it has not read yet, oldest first.
    pub fn unread_reports(&self, task: &str) -> Result<Vec<Notice>> {
        let entries = self.db.read(|c| store::unread_reports(c, task))?;
        Ok(entries
            .into_iter()
            .filter_map(|e| match e.item {
                Item::Notice(n) => Some(n),
                _ => None,
            })
            .collect())
    }
}

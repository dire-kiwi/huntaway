//! A task's thread as items (ThreadStore.ts; docs/plan/04-database.md, Thread tables): items and requests kept as they
//! are now, updated in place as events come, so a snapshot is a read of them; events kept a day (`KEEP_DAYS`) for
//! clients catching up after a gap; the `threads` row keeps the last seq, so numbering goes on when the log is empty.
//!
//! Every function takes the caller's connection, a [`huntaway_platform::db::Tx`] for a write (it derefs to one), and
//! runs single statements and small groups; nothing here waits. The statements are `huntaway_store::rows::thread`'s.
//! Rows are read with `huntaway_store::json_text`, as `JSON.parse` reads what the TypeScript host wrote (a cut emoji's
//! lone surrogate, deep nesting). An item that still doesn't read is a warning notice in its place, a request that
//! doesn't is left out, an event that doesn't sends the client to a fresh window, and a meta that doesn't is `{}`, as
//! `JsonColumn(ItemMeta, {})` reads it: one bad row never makes a thread unreadable.

use std::collections::{BTreeSet, HashSet};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use huntaway_protocol::thread::{
    AnyThreadEvent, Item, ItemPage, Notice, NoticeLevel, SavedEvent, ThreadRequest, patched,
};
use huntaway_store::json_text;
use huntaway_store::rows::thread as rows;
use huntaway_store::rows::thread::{ItemRow, PutItem, PutRequest, RequestRow};
use rusqlite::Connection;

use crate::NewEvent;
use crate::model::{Entry, ItemMeta, ItemMetas, StoredRequest, WriteNo};

pub use huntaway_store::rows::thread::Scan;

pub type Result<T> = huntaway_store::Result<T>;

/// How long a thread's saved events are kept: by age only (a client away longer takes a fresh window).
pub const KEEP_DAYS: i64 = 1;

/// A thread's state without its own (`Thread`, which is its task's): a whole one, or a window of its last items.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadState {
    pub items: Vec<Item>,
    pub requests: Vec<ThreadRequest>,
    pub seq: i64,
    pub start: Option<i64>,
    pub context: Option<Vec<i64>>,
}

/// `at` less the days the log keeps: the time before which a thread's events are pruned. An `at` that isn't a time is
/// given back as it is.
pub fn keep_from(at: &str) -> String {
    match DateTime::parse_from_rfc3339(at) {
        Ok(t) => (t.with_timezone(&Utc) - Duration::days(KEEP_DAYS))
            .to_rfc3339_opts(SecondsFormat::Millis, true),
        Err(_) => at.to_owned(),
    }
}

/// Now, as the board writes times (`DateTime`'s ISO form, milliseconds, `Z`).
pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn entry(row: ItemRow) -> Result<Entry> {
    let (item, unread) = match json_text::from_str(&row.data) {
        Ok(item) => (item, false),
        Err(e) => (unreadable(&row, &e), true),
    };
    Ok(Entry {
        pos: row.pos,
        item,
        unread,
        meta: row
            .meta
            .as_deref()
            .and_then(|m| json_text::from_str(m).ok())
            .unwrap_or_default(),
        write_no: row.write_no,
        created_at: row.created_at,
    })
}

/// The text of an item whose JSON doesn't read.
pub const UNREADABLE: &str = "This entry couldn't be read.";

/// An item whose JSON doesn't read even leniently ([`json_text`]): a warning notice in its place, with its id and
/// time, so the rest of its thread still reads. Its row is left as it is, by updates too ([`Entry::unread`]): the host
/// that wrote it may read it.
fn unreadable(row: &ItemRow, e: &serde_json::Error) -> Item {
    tracing::warn!(
        module = "threads",
        "thread item {} at {} doesn't read ({e}): shown as a notice",
        row.id,
        row.pos
    );
    Item::Notice(Notice {
        id: row.id.clone(),
        parent_id: None,
        created_at: Some(row.created_at.clone()),
        metadata: None,
        r#type: Default::default(),
        level: NoticeLevel::Warning,
        text: UNREADABLE.to_owned(),
        code: Some("unreadable".to_owned()),
        detail: Some(e.to_string()),
    })
}

fn entries_of(rows: Vec<ItemRow>) -> Result<Vec<Entry>> {
    rows.into_iter().map(entry).collect()
}

/// A request's row, or None (logged) for one whose JSON doesn't read: there is no card to stand in for an open
/// question or approval, and the rest of the thread does without it.
fn stored_request(row: RequestRow) -> Option<StoredRequest> {
    match json_text::from_str(&row.data) {
        Ok(request) => Some(StoredRequest {
            request,
            write_no: row.write_no,
        }),
        Err(e) => {
            tracing::warn!(
                module = "threads",
                "a thread request doesn't read ({e}): left out"
            );
            None
        }
    }
}

fn requests_of(rows: Vec<RequestRow>) -> Result<Vec<ThreadRequest>> {
    Ok(rows
        .into_iter()
        .filter_map(stored_request)
        .map(|r| r.request)
        .collect())
}

/// The next board-wide write number (`counters` row `thread_write`; the first is 1). Inside the write's transaction.
pub fn next_write_no(c: &Connection) -> Result<WriteNo> {
    rows::next_write_no(c)
}

/// The seq of the thread's last saved event; 0 for none (or no thread).
pub fn seq(c: &Connection, task: &str) -> Result<i64> {
    rows::seq(c, task)
}

pub fn item(c: &Connection, task: &str, id: &str) -> Result<Option<Entry>> {
    rows::item(c, task, id)?.map(entry).transpose()
}

pub fn request(c: &Connection, task: &str, id: &str) -> Result<Option<StoredRequest>> {
    Ok(rows::request(c, task, id)?.and_then(stored_request))
}

/// Every item, in order, with what the board knows of it: what a translator is rebuilt from.
pub fn entries(c: &Connection, task: &str) -> Result<Vec<Entry>> {
    entries_of(rows::entries(c, task)?)
}

/// Every request, oldest first: the open ones, and the resolved ones with their resolution.
pub fn requests(c: &Connection, task: &str) -> Result<Vec<ThreadRequest>> {
    requests_of(rows::all_requests(c, task)?)
}

pub fn open_requests(c: &Connection, task: &str) -> Result<Vec<ThreadRequest>> {
    requests_of(rows::open_requests(c, task)?)
}

/// Writes an item: in place if the thread has one with its id, else after its last.
fn put_item(
    c: &Connection,
    task: &str,
    value: &Item,
    at: &str,
    write_no: Option<WriteNo>,
) -> Result<()> {
    let data = serde_json::to_string(value)?;
    let created = item_time(value).unwrap_or(at);
    rows::put_item(
        c,
        task,
        PutItem {
            id: value.id(),
            kind: value.kind(),
            parent_id: value.parent_id(),
            write_no,
            data: &data,
            created_at: created,
            updated_at: at,
        },
    )
}

fn item_time(item: &Item) -> Option<&str> {
    match item {
        Item::UserMessage(i) => i.created_at.as_deref(),
        Item::AssistantMessage(i) => i.created_at.as_deref(),
        Item::Reasoning(i) => i.created_at.as_deref(),
        Item::ToolCall(i) => i.created_at.as_deref(),
        Item::Compaction(i) => i.created_at.as_deref(),
        Item::Notice(i) => i.created_at.as_deref(),
        Item::TurnResult(i) => i.created_at.as_deref(),
    }
}

fn request_kind(r: &ThreadRequest) -> &'static str {
    match r {
        ThreadRequest::Permission(_) => "permission",
        ThreadRequest::Question(_) => "question",
        ThreadRequest::Plan(_) => "plan",
    }
}

fn request_time(r: &ThreadRequest) -> Option<&str> {
    match r {
        ThreadRequest::Permission(r) => r.created_at.as_deref(),
        ThreadRequest::Question(r) => r.created_at.as_deref(),
        ThreadRequest::Plan(r) => r.created_at.as_deref(),
    }
}

/// Writes a request: in place if the thread has one with its id, else after its last.
fn put_request(
    c: &Connection,
    task: &str,
    value: &ThreadRequest,
    at: &str,
    write_no: Option<WriteNo>,
) -> Result<()> {
    let data = serde_json::to_string(value)?;
    rows::put_request(
        c,
        task,
        PutRequest {
            id: value.id(),
            kind: request_kind(value),
            tool_call_id: value.tool_call_id(),
            write_no,
            open: value.resolution().is_none(),
            data: &data,
            created_at: request_time(value).unwrap_or(at),
            updated_at: at,
        },
    )
}

/// What a saved event does to the items and requests.
fn apply(
    c: &Connection,
    task: &str,
    event: &SavedEvent,
    at: &str,
    write_no: Option<WriteNo>,
) -> Result<()> {
    match event {
        SavedEvent::ItemAdded(e) => put_item(c, task, &e.item, at, write_no),
        SavedEvent::ItemUpdated(e) => {
            let Some(found) = item(c, task, &e.item_id)? else {
                return Ok(());
            };
            if found.unread {
                tracing::warn!(
                    module = "threads",
                    "thread item {} of {task} doesn't read: an update to it is only in the log",
                    e.item_id
                );
                return Ok(());
            }
            if let Some(next) = patched(&found.item, &e.patch) {
                put_item(c, task, &next, at, write_no)?;
            }
            Ok(())
        }
        SavedEvent::RequestOpened(e) => put_request(c, task, &e.request, at, write_no),
        SavedEvent::RequestResolved(e) => {
            if let Some(found) = request(c, task, &e.request_id)? {
                let mut next = found.request;
                next.set_resolution(Some(e.resolution.clone()));
                put_request(c, task, &next, at, write_no)?;
            }
            Ok(())
        }
    }
}

/// Saves `events` for the task's thread (making its `threads` row if it has none), numbering them after its last, and
/// applies each to its items and requests in place: an item added with an id it has replaces it where it is, an
/// update to an item it lacks, or whose row doesn't read, only goes in the log. Sets the metas given, bumps the
/// thread's seq and prunes its events older than a day. Returns the events as saved. Call it inside `Db::tx` with the
/// rest of the write; the task must exist (a missing one is a foreign key's error).
pub fn append(
    c: &Connection,
    task: &str,
    events: Vec<NewEvent>,
    at: &str,
    write_no: Option<WriteNo>,
    metas: &ItemMetas,
) -> Result<Vec<SavedEvent>> {
    if events.is_empty() && metas.is_empty() {
        return Ok(vec![]);
    }
    let n = events.len() as i64;
    let mut last = rows::take_seqs(c, task, n, at)?;
    let mut saved = Vec::with_capacity(events.len());
    for e in events {
        last += 1;
        // Its thread and number are the store's, whatever it was given.
        let event = e.saved(task, last);
        let kind = NewEvent::of(&event).kind();
        rows::insert_event(c, task, last, kind, &serde_json::to_string(&event)?, at)?;
        apply(c, task, &event, at, write_no)?;
        saved.push(event);
    }
    for (id, meta) in metas {
        rows::set_meta(c, task, id, &serde_json::to_string(meta)?)?;
    }
    // The thread's events from before the log's day, without reading its log if its oldest is not.
    let from = keep_from(at);
    if let Some(oldest) = rows::oldest_event_at(c, task)?
        && oldest < from
    {
        rows::delete_events_before(c, task, &from)?;
    }
    Ok(saved)
}

// ---- windows and pages ----

/// The items below `from` with an id in `need`, and their parents however nested, in order.
fn context_of<'a>(
    c: &Connection,
    task: &str,
    need: impl IntoIterator<Item = &'a str>,
    from: i64,
) -> Result<Vec<Entry>> {
    let mut out = BTreeSet::new();
    let mut seen = HashSet::new();
    for first in need {
        let mut id = Some(first.to_owned());
        while let Some(current) = id.take() {
            if current.is_empty() || !seen.insert(current.clone()) {
                break;
            }
            let Some((pos, parent)) = rows::pos_and_parent(c, task, &current)? else {
                break;
            };
            if pos < from {
                out.insert(pos);
            }
            id = parent;
        }
    }
    let positions: Vec<i64> = out.into_iter().collect();
    entries_of(rows::at_positions(c, task, &positions)?)
}

fn indices_of(c: &Connection, task: &str, context: &[Entry]) -> Result<Vec<i64>> {
    context
        .iter()
        .map(|e| rows::index_at(c, task, e.pos))
        .collect()
}

/// The position of a request's anchor, its tool call; None if it has none or the thread lacks it.
fn anchor(c: &Connection, task: &str, r: &ThreadRequest) -> Result<Option<i64>> {
    match r.tool_call_id() {
        None => Ok(None),
        Some(id) => rows::pos_of(c, task, id),
    }
}

/// A list of ids in the order they are first given.
#[derive(Default)]
struct Need(Vec<String>, HashSet<String>);

impl Need {
    fn add(&mut self, id: &str) {
        if self.1.insert(id.to_owned()) {
            self.0.push(id.to_owned());
        }
    }

    fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }
}

/// The thread whole, or (with a `limit` it is over) the window of its last `limit` items and what they need from
/// before them, read from the tables: the contracts' `snapshotWindow` of the whole state, without reading all of it.
pub fn window(c: &Connection, task: &str, limit: Option<i64>) -> Result<ThreadState> {
    let n = rows::count(c, task)?;
    let limit = match limit {
        Some(l) if n > l => l,
        _ => {
            return Ok(ThreadState {
                items: entries(c, task)?.into_iter().map(|e| e.item).collect(),
                requests: requests(c, task)?,
                seq: seq(c, task)?,
                start: None,
                context: None,
            });
        }
    };
    let start = n - limit.max(0);
    let rows_in = entries_of(rows::slice(c, task, start, n - start)?)?;
    // What is before the window is what is below its first item's position.
    let from = rows_in.first().map(|e| e.pos).unwrap_or(i64::MAX);
    let all = requests(c, task)?;
    let mut need = Need::default();
    for r in &rows_in {
        if let Some(p) = r.item.parent_id() {
            need.add(p);
        }
    }
    for r in &all {
        if r.resolution().is_some() {
            continue;
        }
        if let Some(p) = r.parent_id() {
            need.add(p);
        }
        if let Some(t) = r.tool_call_id() {
            need.add(t);
        }
    }
    // Every subagent's call (the contracts' `snapshotWindow`): a quiet one may go on, and a client lists them all.
    for id in rows::subagent_calls_before(c, task, from)? {
        need.add(&id);
    }
    let context = context_of(c, task, need.iter(), from)?;
    let mut kept = Vec::new();
    for r in all {
        if r.resolution().is_none() {
            kept.push(r);
        } else {
            match anchor(c, task, &r)? {
                None => kept.push(r),
                Some(a) if a >= from => kept.push(r),
                Some(_) => {}
            }
        }
    }
    let indices = indices_of(c, task, &context)?;
    Ok(ThreadState {
        items: context.into_iter().chain(rows_in).map(|e| e.item).collect(),
        requests: kept,
        seq: seq(c, task)?,
        start: (start > 0).then_some(start),
        context: (start > 0 && !indices.is_empty()).then_some(indices),
    })
}

/// The items before index `before`, at most `limit`, with what they need: the contracts' `itemPage`, from the tables.
pub fn page(c: &Connection, task: &str, before: i64, limit: i64) -> Result<ItemPage> {
    let n = rows::count(c, task)?;
    let end = before.min(n).max(0);
    let start = (end - limit.max(0)).max(0);
    let rows_in = if start < end {
        entries_of(rows::slice(c, task, start, end - start)?)?
    } else {
        vec![]
    };
    let mut need = Need::default();
    for r in &rows_in {
        if let Some(p) = r.item.parent_id() {
            need.add(p);
        }
    }
    let from = rows_in.first().map(|e| e.pos).unwrap_or(i64::MAX);
    let to = rows_in.last().map(|e| e.pos).unwrap_or(-1);
    let context = context_of(c, task, need.iter(), from)?;
    let mut anchored = Vec::new();
    if !rows_in.is_empty() {
        for r in requests(c, task)? {
            if let Some(a) = anchor(c, task, &r)?
                && a >= from
                && a <= to
            {
                anchored.push(r);
            }
        }
    }
    let indices = indices_of(c, task, &context)?;
    Ok(ItemPage {
        thread_id: task.to_owned(),
        items: context.into_iter().chain(rows_in).map(|e| e.item).collect(),
        requests: anchored,
        start,
        context: indices,
        seq: seq(c, task)?,
    })
}

// ---- the log ----

/// The saved events after `after`, oldest first; none if `after` is at or past the last; None if the log no longer
/// reaches back to `after + 1` (the client takes a fresh window). An event of a type a newer build saved reads as
/// [`AnyThreadEvent::Unknown`].
pub fn events_after(c: &Connection, task: &str, after: i64) -> Result<Option<Vec<AnyThreadEvent>>> {
    let last = seq(c, task)?;
    if after >= last {
        return Ok(Some(vec![]));
    }
    let first = rows::first_event_seq(c, task)?.unwrap_or(last + 1);
    if after < first - 1 {
        return Ok(None);
    }
    // An event that doesn't read leaves the log short of `after + 1`, as if pruned: the client takes a fresh window.
    match rows::events_after(c, task, after)?
        .iter()
        .map(|d| json_text::from_str(d))
        .collect::<serde_json::Result<_>>()
    {
        Ok(events) => Ok(Some(events)),
        Err(e) => {
            tracing::warn!(
                module = "threads",
                "a saved event of {task} doesn't read ({e}): a fresh window"
            );
            Ok(None)
        }
    }
}

/// Removes every thread's events from before `before`. Returns how many went.
pub fn prune(c: &Connection, before: &str) -> Result<usize> {
    rows::prune(c, before)
}

// ---- the readers' scans ----

/// The thread's items of `scan.types`, newest first.
pub fn newest(c: &Connection, task: &str, scan: &Scan<'_>) -> Result<Vec<Entry>> {
    entries_of(rows::newest(c, task, scan)?)
}

/// The tool calls made after `after` (all of them for None), oldest first.
pub fn tool_calls_since(c: &Connection, task: &str, after: Option<&str>) -> Result<Vec<Entry>> {
    entries_of(rows::tool_calls_since(c, task, after)?)
}

/// The user messages of the profile's tasks made at `from` or later and before `to`, oldest first, with their task.
pub fn user_messages_between(
    c: &Connection,
    profile: &str,
    from: &str,
    to: &str,
) -> Result<Vec<(String, Entry)>> {
    rows::user_messages_between(c, profile, from, to)?
        .into_iter()
        .map(|(task, row)| Ok((task, entry(row)?)))
        .collect()
}

/// The open question requests, oldest first.
pub fn open_questions(c: &Connection, task: &str) -> Result<Vec<StoredRequest>> {
    Ok(rows::open_questions(c, task)?
        .into_iter()
        .filter_map(stored_request)
        .collect())
}

/// The open connection cards in the assistants' and their routines' threads, by thread.
pub fn open_connections(c: &Connection) -> Result<Vec<(String, StoredRequest)>> {
    Ok(rows::open_connections(c)?
        .into_iter()
        .filter_map(|(task, row)| Some((task, stored_request(row)?)))
        .collect())
}

/// The routines' report notices whose report is not `read`, oldest first.
pub fn unread_reports(c: &Connection, task: &str) -> Result<Vec<Entry>> {
    entries_of(rows::unread_reports(c, task)?)
}

/// A meta as the store keeps it, for a test or an import to compare.
pub fn meta_json(meta: &ItemMeta) -> String {
    serde_json::to_string(meta).unwrap_or_else(|_| "{}".into())
}

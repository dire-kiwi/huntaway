//! A thread as it is kept: its items and requests as they are now, and its last events for those who watch and come back.
//! Items, requests and events are JSON in the shape of the contract's (`packages/contracts/src/thread`).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use rusqlite::{Connection, params, params_from_iter};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::error::Res;
use crate::platform::row::Rows;
use crate::platform::time;
use crate::tasks::repo::marks;

/// How long events are kept for.
const KEEP_MS: i64 = 24 * 60 * 60 * 1000;

fn no(b: &bool) -> bool {
    !*b
}

/// What the board knows of an item that its reader is not told.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    #[serde(skip_serializing_if = "no")]
    pub auto: bool,
    #[serde(skip_serializing_if = "no")]
    pub from_agent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_text: Option<String>,
    #[serde(skip_serializing_if = "no")]
    pub start: bool,
    #[serde(skip_serializing_if = "no")]
    pub routine: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_round: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_task: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shown_tasks: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_text: Option<String>,
    #[serde(skip_serializing_if = "no")]
    pub compact: bool,
    #[serde(skip_serializing_if = "no")]
    pub from_result: bool,
}
pub type Metas = BTreeMap<String, Meta>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub pos: i64,
    pub item: Value,
    pub meta: Meta,
    pub write_no: Option<i64>,
    pub created_at: String,
}
impl Entry {
    pub fn kind(&self) -> &str {
        text(&self.item, "type")
    }
    pub fn id(&self) -> &str {
        text(&self.item, "id")
    }
}
/// An item's or an event's text of this name; nothing when it has none.
pub fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

/// What is written at once: events, and what the board knows of the items in them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Written {
    pub events: Vec<Value>,
    pub metas: Metas,
}
impl Written {
    pub fn is_empty(&self) -> bool {
        self.events.is_empty() && self.metas.is_empty()
    }
    /// Adds an item.
    pub fn add(&mut self, item: Value) {
        self.events.push(json!({"type": "item.added", "item": item}));
    }
    pub fn change(&mut self, id: &str, patch: Value) {
        self.events.push(json!({"type": "item.updated", "item_id": id, "patch": patch}));
    }
}
impl From<Vec<Value>> for Written {
    fn from(events: Vec<Value>) -> Self {
        Self { events, metas: Metas::new() }
    }
}

/// The id of what the board wrote as its nth write.
pub fn write_id(n: i64) -> String {
    format!("legacy:{n}")
}
pub fn write_no_of(id: &str) -> Option<i64> {
    let rest = id.strip_prefix("legacy:")?;
    let digits = rest.split(':').next().unwrap_or_default();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) { None } else { digits.parse().ok() }
}

#[derive(Deserialize)]
struct ItemRow {
    pos: i64,
    write_no: Option<i64>,
    created_at: String,
    data: String,
    meta: Option<Meta>,
}
fn entry(row: ItemRow) -> Res<Entry> {
    Ok(Entry { pos: row.pos, item: serde_json::from_str(&row.data)?, meta: row.meta.unwrap_or_default(), write_no: row.write_no, created_at: row.created_at })
}
fn items(c: &Connection, rest: &str, with: impl rusqlite::Params) -> Res<Vec<Entry>> {
    // `data` is asked for as text, so that the row's reader leaves it as it is.
    c.rows::<ItemRow>(&format!("SELECT pos, write_no, created_at, data, meta FROM thread_items WHERE {rest}"), with)?.into_iter().map(entry).collect()
}
fn jsons(c: &Connection, sql: &str, with: impl rusqlite::Params) -> Res<Vec<Value>> {
    c.list::<String>(sql, with)?.iter().map(|t| Ok(serde_json::from_str(t)?)).collect()
}

pub fn next_write_no(c: &Connection) -> Res<i64> {
    c.count("INSERT INTO counters (name, value) VALUES ('thread_write', 1) ON CONFLICT (name) DO UPDATE SET value = value + 1 RETURNING value", [])
}
pub fn seq(c: &Connection, task: &str) -> Res<i64> {
    c.count("SELECT seq FROM threads WHERE task_id = ?", [task])
}
pub fn item(c: &Connection, task: &str, id: &str) -> Res<Option<Entry>> {
    Ok(items(c, "task_id = ? AND id = ?", [task, id])?.pop())
}
/// The number of a thread's first message to its agent.
pub fn first_user_message(c: &Connection, task: &str) -> Res<Option<i64>> {
    c.one("SELECT MIN(write_no) FROM thread_items WHERE task_id = ? AND +type = 'user_message'", [task])
}
pub fn request(c: &Connection, task: &str, id: &str) -> Res<Option<Value>> {
    Ok(jsons(c, "SELECT data FROM thread_requests WHERE task_id = ? AND id = ?", [task, id])?.pop())
}

fn put_item(c: &Connection, task: &str, value: &Value, at: &str, write_no: Option<i64>) -> Res<()> {
    c.run(
        "INSERT INTO thread_items (task_id, id, pos, type, parent_id, write_no, data, created_at, updated_at)
          VALUES (?1, ?2, (SELECT COALESCE(MAX(pos) + 1, 0) FROM thread_items WHERE task_id = ?1), ?3, ?4, ?5, ?6, ?7, ?8)
          ON CONFLICT (task_id, id) DO UPDATE SET type = excluded.type, parent_id = excluded.parent_id, data = excluded.data, updated_at = excluded.updated_at",
        params![
            task,
            text(value, "id"),
            text(value, "type"),
            value["parent_id"].as_str(),
            write_no,
            value.to_string(),
            value["created_at"].as_str().unwrap_or(at),
            at
        ],
    )?;
    Ok(())
}

fn put_request(c: &Connection, task: &str, value: &Value, at: &str, write_no: Option<i64>) -> Res<()> {
    c.run(
        "INSERT INTO thread_requests (task_id, id, pos, type, tool_call_id, write_no, open, data, created_at, updated_at)
          VALUES (?1, ?2, (SELECT COALESCE(MAX(pos) + 1, 0) FROM thread_requests WHERE task_id = ?1), ?3, ?4, ?5, ?6, ?7, ?8, ?9)
          ON CONFLICT (task_id, id) DO UPDATE SET type = excluded.type, tool_call_id = excluded.tool_call_id, open = excluded.open, data = excluded.data,
            updated_at = excluded.updated_at",
        params![
            task,
            text(value, "id"),
            text(value, "type"),
            value["tool_call_id"].as_str(),
            write_no,
            is_open(value),
            value.to_string(),
            value["created_at"].as_str().unwrap_or(at),
            at
        ],
    )?;
    Ok(())
}
pub fn is_open(request: &Value) -> bool {
    request.get("resolution").is_none_or(Value::is_null)
}

/// An item with a patch on it: null takes a field away. Nothing when that changes nothing.
pub fn patched(item: &Value, patch: &Value) -> Option<Value> {
    let mut next = item.clone();
    let fields = next.as_object_mut()?;
    let mut changed = false;
    for (k, v) in patch.as_object().into_iter().flatten().filter(|(k, _)| *k != "id" && *k != "type") {
        if v.is_null() {
            changed |= fields.remove(k).is_some();
        } else if fields.get(k) != Some(v) {
            fields.insert(k.clone(), v.clone());
            changed = true;
        }
    }
    changed.then_some(next)
}

fn apply(c: &Connection, task: &str, event: &Value, at: &str, write_no: Option<i64>) -> Res<()> {
    match text(event, "type") {
        "item.added" => put_item(c, task, &event["item"], at, write_no),
        "item.updated" => match item(c, task, text(event, "item_id"))?.and_then(|e| patched(&e.item, &event["patch"])) {
            Some(next) => put_item(c, task, &next, at, write_no),
            None => Ok(()),
        },
        "request.opened" => put_request(c, task, &event["request"], at, write_no),
        "request.resolved" => match request(c, task, text(event, "request_id"))? {
            Some(mut found) => {
                found["resolution"] = event["resolution"].clone();
                put_request(c, task, &found, at, write_no)
            }
            None => Ok(()),
        },
        _ => Ok(()),
    }
}

pub fn keep_from(at: &str) -> String {
    time::iso(time::parse(at).unwrap_or_else(time::now_ms) - KEEP_MS)
}

/// Writes these to the thread; answers them as they were saved.
pub fn append(c: &Connection, task: &str, written: &Written, at: &str, write_no: Option<i64>) -> Res<Vec<Value>> {
    if written.is_empty() {
        return Ok(vec![]);
    }
    let n = i64::try_from(written.events.len()).unwrap_or_default();
    let mut last = c.count(
        "INSERT INTO threads (task_id, seq, created_at) VALUES (?1, ?2, ?3) ON CONFLICT (task_id) DO UPDATE SET seq = seq + ?2 RETURNING seq - ?2",
        params![task, n, at],
    )?;
    let mut saved = vec![];
    for event in &written.events {
        last += 1;
        let mut event = event.clone();
        event["thread_id"] = json!(task);
        event["seq"] = json!(last);
        c.run(
            "INSERT INTO thread_events (task_id, seq, type, data, created_at) VALUES (?, ?, ?, ?, ?)",
            params![task, last, text(&event, "type"), event.to_string(), at],
        )?;
        apply(c, task, &event, at, write_no)?;
        saved.push(event);
    }
    for (id, meta) in &written.metas {
        c.run("UPDATE thread_items SET meta = ? WHERE task_id = ? AND id = ?", params![serde_json::to_string(meta)?, task, id])?;
    }
    let from = keep_from(at);
    let first: Option<String> = c.one("SELECT created_at FROM thread_events WHERE task_id = ? ORDER BY seq LIMIT 1", [task])?;
    if first.is_some_and(|f| f < from) {
        c.run("DELETE FROM thread_events WHERE task_id = ? AND created_at < ?", [task, &from])?;
    }
    Ok(saved)
}

pub fn prune(c: &Connection, before: &str) -> Res<usize> {
    c.run("DELETE FROM thread_events WHERE created_at < ?", [before])
}

pub fn entries(c: &Connection, task: &str) -> Res<Vec<Entry>> {
    items(c, "task_id = ? ORDER BY pos", [task])
}
pub fn requests(c: &Connection, task: &str) -> Res<Vec<Value>> {
    jsons(c, "SELECT data FROM thread_requests WHERE task_id = ? ORDER BY pos", [task])
}
pub fn open_requests(c: &Connection, task: &str) -> Res<Vec<Value>> {
    jsons(c, "SELECT data FROM thread_requests WHERE task_id = ? AND open = 1 ORDER BY pos", [task])
}

fn index_at(c: &Connection, task: &str, pos: i64) -> Res<i64> {
    c.count("SELECT COUNT(*) FROM thread_items WHERE task_id = ? AND pos < ?", params![task, pos])
}
fn slice(c: &Connection, task: &str, start: i64, n: i64) -> Res<Vec<Entry>> {
    items(c, "task_id = ? ORDER BY pos LIMIT ? OFFSET ?", params![task, n, start])
}
fn anchor(c: &Connection, task: &str, request: &Value) -> Res<Option<i64>> {
    match request["tool_call_id"].as_str() {
        Some(id) => c.one("SELECT pos FROM thread_items WHERE task_id = ? AND id = ?", [task, id]),
        None => Ok(None),
    }
}

/// The items before `from` that these ids and what they are inside of are.
fn context_of(c: &Connection, task: &str, need: BTreeSet<String>, from: i64) -> Res<Vec<Entry>> {
    #[derive(Deserialize)]
    struct Place {
        pos: i64,
        parent_id: Option<String>,
    }
    let (mut seen, mut places) = (HashSet::new(), BTreeSet::new());
    for first in need {
        let mut id = Some(first);
        while let Some(this) = id.take().filter(|i| !i.is_empty()) {
            if !seen.insert(this.clone()) {
                break;
            }
            let Some(place) = c.row::<Place>("SELECT pos, parent_id FROM thread_items WHERE task_id = ? AND id = ?", [task, &this])? else { break };
            if place.pos < from {
                places.insert(place.pos);
            }
            id = place.parent_id;
        }
    }
    if places.is_empty() {
        return Ok(vec![]);
    }
    let with = std::iter::once(rusqlite::types::Value::from(task.to_owned())).chain(places.iter().map(|p| (*p).into()));
    items(c, &format!("task_id = ? AND pos IN ({}) ORDER BY pos", marks(places.len())), params_from_iter(with))
}

fn told(context: Vec<Entry>, rows: Vec<Entry>) -> Vec<Value> {
    context.into_iter().chain(rows).map(|e| e.item).collect()
}
fn indices(c: &Connection, task: &str, context: &[Entry]) -> Res<Vec<i64>> {
    context.iter().map(|e| index_at(c, task, e.pos)).collect()
}
fn count(c: &Connection, task: &str) -> Res<i64> {
    c.count("SELECT COUNT(*) FROM thread_items WHERE task_id = ?", [task])
}

/// The end of the thread: its last `limit` items, with what they need of those before.
pub fn window(c: &Connection, task: &str, limit: i64) -> Res<Map<String, Value>> {
    let n = count(c, task)?;
    let start = (n - limit.max(0)).max(0);
    let mut out = Map::new();
    out.insert("seq".into(), json!(seq(c, task)?));
    if start == 0 {
        out.insert("items".into(), told(vec![], entries(c, task)?).into());
        out.insert("requests".into(), requests(c, task)?.into());
        return Ok(out);
    }
    let rows = slice(c, task, start, n - start)?;
    let from = rows.first().map_or(i64::MAX, |r| r.pos);
    let all = requests(c, task)?;
    let mut need: BTreeSet<String> = rows.iter().filter_map(|r| r.item["parent_id"].as_str()).map(str::to_owned).collect();
    for r in all.iter().filter(|r| is_open(r)) {
        need.extend(["parent_id", "tool_call_id"].iter().filter_map(|k| r[*k].as_str()).map(str::to_owned));
    }
    need.extend(c.list::<String>(
        "SELECT id FROM thread_items WHERE task_id = ? AND +type = 'tool_call' AND pos < ? AND json_extract(data, '$.kind') = 'subagent' ORDER BY pos",
        params![task, from],
    )?);
    let context = context_of(c, task, need, from)?;
    let mut kept = vec![];
    for r in all {
        if is_open(&r) || anchor(c, task, &r)?.is_none_or(|a| a >= from) {
            kept.push(r);
        }
    }
    let places = indices(c, task, &context)?;
    out.insert("requests".into(), kept.into());
    out.insert("items".into(), told(context, rows).into());
    out.insert("start".into(), json!(start));
    if !places.is_empty() {
        out.insert("context".into(), json!(places));
    }
    Ok(out)
}

/// `limit` items before the one at `before`.
pub fn page(c: &Connection, task: &str, before: i64, limit: i64) -> Res<Value> {
    let end = before.clamp(0, count(c, task)?);
    let start = (end - limit.max(0)).max(0);
    let rows = if start < end { slice(c, task, start, end - start)? } else { vec![] };
    let need = rows.iter().filter_map(|r| r.item["parent_id"].as_str()).map(str::to_owned).collect();
    let (from, to) = (rows.first().map_or(i64::MAX, |r| r.pos), rows.last().map_or(-1, |r| r.pos));
    let context = context_of(c, task, need, from)?;
    let mut anchored = vec![];
    if !rows.is_empty() {
        for r in requests(c, task)? {
            if anchor(c, task, &r)?.is_some_and(|a| (from..=to).contains(&a)) {
                anchored.push(r);
            }
        }
    }
    let places = indices(c, task, &context)?;
    Ok(json!({"thread_id": task, "items": told(context, rows), "requests": anchored, "start": start, "context": places, "seq": seq(c, task)?}))
}

/// The events after this one, when they are all still here.
pub fn events_after(c: &Connection, task: &str, after: i64) -> Res<Option<Vec<Value>>> {
    let last = seq(c, task)?;
    if after >= last {
        return Ok(Some(vec![]));
    }
    let first: i64 = c.one("SELECT MIN(seq) FROM thread_events WHERE task_id = ?", [task])?.unwrap_or(last + 1);
    if after < first - 1 {
        return Ok(None);
    }
    jsons(c, "SELECT data FROM thread_events WHERE task_id = ? AND seq > ? ORDER BY seq", params![task, after]).map(Some)
}

/// Which items to look through, from the newest.
#[derive(Clone, Copy, Debug, Default)]
pub struct Scan<'a> {
    pub types: &'a [&'a str],
    pub upto: Option<i64>,
    pub before: Option<i64>,
    pub after: Option<&'a str>,
    /// The item's own id, or the id its call had.
    pub id: Option<&'a str>,
    pub subagent_task: Option<&'a str>,
}
pub fn newest(c: &Connection, task: &str, scan: Scan<'_>, limit: i64) -> Res<Vec<Entry>> {
    let types = scan.types.iter().map(|t| format!("'{t}'")).collect::<Vec<_>>().join(", ");
    items(
        c,
        &format!(
            "task_id = ?1 AND +type IN ({types}) AND (?2 IS NULL OR pos <= ?2) AND (?3 IS NULL OR pos < ?3) AND (?4 IS NULL OR created_at > ?4)
              AND (?5 IS NULL OR id = ?5 OR json_extract(meta, '$.call_id') = ?5) AND (?6 IS NULL OR json_extract(meta, '$.subagent_task') = ?6)
              ORDER BY pos DESC LIMIT ?7"
        ),
        params![task, scan.upto, scan.before, scan.after, scan.id, scan.subagent_task, limit],
    )
}

pub fn tool_calls_since(c: &Connection, task: &str, after: Option<&str>) -> Res<Vec<Entry>> {
    items(c, "task_id = ? AND +type = 'tool_call' AND created_at > ? ORDER BY pos", [task, after.unwrap_or_default()])
}
/// Whether anything was said to the agent since then, by anyone.
pub fn messaged_since(c: &Connection, task: &str, at: &str) -> Res<bool> {
    Ok(c.count("SELECT EXISTS(SELECT 1 FROM thread_items WHERE task_id = ? AND +type = 'user_message' AND created_at >= ?)", [task, at])? == 1)
}
/// Whether anything was said to the agent after this write.
pub fn moved_on(c: &Connection, task: &str, write_no: i64) -> Res<bool> {
    Ok(c.count("SELECT EXISTS(SELECT 1 FROM thread_items WHERE task_id = ? AND +type = 'user_message' AND write_no > ?)", params![task, write_no])? == 1)
}
/// What was said to the profile's agents in a time, by task.
pub fn user_messages_between(c: &Connection, profile: &str, from: &str, to: &str) -> Res<Vec<(String, Entry)>> {
    #[derive(Deserialize)]
    struct Row {
        task_id: String,
        pos: i64,
        write_no: Option<i64>,
        created_at: String,
        data: String,
        meta: Option<Meta>,
    }
    let rows: Vec<Row> = c.rows(
        "SELECT i.task_id, i.pos, i.write_no, i.created_at, i.data, i.meta FROM thread_items i JOIN tasks t ON t.id = i.task_id
          WHERE i.type = 'user_message' AND i.created_at >= ? AND i.created_at < ? AND t.profile_id = ? ORDER BY i.created_at, i.task_id, i.pos",
        [from, to, profile],
    )?;
    let read = |r: Row| Ok((r.task_id, entry(ItemRow { pos: r.pos, write_no: r.write_no, created_at: r.created_at, data: r.data, meta: r.meta })?));
    rows.into_iter().map(read).collect()
}
pub fn open_questions(c: &Connection, task: &str) -> Res<Vec<Value>> {
    jsons(c, "SELECT data FROM thread_requests WHERE task_id = ? AND +type = 'question' AND open = 1 ORDER BY pos", [task])
}
/// The open cards that ask the user to connect something, by task.
pub fn open_connections(c: &Connection) -> Res<Vec<(String, Value)>> {
    #[derive(Deserialize)]
    struct Row {
        task_id: String,
        data: String,
    }
    let rows: Vec<Row> = c.rows(
        "SELECT r.task_id, r.data FROM tasks t JOIN thread_requests r ON r.task_id = t.id WHERE t.task_type IN ('assistant', 'routine')
          AND r.type = 'question' AND r.open = 1 AND json_extract(r.data, '$.metadata.connection') IS NOT NULL ORDER BY r.task_id, r.pos",
        [],
    )?;
    rows.into_iter().map(|r| Ok((r.task_id, serde_json::from_str(&r.data)?))).collect()
}
pub fn asked_in(c: &Connection, task: &str, call: &str) -> Res<bool> {
    let sql = "SELECT EXISTS(SELECT 1 FROM thread_requests WHERE task_id = ? AND +type = 'question' AND json_extract(data, '$.metadata.call_id') = ?)";
    Ok(c.count(sql, [task, call])? == 1)
}
pub fn unread_reports(c: &Connection, task: &str) -> Res<Vec<Entry>> {
    let rest = "task_id = ? AND +type = 'notice' AND json_extract(data, '$.code') = 'routine_report' AND json_extract(data, '$.metadata.read') IS NOT 1
      ORDER BY pos";
    items(c, rest, [task])
}

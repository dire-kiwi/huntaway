//! The thread tables (`ThreadStore`, apps/server/src/threads/ThreadStore.ts; docs/plan/04-database.md, Thread tables):
//! `threads` (a thread's last seq), `thread_items` and `thread_requests` (kept as they are now, updated in place),
//! `thread_events` (the day's log), and the board's write counter (`counters` row `thread_write`). Statements only, so
//! each runs in the caller's transaction; values are the JSON text given (`data`, `meta`), which `huntaway-threads`
//! reads and writes as the protocol's types. The TypeScript's statements, `+type` (no index on it) and all.

use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};

use crate::Result;

/// An item's row as the store reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemRow {
    pub id: String,
    pub pos: i64,
    pub write_no: Option<i64>,
    pub created_at: String,
    /// The item's JSON.
    pub data: String,
    /// The board's meta's JSON; None for none.
    pub meta: Option<String>,
}

impl ItemRow {
    fn from_row(row: &Row) -> rusqlite::Result<ItemRow> {
        Ok(ItemRow {
            id: row.get("id")?,
            pos: row.get("pos")?,
            write_no: row.get("write_no")?,
            created_at: row.get("created_at")?,
            data: row.get("data")?,
            meta: row.get("meta")?,
        })
    }
}

/// The columns an [`ItemRow`] reads.
const ITEM: &str = "id, pos, write_no, created_at, data, meta";

/// A request's row: the write that opened it and its JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct RequestRow {
    pub write_no: Option<i64>,
    pub data: String,
}

impl RequestRow {
    fn from_row(row: &Row) -> rusqlite::Result<RequestRow> {
        Ok(RequestRow {
            write_no: row.get("write_no")?,
            data: row.get("data")?,
        })
    }
}

/// An item to write (`putItem`): in place if the thread has one with its id, else after its last.
#[derive(Debug, Clone, Copy)]
pub struct PutItem<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    pub parent_id: Option<&'a str>,
    pub write_no: Option<i64>,
    pub data: &'a str,
    /// The item's own time, or the write's.
    pub created_at: &'a str,
    pub updated_at: &'a str,
}

/// A request to write (`putRequest`), likewise.
#[derive(Debug, Clone, Copy)]
pub struct PutRequest<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    pub tool_call_id: Option<&'a str>,
    pub write_no: Option<i64>,
    pub open: bool,
    pub data: &'a str,
    pub created_at: &'a str,
    pub updated_at: &'a str,
}

/// A newest-first scan of one thread's items (the readers', inventory 08 §3.8).
#[derive(Debug, Clone, Default)]
pub struct Scan<'a> {
    pub types: &'a [&'a str],
    /// At most this many.
    pub limit: i64,
    /// Only items at or before this position.
    pub upto: Option<i64>,
    /// Only items before this position.
    pub before: Option<i64>,
    /// Only items made after this time.
    pub after: Option<&'a str>,
    /// Only the item with this id, or whose meta's `call_id` is it.
    pub id: Option<&'a str>,
    /// Only tool calls whose meta's `subagent_task` is this.
    pub subagent_task: Option<&'a str>,
}

fn one_number(conn: &Connection, sql: &str, params: impl rusqlite::Params) -> Result<Option<i64>> {
    Ok(conn
        .query_row(sql, params, |r| r.get::<_, Option<i64>>(0))
        .optional()?
        .flatten())
}

fn items(conn: &Connection, sql: &str, params: impl rusqlite::Params) -> Result<Vec<ItemRow>> {
    let mut stmt = conn.prepare_cached(sql)?;
    let rows = stmt.query_map(params, ItemRow::from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn requests(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<RequestRow>> {
    let mut stmt = conn.prepare_cached(sql)?;
    let rows = stmt.query_map(params, RequestRow::from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The next board-wide write number (the first is 1). Inside the write's transaction.
pub fn next_write_no(conn: &Connection) -> Result<i64> {
    Ok(one_number(
        conn,
        "INSERT INTO counters (name, value) VALUES ('thread_write', 1)
          ON CONFLICT (name) DO UPDATE SET value = value + 1 RETURNING value AS n",
        [],
    )?
    .unwrap_or(1))
}

/// The seq of the thread's last saved event; 0 for none (or no thread).
pub fn seq(conn: &Connection, task: &str) -> Result<i64> {
    Ok(one_number(
        conn,
        "SELECT seq AS n FROM threads WHERE task_id = ?1",
        [task],
    )?
    .unwrap_or(0))
}

/// Takes `n` event numbers for the thread, making its row (at `at`) with its first write: the seq before them.
pub fn take_seqs(conn: &Connection, task: &str, n: i64, at: &str) -> Result<i64> {
    Ok(one_number(
        conn,
        "INSERT INTO threads (task_id, seq, created_at) VALUES (?1, ?2, ?3)
          ON CONFLICT (task_id) DO UPDATE SET seq = seq + ?2 RETURNING seq - ?2 AS n",
        params![task, n, at],
    )?
    .unwrap_or(0))
}

/// Saves event `seq` of the thread.
pub fn insert_event(
    conn: &Connection,
    task: &str,
    seq: i64,
    kind: &str,
    data: &str,
    at: &str,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO thread_events (task_id, seq, type, data, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![task, seq, kind, data, at])?;
    Ok(())
}

pub fn item(conn: &Connection, task: &str, id: &str) -> Result<Option<ItemRow>> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT {ITEM} FROM thread_items WHERE task_id = ?1 AND id = ?2"
        ))?
        .query_row([task, id], ItemRow::from_row)
        .optional()?)
}

pub fn request(conn: &Connection, task: &str, id: &str) -> Result<Option<RequestRow>> {
    Ok(conn
        .prepare_cached(
            "SELECT write_no, data FROM thread_requests WHERE task_id = ?1 AND id = ?2",
        )?
        .query_row([task, id], RequestRow::from_row)
        .optional()?)
}

/// Writes an item: in place if the thread has one with its id, else after its last. Its first write's number stays.
pub fn put_item(conn: &Connection, task: &str, item: PutItem<'_>) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO thread_items (task_id, id, pos, type, parent_id, write_no, data, created_at, updated_at)
          VALUES (?1, ?2, (SELECT COALESCE(MAX(pos) + 1, 0) FROM thread_items WHERE task_id = ?1), ?3, ?4, ?5, ?6, ?7, ?8)
          ON CONFLICT (task_id, id) DO UPDATE SET type = excluded.type, parent_id = excluded.parent_id, data = excluded.data,
            updated_at = excluded.updated_at",
    )?
    .execute(params![
        task,
        item.id,
        item.kind,
        item.parent_id,
        item.write_no,
        item.data,
        item.created_at,
        item.updated_at
    ])?;
    Ok(())
}

/// Writes a request: in place if the thread has one with its id, else after its last.
pub fn put_request(conn: &Connection, task: &str, r: PutRequest<'_>) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO thread_requests (task_id, id, pos, type, tool_call_id, write_no, open, data, created_at, updated_at)
          VALUES (?1, ?2, (SELECT COALESCE(MAX(pos) + 1, 0) FROM thread_requests WHERE task_id = ?1), ?3, ?4, ?5, ?6, ?7, ?8, ?9)
          ON CONFLICT (task_id, id) DO UPDATE SET type = excluded.type, tool_call_id = excluded.tool_call_id, open = excluded.open,
            data = excluded.data, updated_at = excluded.updated_at",
    )?
    .execute(params![
        task,
        r.id,
        r.kind,
        r.tool_call_id,
        r.write_no,
        i64::from(r.open),
        r.data,
        r.created_at,
        r.updated_at
    ])?;
    Ok(())
}

/// Sets an item's meta (its JSON).
pub fn set_meta(conn: &Connection, task: &str, id: &str, meta: &str) -> Result<()> {
    conn.prepare_cached("UPDATE thread_items SET meta = ?3 WHERE task_id = ?1 AND id = ?2")?
        .execute(params![task, id, meta])?;
    Ok(())
}

/// When the thread's oldest saved event was saved.
pub fn oldest_event_at(conn: &Connection, task: &str) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached(
            "SELECT created_at FROM thread_events WHERE task_id = ?1 ORDER BY seq LIMIT 1",
        )?
        .query_row([task], |r| r.get(0))
        .optional()?)
}

/// Removes the thread's events saved before `before`.
pub fn delete_events_before(conn: &Connection, task: &str, before: &str) -> Result<()> {
    conn.prepare_cached("DELETE FROM thread_events WHERE task_id = ?1 AND created_at < ?2")?
        .execute([task, before])?;
    Ok(())
}

/// Every item, in order.
pub fn entries(conn: &Connection, task: &str) -> Result<Vec<ItemRow>> {
    items(
        conn,
        &format!("SELECT {ITEM} FROM thread_items WHERE task_id = ?1 ORDER BY pos"),
        [task],
    )
}

/// Every request, oldest first.
pub fn all_requests(conn: &Connection, task: &str) -> Result<Vec<RequestRow>> {
    requests(
        conn,
        "SELECT write_no, data FROM thread_requests WHERE task_id = ?1 ORDER BY pos",
        [task],
    )
}

/// The open requests, oldest first.
pub fn open_requests(conn: &Connection, task: &str) -> Result<Vec<RequestRow>> {
    requests(
        conn,
        "SELECT write_no, data FROM thread_requests WHERE task_id = ?1 AND open = 1 ORDER BY pos",
        [task],
    )
}

/// How many items the thread has.
pub fn count(conn: &Connection, task: &str) -> Result<i64> {
    Ok(one_number(
        conn,
        "SELECT COUNT(*) AS n FROM thread_items WHERE task_id = ?1",
        [task],
    )?
    .unwrap_or(0))
}

/// `n` items from index `start`.
pub fn slice(conn: &Connection, task: &str, start: i64, n: i64) -> Result<Vec<ItemRow>> {
    items(
        conn,
        &format!(
            "SELECT {ITEM} FROM thread_items WHERE task_id = ?1 ORDER BY pos LIMIT ?2 OFFSET ?3"
        ),
        params![task, n, start],
    )
}

/// The index of the item at `pos`: how many are before it.
pub fn index_at(conn: &Connection, task: &str, pos: i64) -> Result<i64> {
    Ok(one_number(
        conn,
        "SELECT COUNT(*) AS n FROM thread_items WHERE task_id = ?1 AND pos < ?2",
        params![task, pos],
    )?
    .unwrap_or(0))
}

/// The position of item `id`, if the thread has it.
pub fn pos_of(conn: &Connection, task: &str, id: &str) -> Result<Option<i64>> {
    one_number(
        conn,
        "SELECT pos AS n FROM thread_items WHERE task_id = ?1 AND id = ?2",
        [task, id],
    )
}

/// The position and parent of item `id`, if the thread has it.
pub fn pos_and_parent(
    conn: &Connection,
    task: &str,
    id: &str,
) -> Result<Option<(i64, Option<String>)>> {
    Ok(conn
        .prepare_cached("SELECT pos, parent_id FROM thread_items WHERE task_id = ?1 AND id = ?2")?
        .query_row([task, id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?)
}

/// The items at `positions`, in order.
pub fn at_positions(conn: &Connection, task: &str, positions: &[i64]) -> Result<Vec<ItemRow>> {
    if positions.is_empty() {
        return Ok(vec![]);
    }
    let marks: Vec<String> = (0..positions.len())
        .map(|i| format!("?{}", i + 2))
        .collect();
    let sql = format!(
        "SELECT {ITEM} FROM thread_items WHERE task_id = ?1 AND pos IN ({}) ORDER BY pos",
        marks.join(", ")
    );
    let mut values: Vec<SqlValue> = vec![SqlValue::Text(task.to_owned())];
    values.extend(positions.iter().map(|p| SqlValue::Integer(*p)));
    items(conn, &sql, params_from_iter(values))
}

/// The ids of the subagents' calls before position `from`, in order.
pub fn subagent_calls_before(conn: &Connection, task: &str, from: i64) -> Result<Vec<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id FROM thread_items WHERE task_id = ?1 AND +type = 'tool_call' AND pos < ?2
            AND json_extract(data, '$.kind') = 'subagent' ORDER BY pos",
    )?;
    let rows = stmt.query_map(params![task, from], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The lowest seq the thread's log still has.
pub fn first_event_seq(conn: &Connection, task: &str) -> Result<Option<i64>> {
    one_number(
        conn,
        "SELECT MIN(seq) AS n FROM thread_events WHERE task_id = ?1",
        [task],
    )
}

/// The saved events after `after`, oldest first, as their JSON.
pub fn events_after(conn: &Connection, task: &str, after: i64) -> Result<Vec<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT data FROM thread_events WHERE task_id = ?1 AND seq > ?2 ORDER BY seq",
    )?;
    let rows = stmt.query_map(params![task, after], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Removes every thread's events saved before `before`; how many went.
pub fn prune(conn: &Connection, before: &str) -> Result<usize> {
    Ok(conn
        .prepare_cached("DELETE FROM thread_events WHERE created_at < ?1")?
        .execute([before])?)
}

/// The thread's items of `scan.types`, newest first.
pub fn newest(conn: &Connection, task: &str, scan: &Scan<'_>) -> Result<Vec<ItemRow>> {
    let mut values: Vec<SqlValue> = vec![SqlValue::Text(task.to_owned())];
    let mut mark = |v: SqlValue| {
        values.push(v);
        format!("?{}", values.len())
    };
    let types: Vec<String> = scan
        .types
        .iter()
        .map(|t| mark(SqlValue::Text((*t).to_owned())))
        .collect();
    // `+type`: the task's items by position, not the board's user messages by time (thread_items_user_time).
    let mut wheres = vec![format!("+type IN ({})", types.join(", "))];
    if let Some(upto) = scan.upto {
        wheres.push(format!("pos <= {}", mark(SqlValue::Integer(upto))));
    }
    if let Some(before) = scan.before {
        wheres.push(format!("pos < {}", mark(SqlValue::Integer(before))));
    }
    if let Some(after) = scan.after {
        wheres.push(format!(
            "created_at > {}",
            mark(SqlValue::Text(after.to_owned()))
        ));
    }
    if let Some(id) = scan.id {
        let m = mark(SqlValue::Text(id.to_owned()));
        wheres.push(format!(
            "(id = {m} OR json_extract(meta, '$.call_id') = {m})"
        ));
    }
    if let Some(task_id) = scan.subagent_task {
        let m = mark(SqlValue::Text(task_id.to_owned()));
        wheres.push(format!("json_extract(meta, '$.subagent_task') = {m}"));
    }
    let limit = mark(SqlValue::Integer(scan.limit));
    let sql = format!(
        "SELECT {ITEM} FROM thread_items WHERE task_id = ?1 AND ({}) ORDER BY pos DESC LIMIT {limit}",
        wheres.join(" AND ")
    );
    items(conn, &sql, params_from_iter(values))
}

/// The tool calls made after `after` (all of them for None), oldest first.
pub fn tool_calls_since(
    conn: &Connection,
    task: &str,
    after: Option<&str>,
) -> Result<Vec<ItemRow>> {
    items(
        conn,
        &format!(
            "SELECT {ITEM} FROM thread_items WHERE task_id = ?1 AND +type = 'tool_call' AND created_at > ?2 ORDER BY pos"
        ),
        params![task, after.unwrap_or("")],
    )
}

fn exists(conn: &Connection, sql: &str, params: impl rusqlite::Params) -> Result<bool> {
    Ok(one_number(conn, sql, params)? == Some(1))
}

/// Whether a user message was added at or after `at`.
pub fn user_messaged_since(conn: &Connection, task: &str, at: &str) -> Result<bool> {
    exists(
        conn,
        "SELECT EXISTS(SELECT 1 FROM thread_items WHERE task_id = ?1 AND +type = 'user_message' AND created_at >= ?2) AS n",
        [task, at],
    )
}

/// Whether a user message was written after write `n`.
pub fn user_message_after(conn: &Connection, task: &str, n: i64) -> Result<bool> {
    exists(
        conn,
        "SELECT EXISTS(SELECT 1 FROM thread_items WHERE task_id = ?1 AND +type = 'user_message' AND write_no > ?2) AS n",
        params![task, n],
    )
}

/// The write number of the thread's first user message; None for none.
pub fn first_user_message(conn: &Connection, task: &str) -> Result<Option<i64>> {
    one_number(
        conn,
        "SELECT MIN(write_no) AS n FROM thread_items WHERE task_id = ?1 AND +type = 'user_message'",
        [task],
    )
}

/// The user messages of the profile's tasks made at `from` or later and before `to`, oldest first, with their task.
pub fn user_messages_between(
    conn: &Connection,
    profile: &str,
    from: &str,
    to: &str,
) -> Result<Vec<(String, ItemRow)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT i.task_id, i.id, i.pos, i.write_no, i.created_at, i.data, i.meta FROM thread_items i JOIN tasks t ON t.id = i.task_id
          WHERE i.type = 'user_message' AND i.created_at >= ?1 AND i.created_at < ?2 AND t.profile_id = ?3
          ORDER BY i.created_at, i.task_id, i.pos",
    )?;
    let rows = stmt.query_map([from, to, profile], |r| {
        Ok((r.get("task_id")?, ItemRow::from_row(r)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The open question requests, oldest first.
pub fn open_questions(conn: &Connection, task: &str) -> Result<Vec<RequestRow>> {
    requests(
        conn,
        "SELECT write_no, data FROM thread_requests WHERE task_id = ?1 AND +type = 'question' AND open = 1 ORDER BY pos",
        [task],
    )
}

/// The open connection cards in the assistants' and their routines' threads, with their thread.
pub fn open_connections(conn: &Connection) -> Result<Vec<(String, RequestRow)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT r.task_id, r.write_no, r.data FROM tasks t JOIN thread_requests r ON r.task_id = t.id
          WHERE t.task_type IN ('assistant', 'routine') AND r.type = 'question' AND r.open = 1
            AND json_extract(r.data, '$.metadata.connection') IS NOT NULL ORDER BY r.task_id, r.pos",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get("task_id")?, RequestRow::from_row(r)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Whether a question request's metadata names call `call_id`.
pub fn asked_in(conn: &Connection, task: &str, call_id: &str) -> Result<bool> {
    exists(
        conn,
        "SELECT EXISTS(SELECT 1 FROM thread_requests WHERE task_id = ?1 AND +type = 'question'
            AND json_extract(data, '$.metadata.call_id') = ?2) AS n",
        [task, call_id],
    )
}

/// The routines' report notices whose report is not `read`, oldest first.
pub fn unread_reports(conn: &Connection, task: &str) -> Result<Vec<ItemRow>> {
    items(
        conn,
        &format!(
            "SELECT {ITEM} FROM thread_items WHERE task_id = ?1 AND +type = 'notice'
              AND json_extract(data, '$.code') = 'routine_report' AND json_extract(data, '$.metadata.read') IS NOT 1 ORDER BY pos"
        ),
        [task],
    )
}

/// Whether task `id` is there.
pub fn task_exists(conn: &Connection, id: &str) -> Result<bool> {
    exists(
        conn,
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id = ?1) AS n",
        [id],
    )
}

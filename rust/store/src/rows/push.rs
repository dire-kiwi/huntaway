//! `push_subscriptions` (apps/server/src/push/PushRepo.ts; docs/plan/inventory/06-integrations.md 3.3): a device's
//! subscription, its keys and the events it wants (JSON text, read by `huntaway-hosts`). Single statements; nothing
//! here waits.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::Result;

/// A `push_subscriptions` row. `events` is the JSON text as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionRow {
    pub id: String,
    pub endpoint: String,
    pub kind: String,
    pub p256dh: String,
    pub auth: String,
    pub name: String,
    pub device_id: Option<String>,
    pub events: String,
    pub created_at: String,
    pub last_sent_at: Option<String>,
    pub last_error: Option<String>,
}

impl SubscriptionRow {
    fn from_row(row: &Row) -> rusqlite::Result<SubscriptionRow> {
        Ok(SubscriptionRow {
            id: row.get("id")?,
            endpoint: row.get("endpoint")?,
            kind: row.get("kind")?,
            p256dh: row.get("p256dh")?,
            auth: row.get("auth")?,
            name: row.get("name")?,
            device_id: row.get("device_id")?,
            events: row.get("events")?,
            created_at: row.get("created_at")?,
            last_sent_at: row.get("last_sent_at")?,
            last_error: row.get("last_error")?,
        })
    }
}

/// Every subscription, oldest first.
pub fn list(conn: &Connection) -> Result<Vec<SubscriptionRow>> {
    let mut s = conn.prepare_cached("SELECT * FROM push_subscriptions ORDER BY created_at, id")?;
    let rows = s
        .query_map([], SubscriptionRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<SubscriptionRow>> {
    Ok(conn
        .prepare_cached("SELECT * FROM push_subscriptions WHERE id = ?1")?
        .query_row([id], SubscriptionRow::from_row)
        .optional()?)
}

pub fn by_endpoint(conn: &Connection, endpoint: &str) -> Result<Option<SubscriptionRow>> {
    Ok(conn
        .prepare_cached("SELECT * FROM push_subscriptions WHERE endpoint = ?1")?
        .query_row([endpoint], SubscriptionRow::from_row)
        .optional()?)
}

/// A new subscription (its `last_sent_at` and `last_error` none).
pub fn insert(conn: &Connection, s: &SubscriptionRow) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO push_subscriptions (id, endpoint, kind, p256dh, auth, name, device_id, events, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?
    .execute(params![
        s.id,
        s.endpoint,
        s.kind,
        s.p256dh,
        s.auth,
        s.name,
        s.device_id,
        s.events,
        s.created_at
    ])?;
    Ok(())
}

/// A browser that subscribed again: its keys and name, its events if given; its last error is forgotten.
pub fn resubscribe(
    conn: &Connection,
    id: &str,
    p256dh: &str,
    auth: &str,
    name: &str,
    events: Option<&str>,
) -> Result<()> {
    conn.prepare_cached(
        "UPDATE push_subscriptions SET p256dh = ?2, auth = ?3, name = ?4, events = COALESCE(?5, events), last_error = NULL WHERE id = ?1",
    )?
    .execute(params![id, p256dh, auth, name, events])?;
    Ok(())
}

pub fn set_name(conn: &Connection, id: &str, name: &str) -> Result<()> {
    conn.prepare_cached("UPDATE push_subscriptions SET name = ?2 WHERE id = ?1")?
        .execute(params![id, name])?;
    Ok(())
}

pub fn set_events(conn: &Connection, id: &str, events: &str) -> Result<()> {
    conn.prepare_cached("UPDATE push_subscriptions SET events = ?2 WHERE id = ?1")?
        .execute(params![id, events])?;
    Ok(())
}

/// Whether there was one to delete.
pub fn delete(conn: &Connection, id: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("DELETE FROM push_subscriptions WHERE id = ?1")?
        .execute([id])?
        > 0)
}

/// A push went: noted only while the subscription still has the endpoint it went to.
pub fn sent(conn: &Connection, id: &str, endpoint: &str, at: &str) -> Result<()> {
    conn.prepare_cached(
        "UPDATE push_subscriptions SET last_sent_at = ?3, last_error = NULL WHERE id = ?1 AND endpoint = ?2",
    )?
    .execute(params![id, endpoint, at])?;
    Ok(())
}

pub fn failed(conn: &Connection, id: &str, endpoint: &str, error: &str) -> Result<()> {
    conn.prepare_cached(
        "UPDATE push_subscriptions SET last_error = ?3 WHERE id = ?1 AND endpoint = ?2",
    )?
    .execute(params![id, endpoint, error])?;
    Ok(())
}

/// Its push service no longer has it: deleted, if it still has that endpoint. Whether it was.
pub fn gone(conn: &Connection, id: &str, endpoint: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("DELETE FROM push_subscriptions WHERE id = ?1 AND endpoint = ?2")?
        .execute([id, endpoint])?
        > 0)
}

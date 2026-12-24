//! The `settings` table: a word for a word.

use std::collections::HashMap;

use rusqlite::{Connection, params};

use crate::error::Res;
use crate::platform::row::Rows;
use crate::platform::text::some;

pub fn all(c: &Connection) -> Res<HashMap<String, String>> {
    let mut statement = c.prepare_cached("SELECT key, value FROM settings")?;
    let rows = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn get(c: &Connection, key: &str) -> Res<Option<String>> {
    c.one("SELECT value FROM settings WHERE key = ?", [key])
}

/// Sets it, or forgets it when there is nothing in it.
pub fn set(c: &Connection, key: &str, value: Option<&str>) -> Res<()> {
    set_as_is(c, key, value.and_then(some).as_deref())
}
/// Sets it with the spaces around it, as a password may have.
pub fn set_as_is(c: &Connection, key: &str, value: Option<&str>) -> Res<()> {
    match value {
        None => c.run("DELETE FROM settings WHERE key = ?", [key])?,
        Some(text) => c.run("INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, text])?,
    };
    Ok(())
}

/// A secret that is made the first time it is wanted.
pub fn get_or_make(c: &Connection, key: &str, make: impl FnOnce() -> String) -> Res<String> {
    if let Some(value) = get(c, key)? {
        return Ok(value);
    }
    let value = make();
    set(c, key, Some(&value))?;
    Ok(value)
}

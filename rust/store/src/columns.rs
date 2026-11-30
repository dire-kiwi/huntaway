//! How columns hold values, as apps/server/src/platform/columns.ts reads and writes them: booleans as INTEGER 0/1 (any
//! non-zero reads as true), times as RFC 3339 UTC text with milliseconds, JSON as TEXT read leniently (null, text that
//! doesn't parse or a value of the wrong shape reads as the column's fallback).

use rusqlite::Row;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Now as rows store it: `2026-11-29T09:28:45.974Z` (JavaScript's `toISOString`).
pub fn now_timestamp() -> String {
    timestamp(chrono::Utc::now())
}

/// A time as rows store it.
pub fn timestamp(t: chrono::DateTime<chrono::Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// An INTEGER 0/1 column (`Bit`): reads any non-zero number as true, writes 0 or 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Bit(pub bool);

impl FromSql for Bit {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value {
            ValueRef::Integer(n) => Ok(Bit(n != 0)),
            ValueRef::Real(n) => Ok(Bit(n != 0.0)),
            _ => Err(FromSqlError::InvalidType),
        }
    }
}

impl ToSql for Bit {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(i64::from(self.0)))
    }
}

/// Reads a 0/1 column as a boolean.
pub fn bit(row: &Row, column: &str) -> rusqlite::Result<bool> {
    Ok(row.get::<_, Bit>(column)?.0)
}

/// Reads a nullable 0/1 column (`NullableBit`).
pub fn nullable_bit(row: &Row, column: &str) -> rusqlite::Result<Option<bool>> {
    Ok(row.get::<_, Option<Bit>>(column)?.map(|b| b.0))
}

/// Reads a JSON TEXT column (`JsonColumn(schema, fallback)`): `T::default()` for null, bad JSON or a value that doesn't
/// fit.
pub fn json<T: DeserializeOwned + Default>(row: &Row, column: &str) -> rusqlite::Result<T> {
    Ok(json_or(row, column)?.unwrap_or_default())
}

/// Reads a nullable JSON TEXT column (`NullableJsonColumn`): None for null, bad JSON or a value that doesn't fit.
pub fn json_or<T: DeserializeOwned>(row: &Row, column: &str) -> rusqlite::Result<Option<T>> {
    let text: Option<String> = row.get(column)?;
    Ok(text.and_then(|t| parse_json(column, &t)))
}

/// Parses a JSON column's text leniently ([`crate::json_text`]). A value that doesn't parse is logged and read as
/// missing.
pub fn parse_json<T: DeserializeOwned>(column: &str, text: &str) -> Option<T> {
    match crate::json_text::from_str(text) {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::debug!(
                "column {column} holds JSON that doesn't read ({e}); read as its fallback"
            );
            None
        }
    }
}

/// The JSON columns of a row that didn't read, with their text as stored: a row written back whole keeps that text
/// rather than the fallback the column read as (`NULL`, `[]`), while the value is still that fallback. Not a column.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Unread(Vec<(&'static str, String, Option<String>)>);

impl Unread {
    /// Reads a JSON column like [`json`], noting its text when it doesn't read.
    pub fn json<T: DeserializeOwned + Default + Serialize>(
        &mut self,
        row: &Row,
        column: &'static str,
    ) -> rusqlite::Result<T> {
        let (value, text) = self.read::<T>(row, column)?;
        if let Some(text) = text {
            self.0.push((column, text, Some(to_json(&T::default()))));
        }
        Ok(value.unwrap_or_default())
    }

    /// Reads a nullable JSON column like [`json_or`], noting its text when it doesn't read.
    pub fn json_or<T: DeserializeOwned>(
        &mut self,
        row: &Row,
        column: &'static str,
    ) -> rusqlite::Result<Option<T>> {
        let (value, text) = self.read::<T>(row, column)?;
        if let Some(text) = text {
            self.0.push((column, text, None));
        }
        Ok(value)
    }

    /// The value, or the text when there is some that didn't read.
    fn read<T: DeserializeOwned>(
        &self,
        row: &Row,
        column: &'static str,
    ) -> rusqlite::Result<(Option<T>, Option<String>)> {
        let text: Option<String> = row.get(column)?;
        Ok(match text {
            None => (None, None),
            Some(t) => match parse_json(column, &t) {
                Some(v) => (Some(v), None),
                None => (None, Some(t)),
            },
        })
    }

    /// What to write to `column` for a value whose JSON is `written`: the text that didn't read while the value is
    /// still what it read as, else `written`.
    pub fn keep(&self, column: &str, written: Option<String>) -> Option<String> {
        match self.0.iter().find(|(c, _, _)| *c == column) {
            Some((_, text, fallback)) if *fallback == written => Some(text.clone()),
            _ => written,
        }
    }

    /// Whether every JSON column read.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A value as the JSON text a column stores (`toJson`): `JSON.stringify`'s compact form.
pub fn to_json<T: Serialize + ?Sized>(value: &T) -> String {
    // Serializing our own types to a string can't fail: they have only string keys.
    serde_json::to_string(value).unwrap_or_else(|_| "null".into())
}

/// A nullable JSON column's text: None for None.
pub fn to_json_or<T: Serialize>(value: &Option<T>) -> Option<String> {
    value.as_ref().map(|v| to_json(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn times_have_milliseconds_and_z() {
        let t = chrono::Utc
            .with_ymd_and_hms(2026, 11, 29, 9, 28, 45)
            .unwrap();
        assert_eq!(timestamp(t), "2026-11-29T09:28:45.000Z");
        assert_eq!(now_timestamp().len(), 24);
    }

    #[test]
    fn json_reads_leniently() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let read = |sql: &str| -> Vec<String> {
            conn.query_row(&format!("SELECT {sql} AS v"), [], |row| {
                json::<Vec<String>>(row, "v")
            })
            .unwrap()
        };
        assert_eq!(read("'[\"a\"]'"), ["a"]);
        assert!(read("NULL").is_empty());
        assert!(read("'not json'").is_empty());
        assert!(read("'{\"a\":1}'").is_empty());
    }
}

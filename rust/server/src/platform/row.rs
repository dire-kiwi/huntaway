//! Rows read as the types they are for: a column goes to the field of its name, 0 and 1 to a boolean, and JSON text to a
//! list or an object. JSON that isn't what its field takes reads as nothing there (the board has always been lenient about
//! its JSON columns); any other wrong column is a defect.

use std::collections::HashSet;

use rusqlite::types::{ToSql, ToSqlOutput, Value as Sql, ValueRef};
use rusqlite::{Connection, OptionalExtension, Params, Row};
use serde::Serialize;
use serde::de::{DeserializeOwned, DeserializeSeed, Deserializer, IntoDeserializer, MapAccess, Visitor, value::Error as De};
use serde::forward_to_deserialize_any;

use crate::error::{Res, defect};
use crate::platform::json;

/// Reading a connection's rows.
pub trait Rows {
    fn rows<T: DeserializeOwned>(&self, sql: &str, params: impl Params) -> Res<Vec<T>>;
    fn row<T: DeserializeOwned>(&self, sql: &str, params: impl Params) -> Res<Option<T>>;
    /// The first column of the first row.
    fn one<T: rusqlite::types::FromSql>(&self, sql: &str, params: impl Params) -> Res<Option<T>>;
    /// The first column of every row.
    fn list<T: rusqlite::types::FromSql>(&self, sql: &str, params: impl Params) -> Res<Vec<T>>;
    fn count(&self, sql: &str, params: impl Params) -> Res<i64>;
    fn run(&self, sql: &str, params: impl Params) -> Res<usize>;
    fn insert(&self, table: &str, cols: &Cols) -> Res<()>;
    /// Changes the row with this id.
    fn update(&self, table: &str, id: &str, cols: &Cols) -> Res<usize>;
}

impl Rows for Connection {
    fn rows<T: DeserializeOwned>(&self, sql: &str, params: impl Params) -> Res<Vec<T>> {
        let mut statement = self.prepare_cached(sql)?;
        let names: Vec<String> = statement.column_names().into_iter().map(str::to_owned).collect();
        let mut rows = statement.query(params)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(read(row, &names).map_err(|e| defect(format!("{e} in {}", super::text::head(sql, 200))))?);
        }
        Ok(out)
    }

    fn row<T: DeserializeOwned>(&self, sql: &str, params: impl Params) -> Res<Option<T>> {
        Ok(self.rows(sql, params)?.into_iter().next())
    }

    fn one<T: rusqlite::types::FromSql>(&self, sql: &str, params: impl Params) -> Res<Option<T>> {
        Ok(self.prepare_cached(sql)?.query_row(params, |r| r.get::<_, Option<T>>(0)).optional()?.flatten())
    }

    fn list<T: rusqlite::types::FromSql>(&self, sql: &str, params: impl Params) -> Res<Vec<T>> {
        let mut statement = self.prepare_cached(sql)?;
        let rows = statement.query_map(params, |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn count(&self, sql: &str, params: impl Params) -> Res<i64> {
        Ok(self.one(sql, params)?.unwrap_or(0))
    }

    fn run(&self, sql: &str, params: impl Params) -> Res<usize> {
        Ok(self.prepare_cached(sql)?.execute(params)?)
    }

    fn insert(&self, table: &str, cols: &Cols) -> Res<()> {
        let names = cols.0.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", ");
        let marks = vec!["?"; cols.0.len()].join(", ");
        self.run(&format!("INSERT INTO {table} ({names}) VALUES ({marks})"), rusqlite::params_from_iter(cols.0.iter().map(|(_, v)| v)))?;
        Ok(())
    }

    fn update(&self, table: &str, id: &str, cols: &Cols) -> Res<usize> {
        if cols.0.is_empty() {
            return Ok(0);
        }
        let sets = cols.0.iter().map(|(k, _)| format!("{k} = ?")).collect::<Vec<_>>().join(", ");
        let id = Sql::Text(id.to_owned());
        self.run(&format!("UPDATE {table} SET {sets} WHERE id = ?"), rusqlite::params_from_iter(cols.0.iter().map(|(_, v)| v).chain([&id])))
    }
}

/// Columns to write, each once: setting one again replaces it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cols(pub Vec<(&'static str, Sql)>);

impl Cols {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(&mut self, name: &'static str, value: impl ToSql) {
        let value = match value.to_sql() {
            Ok(ToSqlOutput::Owned(v)) => v,
            Ok(ToSqlOutput::Borrowed(v)) => v.into(),
            _ => Sql::Null,
        };
        match self.0.iter_mut().find(|(k, _)| *k == name) {
            Some(slot) => slot.1 = value,
            None => self.0.push((name, value)),
        }
    }

    #[must_use]
    pub fn set(mut self, name: &'static str, value: impl ToSql) -> Self {
        self.put(name, value);
        self
    }

    pub fn put_json(&mut self, name: &'static str, value: &impl Serialize) {
        self.put(name, json(value));
    }

    #[must_use]
    pub fn json(mut self, name: &'static str, value: &impl Serialize) -> Self {
        self.put_json(name, value);
        self
    }

    pub fn put_given<T: ToSql>(&mut self, name: &'static str, value: &Option<T>) {
        if let Some(value) = value {
            self.put(name, value);
        }
    }

    pub fn get(&self, name: &str) -> Option<&Sql> {
        self.0.iter().find(|(k, _)| *k == name).map(|(_, v)| v)
    }

    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn merge(&mut self, other: Self) {
        for (name, value) in other.0 {
            self.put(name, value);
        }
    }
}

/// A value as a JSON column has it: null for nothing.
pub fn json(value: &impl Serialize) -> Option<String> {
    match serde_json::to_string(value) {
        Ok(text) if text != "null" => Some(text),
        _ => None,
    }
}

fn read<T: DeserializeOwned>(row: &Row<'_>, names: &[String]) -> Result<T, De> {
    let blank = HashSet::new();
    let whole = T::deserialize(RowDe { row, names, blank: &blank });
    if whole.is_ok() {
        return whole;
    }
    // Leave out the JSON columns that don't read, then.
    let json: Vec<usize> = (0..names.len()).filter(|i| row.get_ref(*i).is_ok_and(|v| looks_json(v))).collect();
    let mut bad: HashSet<usize> = HashSet::new();
    for at in &json {
        let others = json.iter().copied().filter(|i| i != at).collect();
        if T::deserialize(RowDe { row, names, blank: &others }).is_err() {
            bad.insert(*at);
        }
    }
    if bad.is_empty() || bad.len() == json.len() { whole } else { T::deserialize(RowDe { row, names, blank: &bad }).or(whole) }
}

fn looks_json(value: ValueRef<'_>) -> bool {
    matches!(value, ValueRef::Text([b'{' | b'[', ..]))
}

struct RowDe<'a> {
    row: &'a Row<'a>,
    names: &'a [String],
    blank: &'a HashSet<usize>,
}

impl<'de> Deserializer<'de> for RowDe<'_> {
    type Error = De;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, De> {
        visitor.visit_map(RowMap { de: self, at: 0 })
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf option unit unit_struct newtype_struct
        seq tuple tuple_struct map struct enum identifier ignored_any
    }
}

struct RowMap<'a> {
    de: RowDe<'a>,
    at: usize,
}

impl<'de> MapAccess<'de> for RowMap<'_> {
    type Error = De;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, De> {
        match self.de.names.get(self.at) {
            Some(name) => seed.deserialize(name.as_str().into_deserializer()).map(Some),
            None => Ok(None),
        }
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, De> {
        let at = self.at;
        self.at += 1;
        let value = if self.de.blank.contains(&at) { ValueRef::Null } else { self.de.row.get_ref(at).map_err(err)? };
        seed.deserialize(ColDe(value)).map_err(|e| err(format!("column {}: {e}", self.de.names[at])))
    }
}

fn err(e: impl std::fmt::Display) -> De {
    serde::de::Error::custom(e)
}

struct ColDe<'a>(ValueRef<'a>);

impl ColDe<'_> {
    fn text(&self) -> Result<&str, De> {
        match self.0 {
            ValueRef::Text(t) => std::str::from_utf8(t).map_err(err),
            other => Err(err(format!("{:?} isn't text", other.data_type()))),
        }
    }

    fn json(&self) -> Result<serde_json::Value, De> {
        json::from_str(self.text()?).map_err(err)
    }
}

impl<'de> Deserializer<'de> for ColDe<'_> {
    type Error = De;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, De> {
        match self.0 {
            ValueRef::Null => visitor.visit_unit(),
            ValueRef::Integer(n) => visitor.visit_i64(n),
            ValueRef::Real(n) => visitor.visit_f64(n),
            ValueRef::Text(_) if looks_json(self.0) => match self.json() {
                Ok(value) => value.deserialize_any(visitor).map_err(err),
                Err(_) => visitor.visit_str(self.text()?),
            },
            ValueRef::Text(_) => visitor.visit_str(self.text()?),
            ValueRef::Blob(b) => visitor.visit_bytes(b),
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, De> {
        match self.0 {
            ValueRef::Integer(n) => visitor.visit_bool(n != 0),
            _ => self.deserialize_any(visitor),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, De> {
        match self.0 {
            ValueRef::Null | ValueRef::Text(b"null") => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, De> {
        visitor.visit_str(self.text()?)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, De> {
        visitor.visit_str(self.text()?)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, De> {
        match self.0 {
            ValueRef::Text(_) => match self.json() {
                Ok(value @ serde_json::Value::Array(_)) => value.deserialize_seq(visitor).map_err(err),
                _ => visitor.visit_seq(serde::de::value::SeqDeserializer::new(std::iter::empty::<u8>())),
            },
            _ => visitor.visit_seq(serde::de::value::SeqDeserializer::new(std::iter::empty::<u8>())),
        }
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, De> {
        match self.0 {
            ValueRef::Null => visitor.visit_map(serde::de::value::MapDeserializer::new(std::iter::empty::<(u8, u8)>())),
            _ => self.json()?.deserialize_map(visitor).map_err(err),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(self, _: &'static str, _: &'static [&'static str], visitor: V) -> Result<V::Value, De> {
        self.deserialize_map(visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(self, name: &'static str, words: &'static [&'static str], visitor: V) -> Result<V::Value, De> {
        let word: serde::de::value::StrDeserializer<'_, De> = self.text()?.into_deserializer();
        word.deserialize_enum(name, words, visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value, De> {
        visitor.visit_newtype_struct(self)
    }

    forward_to_deserialize_any! {
        i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char bytes byte_buf unit unit_struct tuple tuple_struct identifier ignored_any
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Debug, PartialEq, Deserialize)]
    struct Thing {
        id: String,
        on: bool,
        size: f64,
        note: Option<String>,
        tags: Vec<String>,
        at: Option<Place>,
        kind: crate::contract::types::Status,
    }
    #[derive(Debug, PartialEq, Deserialize)]
    struct Place {
        x: i64,
    }

    #[test]
    fn a_row_is_its_type() {
        let c = Connection::open_in_memory().unwrap();
        let read = |tags: &str, at: &str| {
            c.row::<Thing>("SELECT 'a' AS id, 1 AS \"on\", 2 AS size, NULL AS note, ? AS tags, ? AS at, 'in_review' AS kind", [tags, at]).unwrap().unwrap()
        };
        let place = |x| Some(Place { x });
        let thing = |tags: &[&str], at| Thing {
            id: "a".into(),
            on: true,
            size: 2.0,
            note: None,
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            at,
            kind: crate::contract::types::Status::InReview,
        };
        assert_eq!(read(r#"["x"]"#, r#"{"x":3}"#), thing(&["x"], place(3)));
        // JSON that doesn't read is nothing there, and leaves the rest alone.
        assert_eq!(read(r#"["x"]"#, r#"{"y":3}"#), thing(&["x"], None));
        assert_eq!(read("[1]", r#"{"x":3}"#), thing(&[], place(3)));
        assert_eq!(read("not json", "null"), thing(&[], None));
    }
}

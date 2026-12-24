//! The contract with the clients (`packages/contracts`), as `contract.mjs` writes it: its types, and what each method
//! takes, answers and needs. A payload is checked against it before it is read, and the tests check the answers.

use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::Value;

#[allow(dead_code, reason = "the whole contract is written out, also what only its clients use")]
pub mod types;

/// What a string enum of the contract can do: be read from its word, shown, and kept in a column.
macro_rules! word {
    ($name:ident) => {
        #[allow(dead_code, reason = "most words are only decoded")]
        impl $name {
            pub fn read(word: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|x| x.as_str() == word)
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
        impl rusqlite::ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                Ok(self.as_str().into())
            }
        }
    };
}
use word;

/// A field that may be left out, and may be null when it is there: `None` when it is left out, `Some(None)` for null.
pub mod given {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<T: Serialize, S: Serializer>(value: &Option<Option<T>>, s: S) -> Result<S::Ok, S::Error> {
        value.as_ref().and_then(|v| v.as_ref()).serialize(s)
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(d).map(Some)
    }
}

/// The shape of a value: the part of JSON Schema that `contract.mjs` writes.
#[derive(Debug, Default, Deserialize)]
pub struct Shape {
    #[serde(rename = "ref")]
    name: Option<String>,
    r#type: Option<String>,
    #[serde(default)]
    nullable: bool,
    #[serde(default)]
    optional: bool,
    #[serde(rename = "enum")]
    words: Option<Vec<Value>>,
    properties: Option<BTreeMap<String, Shape>>,
    values: Option<Box<Shape>>,
    items: Option<Box<Shape>>,
    #[serde(rename = "anyOf")]
    any_of: Option<Vec<Shape>>,
    minimum: Option<f64>,
    maximum: Option<f64>,
    #[serde(rename = "exclusiveMinimum")]
    above: Option<f64>,
    #[serde(rename = "minLength")]
    min_length: Option<usize>,
    #[serde(rename = "maxLength")]
    max_length: Option<usize>,
    #[serde(rename = "minItems")]
    min_items: Option<usize>,
    #[serde(rename = "maxItems")]
    max_items: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct Method {
    /// What a session needs to call it; none for a method anyone may call.
    pub scope: Option<String>,
    #[serde(default)]
    pub streams: bool,
    pub payload: Shape,
}

#[derive(Deserialize)]
struct About {
    methods: HashMap<String, Method>,
    types: HashMap<String, Shape>,
}

static ABOUT: LazyLock<About> = LazyLock::new(|| serde_json::from_str(include_str!("methods.json")).expect("methods.json"));

pub fn method(name: &str) -> Option<&'static Method> {
    ABOUT.methods.get(name)
}

pub fn methods() -> Vec<&'static str> {
    let mut names: Vec<_> = ABOUT.methods.keys().map(String::as_str).collect();
    names.sort_unstable();
    names
}

impl Shape {
    /// What is wrong with `value`, as "where: what", or nothing.
    pub fn check(&self, value: &Value) -> Result<(), String> {
        self.at("payload", value)
    }

    fn at(&self, path: &str, value: &Value) -> Result<(), String> {
        if value.is_null() && self.nullable {
            return Ok(());
        }
        if let Some(name) = &self.name {
            return ABOUT.types.get(name).map_or(Ok(()), |shape| shape.at(path, value));
        }
        if let Some(shapes) = &self.any_of {
            let mut why = String::new();
            for shape in shapes {
                match shape.at(path, value) {
                    Ok(()) => return Ok(()),
                    // The one that came closest says what is wrong.
                    Err(e) if e.len() > why.len() => why = e,
                    Err(_) => {}
                }
            }
            return Err(why);
        }
        if let Some(words) = &self.words {
            return if words.contains(value) { Ok(()) } else { Err(format!("{path}: {value} isn't one of {}", Value::from(words.clone()))) };
        }
        let wrong = |what: &str| Err(format!("{path}: expected {what}"));
        match self.r#type.as_deref() {
            Some("null") if !value.is_null() => wrong("nothing"),
            Some("string") => match value.as_str() {
                None => wrong("a string"),
                Some(s) if self.min_length.is_some_and(|n| s.encode_utf16().count() < n) => wrong("a longer string"),
                Some(s) if self.max_length.is_some_and(|n| s.encode_utf16().count() > n) => wrong("a shorter string"),
                Some(_) => Ok(()),
            },
            Some("boolean") if !value.is_boolean() => wrong("a boolean"),
            Some(kind @ ("integer" | "number")) => match value.as_f64() {
                None => wrong("a number"),
                Some(n) if kind == "integer" && n.fract() != 0.0 => wrong("a whole number"),
                Some(n) if self.minimum.is_some_and(|m| n < m) || self.above.is_some_and(|m| n <= m) => wrong("a larger number"),
                Some(n) if self.maximum.is_some_and(|m| n > m) => wrong("a smaller number"),
                Some(_) => Ok(()),
            },
            Some("array") => {
                let Some(list) = value.as_array() else { return wrong("a list") };
                if self.min_items.is_some_and(|n| list.len() < n) {
                    return wrong("more items");
                }
                if self.max_items.is_some_and(|n| list.len() > n) {
                    return wrong("fewer items");
                }
                match &self.items {
                    Some(shape) => list.iter().enumerate().try_for_each(|(i, x)| shape.at(&format!("{path}[{i}]"), x)),
                    None => Ok(()),
                }
            }
            Some("object") => {
                let Some(map) = value.as_object() else { return wrong("an object") };
                if let Some(shape) = &self.values {
                    return map.iter().try_for_each(|(k, x)| shape.at(&format!("{path}.{k}"), x));
                }
                self.properties.iter().flatten().try_for_each(|(k, shape)| match map.get(k) {
                    Some(x) => shape.at(&format!("{path}.{k}"), x),
                    None if shape.optional => Ok(()),
                    None => Err(format!("{path}.{k}: missing")),
                })
            }
            _ => Ok(()),
        }
    }
}

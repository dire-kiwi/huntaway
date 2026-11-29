//! JSON as the TypeScript handles it: numbers written as JavaScript writes them, fields read off unknown values, deep
//! equality that doesn't count key order, and the serde helpers for Effect's optional and nullable keys.

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

/// A number as a JSON value JavaScript would write the same: a whole number as an integer (`0`, not `0.0`).
pub fn js_value(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
        Value::from(n as i64)
    } else {
        serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number)
    }
}

/// Whitespace as JavaScript's `trim` takes it: Unicode's, but U+0085, and the byte order mark.
fn js_space(c: char) -> bool {
    c == '\u{FEFF}' || (c.is_whitespace() && c != '\u{85}')
}

/// `s.trim()` as JavaScript trims.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(js_space)
}

/// `s.trimEnd()` as JavaScript trims.
pub fn js_trim_end(s: &str) -> &str {
    s.trim_end_matches(js_space)
}

/// Whether `c` is JavaScript's `\s`.
pub fn is_js_space(c: char) -> bool {
    js_space(c)
}

/// `s.trimStart()` as JavaScript trims.
pub fn js_trim_start(s: &str) -> &str {
    s.trim_start_matches(js_space)
}

/// `JSON.stringify(value)` (the TypeScript's `jsonText`).
pub fn json_text(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// A string field of an unknown value, if it is a string that is not empty (`str`).
pub fn str_field<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    match value.as_object()?.get(name)? {
        Value::String(s) if !s.is_empty() => Some(s),
        _ => None,
    }
}

/// A field of an object; None for a value that isn't one, or lacks it.
pub fn field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value.as_object()?.get(name)
}

/// A whole number that is not negative (`uint`).
pub fn uint(value: Option<&Value>) -> Option<f64> {
    let n = value?.as_f64()?;
    (n.fract() == 0.0 && n >= 0.0).then_some(n)
}

/// Deep equality of JSON values (`sameJson`): the order of objects' keys doesn't count, and numbers are equal by value.
pub fn same_json(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same_json(a, b))
        }
        (Value::Object(x), Value::Object(y)) => same_map(x, y),
        _ => a == b,
    }
}

pub fn same_map(x: &Map<String, Value>, y: &Map<String, Value>) -> bool {
    x.len() == y.len()
        && x.iter()
            .all(|(k, v)| y.get(k).is_some_and(|w| same_json(v, w)))
}

/// `optionalKey(NullOr(T))`: absent (None), null (Some(None)), or a value.
pub mod nullable {
    use super::*;

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        d: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(d).map(Some)
    }
}

/// `optionalKey(Unknown)`: absent (None), or whatever it is, null included.
pub mod unknown {
    use super::*;

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
        Value::deserialize(d).map(Some)
    }
}

/// `optionalKey(T)`: absent (None) or a `T` (null refused, as Effect does).
pub mod some {
    use super::*;

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        d: D,
    ) -> Result<Option<T>, D::Error> {
        T::deserialize(d).map(Some)
    }
}

/// A nullable optional field's value: None for absent or null.
pub fn flat<T>(v: &Option<Option<T>>) -> Option<&T> {
    v.as_ref().and_then(Option::as_ref)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_as_javascript_writes_them() {
        assert_eq!(js_value(0.0).to_string(), "0");
        assert_eq!(js_value(0.5).to_string(), "0.5");
        assert_eq!(js_value(1200.0).to_string(), "1200");
        assert!(same_json(
            &json!({"a": 1, "b": [1.0]}),
            &json!({"b": [1], "a": 1.0})
        ));
        assert!(!same_json(&json!({"a": 1}), &json!({"a": 1, "b": 2})));
    }
}

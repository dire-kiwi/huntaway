//! JSON as the TypeScript handles it: numbers written as JavaScript writes them, fields read off unknown values, deep
//! equality that doesn't count key order, and the serde helpers for Effect's optional and nullable keys.
//!
//! What the agents and their CLIs write is read with `huntaway_store::json_text::from_str`, as `JSON.parse` reads it (a
//! lone surrogate escape, from text cut in UTF-16 units, as U+FFFD), never with serde_json's stricter `from_str`.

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

/// The id of a JSON-RPC response whose line still doesn't read as JSON: a whole-number `"id"` key at the top level of
/// an object that has no `"method"` key there. The request it answers then fails, rather than waiting for ever.
pub fn unreadable_response_id(line: &str) -> Option<u64> {
    let b = line.as_bytes();
    if b.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{') {
        return None;
    }
    let skip_space = |mut j: usize| {
        while b.get(j).is_some_and(u8::is_ascii_whitespace) {
            j += 1;
        }
        j
    };
    let (mut depth, mut i, mut id, mut method) = (0usize, 0usize, None, false);
    while i < b.len() {
        match b[i] {
            b'"' => {
                let start = i + 1;
                i = start;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                let key = &b[start..i.min(b.len())];
                i += 1;
                let colon = skip_space(i);
                if depth == 1 && b.get(colon) == Some(&b':') {
                    let at = skip_space(colon + 1);
                    match key {
                        b"method" => method = true,
                        b"id" => {
                            let digits = b[at..].iter().take_while(|c| c.is_ascii_digit()).count();
                            let whole = !matches!(b.get(at + digits), Some(b'.' | b'e' | b'E'));
                            id = line[at..at + digits].parse().ok().filter(|_| whole);
                        }
                        _ => {}
                    }
                }
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    if method { None } else { id }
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

    #[test]
    fn an_unreadable_responses_id() {
        // Not JSON (a stray comma), so only its id is read; braces and quotes in its strings don't count.
        let bad = r#"{"id": 7, "result": {"text": "a \"quoted\" {", "n": [1,]}}"#;
        assert_eq!(unreadable_response_id(bad), Some(7));
        assert_eq!(
            unreadable_response_id(r#"{"result": {"id": 3, x}, "id":12}"#),
            Some(12)
        );
        assert_eq!(unreadable_response_id(r#"{"id": 9"#), Some(9));
        // A request or notification of the agent's, an id that isn't a whole number, or not an object: none.
        assert_eq!(
            unreadable_response_id(r#"{"id": 4, "method": "x", x}"#),
            None
        );
        assert_eq!(unreadable_response_id(r#"{"id": "a", x}"#), None);
        assert_eq!(unreadable_response_id(r#"{"id": 2.5, x}"#), None);
        assert_eq!(unreadable_response_id(r#"[{"id": 4}, x]"#), None);
        assert_eq!(unreadable_response_id("not json"), None);
    }
}

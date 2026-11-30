//! `JSON.stringify` as the TypeScript's `toJson` writes a prompt's input: numbers as JavaScript writes them (`3`, not
//! `3.0`) and an object's integer keys first (huntaway-mcp's `js`, which this crate is below).

use huntaway_protocol::json::js_number;
use serde_json::{Map, Value};

fn index(key: &str) -> Option<u32> {
    let n: u32 = key.parse().ok()?;
    (n != u32::MAX && n.to_string() == key).then_some(n)
}

/// An object's keys in JavaScript's order.
fn keys(o: &Map<String, Value>) -> Vec<&String> {
    let mut ints: Vec<(&String, u32)> = o.keys().filter_map(|k| index(k).map(|n| (k, n))).collect();
    ints.sort_by_key(|(_, n)| *n);
    let mut out: Vec<&String> = ints.into_iter().map(|(k, _)| k).collect();
    out.extend(o.keys().filter(|k| index(k).is_none()));
    out
}

/// `JSON.stringify(v)`.
pub fn stringify(v: &Value) -> String {
    let mut out = String::new();
    write(v, &mut out);
    out
}

fn write(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                out.push_str(&n.to_string())
            } else {
                out.push_str(&js_number::text(n.as_f64().unwrap_or(f64::NAN)))
            }
        }
        Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap_or_default()),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(item, out);
            }
            out.push(']');
        }
        Value::Object(o) => {
            out.push('{');
            for (i, k) in keys(o).into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push(':');
                write(&o[k.as_str()], out);
            }
            out.push('}');
        }
    }
}

/// A stored input: its JSON, or the text itself when it isn't JSON (a row an old board wrote).
pub fn parsed(text: &str) -> Value {
    huntaway_store::json_text::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}

/// Whether `v` is a JSON object (`Predicate.isObject` and not an array, as the TypeScript asks it).
pub fn object(v: &Value) -> Option<&Map<String, Value>> {
    v.as_object()
}

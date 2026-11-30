//! What the github area needs of JavaScript's rules: `JSON.stringify` (numbers as JavaScript writes them, an object's
//! integer keys first), `trimEnd`/`trimStart`, and `String(n)` of a JSON number. (`huntaway_mcp::js` has the same
//! writer; this crate sits below it.)

use huntaway_protocol::json::js_number;
use serde_json::{Map, Value};

pub use crate::changes::{js_trim, js_ws};

/// `s.trimEnd()`.
pub fn trim_end(s: &str) -> &str {
    s.trim_end_matches(js_ws)
}

/// `s.trimStart()`.
pub fn trim_start(s: &str) -> &str {
    s.trim_start_matches(js_ws)
}

/// `JSON.stringify(v)`.
pub fn stringify(v: &Value) -> String {
    let mut out = String::new();
    write(v, None, 0, &mut out);
    out
}

/// `JSON.stringify(v, null, 2)`.
pub fn pretty(v: &Value) -> String {
    let mut out = String::new();
    write(v, Some(2), 0, &mut out);
    out
}

/// `String(n)` of a JSON number.
pub fn number(n: &serde_json::Number) -> String {
    if n.is_i64() || n.is_u64() {
        n.to_string()
    } else {
        js_number::text(n.as_f64().unwrap_or(f64::NAN))
    }
}

fn index(key: &str) -> Option<u32> {
    let n: u32 = key.parse().ok()?;
    (n != u32::MAX && n.to_string() == key).then_some(n)
}

/// An object's keys in JavaScript's order.
pub fn keys(o: &Map<String, Value>) -> Vec<&String> {
    let mut ints: Vec<(&String, u32)> = o.keys().filter_map(|k| index(k).map(|n| (k, n))).collect();
    ints.sort_by_key(|(_, n)| *n);
    let mut out: Vec<&String> = ints.into_iter().map(|(k, _)| k).collect();
    out.extend(o.keys().filter(|k| index(k).is_none()));
    out
}

fn newline(indent: Option<usize>, depth: usize, out: &mut String) {
    if let Some(i) = indent {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', i * depth));
    }
}

fn write(v: &Value, indent: Option<usize>, depth: usize, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&number(n)),
        Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap_or_default()),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                newline(indent, depth + 1, out);
                write(item, indent, depth + 1, out);
            }
            newline(indent, depth, out);
            out.push(']');
        }
        Value::Object(o) => {
            if o.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, k) in keys(o).into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                newline(indent, depth + 1, out);
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push(':');
                if indent.is_some() {
                    out.push(' ');
                }
                write(&o[k.as_str()], indent, depth + 1, out);
            }
            newline(indent, depth, out);
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_javascript_writes_it() {
        let v: Value =
            serde_json::from_str(r#"{"b":1.0,"7":[],"a":{},"0":[1.5,1e21,"\u001f"]}"#).unwrap();
        assert_eq!(
            stringify(&v),
            r#"{"0":[1.5,1e+21,"\u001f"],"7":[],"b":1,"a":{}}"#
        );
        assert_eq!(trim_end(" a \n"), " a");
        assert_eq!(trim_start("\u{feff} a "), "a ");
    }
}

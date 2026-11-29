//! JSON as JavaScript's `JSON.stringify` writes it, where serde's writer differs: numbers (`3`, not `3.0`; `1e+21`),
//! and an object's integer keys (`"0"`, `"7"`) first, in numeric order, as every JavaScript object keeps them. The
//! adapter's lines are written with it, so they are the TypeScript adapter's bytes. (`huntaway_mcp::js` is the same,
//! in a crate above this one.)

use huntaway_protocol::json::js_number;
use serde_json::{Map, Value};

/// `JSON.stringify(v)`.
pub fn stringify(v: &Value) -> String {
    let mut out = String::new();
    write(v, &mut out);
    out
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

fn number(n: &serde_json::Number) -> String {
    if n.is_i64() || n.is_u64() {
        n.to_string()
    } else {
        js_number::text(n.as_f64().unwrap_or(f64::NAN))
    }
}

fn write(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&number(n)),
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
    }
}

//! A tool's arguments decoded as the TypeScript's `toolHandler` decodes them (mcp/McpServers.ts:
//! `Schema.decodeUnknownEffect(Schema.toCodecJson(tool.parametersSchema))`, effect 4.1.4), with Effect's message for the
//! first thing wrong: `Expected string\n  at ["task_id"]`, `Missing key\n  at ["question"]`, `Expected "a" | "b"`.
//!
//! The schemas are `src/fixtures/params.json`, written by `scripts/fixtures.mjs` from the TypeScript tool definitions:
//! each node of a tool's parameters schema (its kind, what it expects, its checks), which this module walks as Effect's
//! parser does: a struct's keys in its order and then its index signature's, an array's items and then its checks, a
//! union's members picked by the input's type (and a literal member by its value), a number's JSON forms (a number, or
//! `"Infinity"`, `"-Infinity"`, `"NaN"`), and excess keys ignored. `tests/decode.rs` holds it to Effect's messages for
//! thousands of arguments the script made.
//!
//! It checks; it doesn't transform. A handler reads the arguments it was given once they pass (they are the decoded
//! value but for numbers given as `"Infinity"`, which no check here lets through where it matters).

use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::{Map, Value};

/// A node of a parameters schema (`scripts/fixtures.mjs` `node`).
#[derive(Debug, Clone, Deserialize)]
pub struct Node {
    #[serde(rename = "type")]
    pub kind: Kind,
    /// What it expects, as Effect says it (`getExpected`): `string`, `"a" | "b"`, `object | null`.
    pub expected: String,
    #[serde(default)]
    pub checks: Vec<Check>,
    /// A literal's value.
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub props: Vec<Prop>,
    /// An object's index signatures' values (their keys are strings).
    #[serde(default)]
    pub index: Vec<Node>,
    #[serde(default)]
    pub elements: Vec<Element>,
    #[serde(default)]
    pub rest: Vec<Node>,
    #[serde(default)]
    pub members: Vec<Node>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    String,
    Number,
    Boolean,
    Null,
    Unknown,
    Never,
    Literal,
    Object,
    Array,
    Union,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Prop {
    pub name: String,
    pub optional: bool,
    pub schema: Node,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Element {
    pub optional: bool,
    pub schema: Node,
}

/// A filter (`Schema.check`): its representation's id (`isInt`, `isBetween`…; `none` for one that passes anything) and
/// payload, and what it expects.
#[derive(Debug, Clone, Deserialize)]
pub struct Check {
    pub id: String,
    #[serde(default)]
    pub payload: Map<String, Value>,
    #[serde(default)]
    pub expected: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ServerParams {
    server: String,
    tools: Vec<ToolParams>,
}

#[derive(Debug, Clone, Deserialize)]
struct ToolParams {
    name: String,
    params: Node,
}

/// The recorded schemas.
pub const PARAMS_JSON: &str = include_str!("fixtures/params.json");

fn catalog() -> &'static [ServerParams] {
    static CATALOG: OnceLock<Vec<ServerParams>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        serde_json::from_str(PARAMS_JSON)
            .expect("src/fixtures/params.json is the fixtures script's")
    })
}

/// A built-in server's tool's parameters schema.
pub fn params(server: &str, tool: &str) -> Option<&'static Node> {
    catalog()
        .iter()
        .find(|s| s.server == server)?
        .tools
        .iter()
        .find(|t| t.name == tool)
        .map(|t| &t.params)
}

/// A step of an issue's path: a key or an index.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    Key(String),
    Index(usize),
}

/// One thing wrong, where.
#[derive(Debug, Clone)]
struct Issue {
    path: Vec<Step>,
    message: String,
}

/// What Effect's default formatter makes of the issues: each message, with ``\n  at ["a"][0]`` when it has a path.
fn format(issues: &[Issue]) -> String {
    issues
        .iter()
        .map(|i| {
            if i.path.is_empty() {
                i.message.clone()
            } else {
                let mut at = String::new();
                for s in &i.path {
                    match s {
                        Step::Key(k) => {
                            at.push('[');
                            at.push_str(&serde_json::to_string(k).unwrap_or_default());
                            at.push(']');
                        }
                        Step::Index(n) => at.push_str(&format!("[{n}]")),
                    }
                }
                format!("{}\n  at {at}", i.message)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Checks `value` against `node`: Effect's message for what is wrong, if anything is.
pub fn decode(node: &Node, value: &Value) -> Result<(), String> {
    let mut path = Vec::new();
    go(node, value, &mut path).map_err(|issues| format(&issues))
}

fn fail(path: &[Step], message: String) -> Result<(), Vec<Issue>> {
    Err(vec![Issue {
        path: path.to_vec(),
        message,
    }])
}

fn expected(node: &Node, path: &[Step]) -> Result<(), Vec<Issue>> {
    fail(path, format!("Expected {}", node.expected))
}

/// JavaScript's `typeof`, with `null` and arrays told apart (`getRuntimeType`).
fn runtime_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// The input types a union member is tried for (`getCandidateTypes`).
fn candidate_types(node: &Node, out: &mut Vec<&'static str>) {
    const ALL: [&str; 6] = ["null", "string", "number", "boolean", "object", "array"];
    match node.kind {
        Kind::Null => out.push("null"),
        Kind::String => out.push("string"),
        Kind::Number => out.push("number"),
        Kind::Boolean => out.push("boolean"),
        Kind::Array => out.push("array"),
        Kind::Object if !node.props.is_empty() || !node.index.is_empty() => out.push("object"),
        Kind::Object => out.extend(ALL.iter().filter(|t| **t != "null")),
        Kind::Literal => out.push(node.value.as_ref().map(runtime_type).unwrap_or("null")),
        Kind::Union => node.members.iter().for_each(|m| candidate_types(m, out)),
        Kind::Unknown => out.extend(ALL),
        Kind::Never => {}
    }
}

/// Two JSON values the same as JavaScript's `===` has them (numbers by value).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

/// A string's length as JavaScript counts it, in UTF-16 code units.
fn js_length(s: &str) -> usize {
    s.encode_utf16().count()
}

/// The keys of an object in JavaScript's order: integer-like keys ascending, then the rest as they came.
fn js_keys(o: &Map<String, Value>) -> Vec<&String> {
    let index = |k: &str| -> Option<u32> {
        if k == "0"
            || (!k.starts_with('0') && !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()))
        {
            k.parse::<u32>().ok().filter(|n| *n < u32::MAX)
        } else {
            None
        }
    };
    let mut ints: Vec<(&String, u32)> = o.keys().filter_map(|k| index(k).map(|n| (k, n))).collect();
    ints.sort_by_key(|(_, n)| *n);
    let mut keys: Vec<&String> = ints.into_iter().map(|(k, _)| k).collect();
    keys.extend(o.keys().filter(|k| index(k).is_none()));
    keys
}

fn go(node: &Node, value: &Value, path: &mut Vec<Step>) -> Result<(), Vec<Issue>> {
    match node.kind {
        Kind::Unknown => {}
        Kind::Never => return expected(node, path),
        Kind::Null => {
            if !value.is_null() {
                return expected(node, path);
            }
        }
        Kind::Boolean => {
            if !value.is_boolean() {
                return expected(node, path);
            }
        }
        Kind::String => {
            let Value::String(s) = value else {
                return expected(node, path);
            };
            return checks(node, Measured::Length(js_length(s)), path);
        }
        Kind::Number => {
            // JSON's number: a number, or (for a number that may be one JSON can't hold) one as its name. A finite
            // number or an integer (`Schema.Finite`, `Schema.Int`) is a number only.
            let finite = node
                .checks
                .iter()
                .any(|c| c.id == "isFinite" || c.id == "isInt");
            let n = match value {
                Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
                Value::String(s) if !finite && s == "Infinity" => f64::INFINITY,
                Value::String(s) if !finite && s == "-Infinity" => f64::NEG_INFINITY,
                Value::String(s) if !finite && s == "NaN" => f64::NAN,
                _ => return expected(node, path),
            };
            return checks(node, Measured::Number(n), path);
        }
        Kind::Literal => {
            if !node.value.as_ref().is_some_and(|v| same(v, value)) {
                return expected(node, path);
            }
        }
        Kind::Object => {
            let Value::Object(o) = value else {
                // A struct of no keys takes anything but null.
                if node.props.is_empty() && node.index.is_empty() && !value.is_null() {
                    return checks(node, Measured::None, path);
                }
                return expected(node, path);
            };
            for p in &node.props {
                path.push(Step::Key(p.name.clone()));
                let found = match o.get(&p.name) {
                    None if p.optional => Ok(()),
                    None => fail(path, "Missing key".into()),
                    Some(v) => go(&p.schema, v, path),
                };
                path.pop();
                found?;
            }
            if !node.index.is_empty() {
                for key in js_keys(o) {
                    if node.props.iter().any(|p| &p.name == key) {
                        continue;
                    }
                    path.push(Step::Key(key.clone()));
                    let found = node
                        .index
                        .iter()
                        .try_for_each(|i| go(i, &o[key.as_str()], path));
                    path.pop();
                    found?;
                }
            }
            return checks(node, Measured::Length(o.len()), path);
        }
        Kind::Array => {
            let Value::Array(items) = value else {
                return expected(node, path);
            };
            for (n, item) in items.iter().enumerate() {
                let schema = match node.elements.get(n) {
                    Some(e) => Some(&e.schema),
                    None => node.rest.first(),
                };
                let Some(schema) = schema else {
                    path.push(Step::Index(n));
                    let r = fail(path, "Unexpected key".into());
                    path.pop();
                    return r;
                };
                path.push(Step::Index(n));
                let found = go(schema, item, path);
                path.pop();
                found?;
            }
            if let Some(n) = node
                .elements
                .iter()
                .position(|e| !e.optional)
                .filter(|n| *n >= items.len())
            {
                path.push(Step::Index(n));
                let r = fail(path, "Missing key".into());
                path.pop();
                return r;
            }
            return checks(node, Measured::Length(items.len()), path);
        }
        Kind::Union => {
            let kind = runtime_type(value);
            let candidates: Vec<&Node> = node
                .members
                .iter()
                .filter(|m| {
                    if m.kind == Kind::Literal {
                        return m.value.as_ref().is_some_and(|v| same(v, value));
                    }
                    let mut types = Vec::new();
                    candidate_types(m, &mut types);
                    types.contains(&kind)
                })
                .collect();
            if candidates.is_empty() {
                return expected(node, path);
            }
            let mut issues = Vec::new();
            for c in candidates {
                match go(c, value, path) {
                    Ok(()) => return checks(node, Measured::None, path),
                    Err(e) => issues.extend(e),
                }
            }
            return Err(issues);
        }
    }
    checks(node, Measured::None, path)
}

/// What a node's checks read of the value.
enum Measured {
    None,
    Number(f64),
    Length(usize),
}

fn num(payload: &Map<String, Value>, key: &str) -> f64 {
    payload.get(key).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

/// The node's checks, in order: the first that fails is the issue.
fn checks(node: &Node, measured: Measured, path: &[Step]) -> Result<(), Vec<Issue>> {
    for c in &node.checks {
        let p = &c.payload;
        let ok = match (&measured, c.id.as_str()) {
            (_, "none") => true,
            (Measured::Number(n), "isInt") => {
                n.is_finite() && n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0
            }
            (Measured::Number(n), "isFinite") => n.is_finite(),
            (Measured::Number(n), "isGreaterThanOrEqualTo") => *n >= num(p, "minimum"),
            (Measured::Number(n), "isLessThanOrEqualTo") => *n <= num(p, "maximum"),
            (Measured::Number(n), "isBetween") => {
                *n >= num(p, "minimum") && *n <= num(p, "maximum")
            }
            (Measured::Length(l), "isMinLength") => (*l as f64) >= num(p, "minLength"),
            (Measured::Length(l), "isMaxLength") => (*l as f64) <= num(p, "maxLength"),
            _ => true,
        };
        if !ok {
            return fail(path, format!("Expected {}", c.expected));
        }
    }
    Ok(())
}

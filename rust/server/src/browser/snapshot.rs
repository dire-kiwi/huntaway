//! A page as an outline of what is on it, from the browser's accessibility tree: each thing with a ref to act on it by.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

const GROUPING: [&str; 10] =
    ["generic", "none", "presentation", "InlineTextBox", "LineBreak", "Ignored", "IgnoredRole", "LayoutTable", "LayoutTableRow", "LayoutTableCell"];
const STATES: [&str; 10] = ["checked", "selected", "expanded", "pressed", "disabled", "focused", "required", "invalid", "readonly", "modal"];
const VALUED: [&str; 4] = ["level", "valuetext", "autocomplete", "haspopup"];
const MOST_LINES: usize = 1500;

fn plain(v: &Value) -> String {
    match &v["value"] {
        Value::String(s) => s.clone(),
        v @ (Value::Number(_) | Value::Bool(_)) => v.to_string(),
        _ => String::new(),
    }
}
fn clip(text: &str) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::platform::text::clip(&one, 201)
}
fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

fn property(p: &Value) -> Option<String> {
    let (name, v) = (p["name"].as_str()?, &p["value"]["value"]);
    if STATES.contains(&name) {
        return match v {
            Value::Bool(true) => Some(name.into()),
            Value::String(s) if s == "true" => Some(name.into()),
            Value::String(s) if s == "mixed" => Some(format!("{name}=mixed")),
            _ => None,
        };
    }
    match v {
        _ if !VALUED.contains(&name) => None,
        Value::Null | Value::Bool(false) => None,
        Value::String(s) if s.is_empty() || s == "false" => None,
        Value::String(s) => Some(format!("{name}={s}")),
        v => Some(format!("{name}={v}")),
    }
}

struct Node {
    role: String,
    name: String,
    value: String,
    ignored: bool,
    children: Vec<String>,
    backend: Option<i64>,
    properties: Vec<String>,
}
fn node(raw: &Value) -> Option<(String, Node)> {
    let list = |key: &str| raw[key].as_array().into_iter().flatten();
    let node = Node {
        role: plain(&raw["role"]),
        name: clip(&plain(&raw["name"])),
        value: clip(&plain(&raw["value"])),
        ignored: raw["ignored"] == true,
        children: list("childIds").filter_map(|c| c.as_str().map(str::to_owned)).collect(),
        backend: raw["backendDOMNodeId"].as_i64(),
        properties: list("properties").filter_map(property).collect(),
    };
    Some((raw["nodeId"].as_str()?.to_owned(), node))
}

/// The thing a ref (`e12`) is of.
pub fn reference(text: &str) -> Option<i64> {
    let text = text.trim();
    let digits = text.strip_prefix('e').unwrap_or(text);
    digits.bytes().all(|b| b.is_ascii_digit()).then(|| digits.parse().ok())?
}

struct Outline<'a> {
    all: HashMap<&'a str, &'a Node>,
    lines: Vec<String>,
    left: usize,
}
impl<'a> Outline<'a> {
    fn children(&self, n: &'a Node, into: &mut Vec<&'a Node>) {
        n.children.iter().filter_map(|c| self.all.get(c.as_str()).copied()).for_each(|c| self.placed(c, into));
    }
    /// What stands where a node is: itself, or what is in it when it only groups.
    fn placed(&self, n: &'a Node, into: &mut Vec<&'a Node>) {
        if n.ignored || GROUPING.contains(&n.role.as_str()) || n.role == "RootWebArea" { self.children(n, into) } else { into.push(n) }
    }
    fn visit(&mut self, n: &'a Node, depth: usize, said: &str) {
        if self.lines.len() >= MOST_LINES {
            self.left += 1;
            return;
        }
        let indent = "  ".repeat(depth);
        if n.role == "StaticText" {
            if !n.name.is_empty() && !said.contains(&n.name) {
                self.lines.push(format!("{indent}- text: {}", n.name));
            }
            return;
        }
        let mut kids = vec![];
        self.children(n, &mut kids);
        let only = match kids.as_slice() {
            [one] if one.role == "StaticText" && n.name.is_empty() => Some(&one.name),
            _ => None,
        };
        let mut line = format!("{indent}- {}", n.role);
        if !n.name.is_empty() {
            line += &format!(" {}", quoted(&n.name));
        }
        if !n.value.is_empty() && n.value != n.name {
            line += &format!(" value={}", quoted(&n.value));
        }
        if !n.properties.is_empty() {
            line += &format!(" [{}]", n.properties.join(", "));
        }
        if let Some(id) = n.backend {
            line += &format!(" [ref=e{id}]");
        }
        if let Some(only) = only {
            line += &format!(": {only}");
        }
        self.lines.push(line);
        if only.is_none() {
            let said = format!("{}\n{}", n.name, n.value);
            kids.into_iter().for_each(|k| self.visit(k, depth + 1, &said));
        }
    }
}

pub fn outline(nodes: &[Value]) -> String {
    let all: Vec<(String, Node)> = nodes.iter().filter_map(node).collect();
    let inside: HashSet<&str> = all.iter().flat_map(|(_, n)| n.children.iter().map(String::as_str)).collect();
    let mut out = Outline { all: all.iter().map(|(id, n)| (id.as_str(), n)).collect(), lines: vec![], left: 0 };
    let mut top = vec![];
    all.iter().filter(|(id, _)| !inside.contains(id.as_str())).for_each(|(_, n)| out.placed(n, &mut top));
    top.into_iter().for_each(|n| out.visit(n, 0, ""));
    if out.left > 0 {
        out.lines.push(format!("[… {} more not shown: scroll to the part you want, or read it with evaluate]", out.left));
    }
    out.lines.join("\n")
}

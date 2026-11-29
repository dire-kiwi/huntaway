//! A page as the agent reads it (apps/server/src/browser/snapshot.ts): Chrome's accessibility tree
//! (`Accessibility.getFullAXTree`) as an indented outline, one line per thing that matters, each with a ref
//! (`e<backend node id>`) that `click`, `type` and `scroll` take back. Nodes that only group (`generic`, `none`) and
//! ignored nodes give their place to their children; text a named node already says isn't repeated; a node whose only
//! child is text says it on its own line.

use std::collections::{HashMap, HashSet};

use huntaway_mcp::js;
use serde_json::Value;

/// Roles that only group: their children take their place.
const GROUPING: &[&str] = &[
    "generic",
    "none",
    "presentation",
    "InlineTextBox",
    "LineBreak",
    "Ignored",
    "IgnoredRole",
    "LayoutTable",
    "LayoutTableRow",
    "LayoutTableCell",
];
/// Boolean states worth saying, and the ones said with their value.
const STATES: &[&str] = &[
    "checked", "selected", "expanded", "pressed", "disabled", "focused", "required", "invalid",
    "readonly", "modal",
];
const VALUED: &[&str] = &["level", "valuetext", "autocomplete", "haspopup"];

/// The most lines a snapshot gives; the rest are counted.
pub const SNAPSHOT_MAX_LINES: usize = 1500;
/// The longest a name or a text is shown.
const TEXT_MAX: usize = 200;

struct AxNode {
    id: String,
    role: String,
    name: String,
    value: String,
    ignored: bool,
    children: Vec<String>,
    backend: Option<i64>,
    props: Vec<String>,
}

fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object()?.get(key)
}

/// `text`: a `{value}`'s string, number or boolean, as text.
fn text(v: Option<&Value>) -> String {
    match v.and_then(|v| field(v, "value")) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => js::number(n),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// Whitespace runs as one space, trimmed, at most [`TEXT_MAX`] characters.
fn clip(s: &str) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > TEXT_MAX {
        format!("{}…", one.chars().take(TEXT_MAX).collect::<String>())
    } else {
        one
    }
}

fn quoted(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

fn props_of(raw: &Value) -> Vec<String> {
    let Some(Value::Array(list)) = field(raw, "properties") else {
        return vec![];
    };
    let mut out = Vec::new();
    for p in list {
        let Some(name) = field(p, "name").and_then(Value::as_str) else {
            continue;
        };
        let v = field(p, "value").and_then(|v| field(v, "value"));
        if STATES.contains(&name) {
            match v {
                Some(Value::Bool(true)) => out.push(name.to_owned()),
                Some(Value::String(s)) if s == "true" => out.push(name.to_owned()),
                Some(Value::String(s)) if s == "mixed" => out.push(format!("{name}=mixed")),
                _ => {}
            }
        } else if VALUED.contains(&name) {
            let shown = match v {
                None | Some(Value::Bool(false)) => continue,
                Some(Value::String(s)) if s.is_empty() || s == "false" => continue,
                Some(Value::String(s)) => s.clone(),
                Some(Value::Number(n)) => js::number(n),
                Some(other) => js::stringify(other),
            };
            out.push(format!("{name}={shown}"));
        }
    }
    out
}

fn node_of(raw: &Value) -> Option<AxNode> {
    let id = field(raw, "nodeId")?.as_str()?.to_owned();
    let children = match field(raw, "childIds") {
        Some(Value::Array(c)) => c
            .iter()
            .filter_map(|c| c.as_str().map(str::to_owned))
            .collect(),
        _ => vec![],
    };
    let backend = field(raw, "backendDOMNodeId").and_then(|b| {
        b.as_i64()
            .or_else(|| b.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
    });
    Some(AxNode {
        id,
        role: text(field(raw, "role")),
        name: clip(&text(field(raw, "name"))),
        value: clip(&text(field(raw, "value"))),
        ignored: field(raw, "ignored") == Some(&Value::Bool(true)),
        children,
        backend,
        props: props_of(raw),
    })
}

/// A ref the agent gives back (`e123`, or `123`): the backend node id, or None.
pub fn parse_ref(r: &str) -> Option<i64> {
    let t = r.trim();
    let digits = t.strip_prefix('e').unwrap_or(t);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Number("…") of a long run of digits is a float; past i64 there's no node anyway.
    digits.parse::<i64>().ok()
}

/// Whether a node has a line of its own (else its children take its place).
fn shown(n: &AxNode) -> bool {
    !n.ignored && !GROUPING.contains(&n.role.as_str()) && n.role != "RootWebArea"
}

struct Outline<'a> {
    by_id: HashMap<&'a str, &'a AxNode>,
    lines: Vec<String>,
    left: usize,
    max: usize,
}

impl<'a> Outline<'a> {
    /// The nodes `n`'s place goes to: itself if it's shown, else its shown descendants.
    fn children_of(&self, n: &'a AxNode) -> Vec<&'a AxNode> {
        n.children
            .iter()
            .filter_map(|c| self.by_id.get(c.as_str()).copied())
            .flat_map(|c| self.placed(c))
            .collect()
    }

    fn placed(&self, n: &'a AxNode) -> Vec<&'a AxNode> {
        if shown(n) {
            vec![n]
        } else {
            self.children_of(n)
        }
    }

    fn visit(&mut self, n: &'a AxNode, depth: usize, said: &str) {
        if self.lines.len() >= self.max {
            self.left += 1;
            return;
        }
        let indent = "  ".repeat(depth);
        if n.role == "StaticText" {
            if !n.name.is_empty() && !said.contains(n.name.as_str()) {
                self.lines.push(format!("{indent}- text: {}", n.name));
            }
            return;
        }
        let kids = self.children_of(n);
        let only_text = (kids.len() == 1 && kids[0].role == "StaticText" && n.name.is_empty())
            .then(|| kids[0].name.clone());
        let mut line = format!("{indent}- {}", n.role);
        if !n.name.is_empty() {
            line.push_str(&format!(" {}", quoted(&n.name)));
        }
        if !n.value.is_empty() && n.value != n.name {
            line.push_str(&format!(" value={}", quoted(&n.value)));
        }
        if !n.props.is_empty() {
            line.push_str(&format!(" [{}]", n.props.join(", ")));
        }
        if let Some(b) = n.backend {
            line.push_str(&format!(" [ref=e{b}]"));
        }
        if let Some(t) = &only_text
            && !t.is_empty()
        {
            line.push_str(&format!(": {t}"));
        }
        self.lines.push(line);
        if only_text.is_some() {
            return;
        }
        let said = format!("{}\n{}", n.name, n.value);
        for k in kids {
            self.visit(k, depth + 1, &said);
        }
    }
}

/// The outline of `nodes` (`Accessibility.getFullAXTree`'s), at most `max_lines` lines.
pub fn format_snapshot(nodes: &[Value], max_lines: usize) -> String {
    let all: Vec<AxNode> = nodes.iter().filter_map(node_of).collect();
    let child_ids: HashSet<&str> = all
        .iter()
        .flat_map(|n| n.children.iter().map(String::as_str))
        .collect();
    let mut o = Outline {
        by_id: all.iter().map(|n| (n.id.as_str(), n)).collect(),
        lines: vec![],
        left: 0,
        max: max_lines,
    };
    for r in all.iter().filter(|n| !child_ids.contains(n.id.as_str())) {
        for k in o.placed(r) {
            o.visit(k, 0, "");
        }
    }
    if o.left > 0 {
        o.lines.push(format!(
            "[… {} more not shown: scroll to the part you want, or read it with evaluate]",
            o.left
        ));
    }
    o.lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: &str, role: &str, name: &str, children: &[&str], backend: Option<i64>) -> Value {
        let mut n = json!({
            "nodeId": id,
            "role": {"type": "role", "value": role},
            "name": {"type": "computedString", "value": name},
            "childIds": children,
        });
        if let Some(b) = backend {
            n["backendDOMNodeId"] = json!(b);
        }
        n
    }

    #[test]
    fn groups_give_their_place_text_isnt_repeated_and_lines_are_counted() {
        let mut heading = node("3", "heading", "Sign up", &["4"], Some(12));
        heading["properties"] = json!([
            {"name": "level", "value": {"type": "integer", "value": 1}},
            {"name": "focused", "value": {"type": "boolean", "value": false}},
            {"name": "expanded", "value": {"type": "tristate", "value": "mixed"}}
        ]);
        let mut field = node("6", "textbox", "Name", &[], Some(20));
        field["value"] = json!({"type": "string", "value": "  old\n value "});
        let nodes = vec![
            node("1", "RootWebArea", "Form", &["2"], Some(1)),
            node("2", "generic", "", &["3", "5", "6"], Some(2)),
            heading,
            node("4", "StaticText", "Sign up", &[], Some(13)),
            node("5", "paragraph", "", &["7"], Some(14)),
            field,
            node("7", "StaticText", "The end", &[], Some(15)),
        ];
        assert_eq!(
            format_snapshot(&nodes, SNAPSHOT_MAX_LINES),
            [
                r#"- heading "Sign up" [level=1, expanded=mixed] [ref=e12]"#,
                "- paragraph [ref=e14]: The end",
                r#"- textbox "Name" value="old value" [ref=e20]"#,
            ]
            .join("\n")
        );
        // As the TypeScript counts: every node visited past the last line, the heading's text among them.
        assert_eq!(
            format_snapshot(&nodes, 1),
            [
                r#"- heading "Sign up" [level=1, expanded=mixed] [ref=e12]"#,
                "[… 3 more not shown: scroll to the part you want, or read it with evaluate]",
            ]
            .join("\n")
        );
    }

    #[test]
    fn refs() {
        assert_eq!(parse_ref("e12"), Some(12));
        assert_eq!(parse_ref(" 7 "), Some(7));
        assert_eq!(parse_ref("button"), None);
        assert_eq!(parse_ref("e"), None);
    }
}

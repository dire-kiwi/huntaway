//! A project's workflows (packages/contracts/src/workflow.ts).

pub mod edit;
mod layout;
pub mod presets;
pub mod said;
pub mod shape;
pub mod template;

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A step, with all there is to its kind in `more`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Node {
    pub id: String,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    #[serde(flatten)]
    pub more: Map<String, Value>,
}

impl Node {
    pub fn said(&self, key: &str) -> &str {
        self.more.get(key).and_then(Value::as_str).unwrap_or_default()
    }

    pub fn is_column(&self, status: &str) -> bool {
        self.kind == "column" && self.said("status") == status
    }
}

/// From a way out of a step to the next, or to one of its inputs when it carries a value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Edge {
    pub from: String,
    pub port: String,
    pub to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl Graph {
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// Whether agents have steps between In review and the next column.
    pub fn reviews(&self) -> bool {
        let Some(start) = self.nodes.iter().find(|n| n.is_column("in_review")) else { return false };
        let (mut seen, mut todo) = (BTreeSet::from([start.id.as_str()]), vec![start.id.as_str()]);
        while let Some(id) = todo.pop() {
            for e in self.edges.iter().filter(|e| e.from == id && e.input.is_none()) {
                let Some(n) = self.node(&e.to).filter(|n| n.kind != "column" && !seen.contains(n.id.as_str())) else { continue };
                if n.kind == "agent" {
                    return true;
                }
                seen.insert(&n.id);
                todo.push(&n.id);
            }
        }
        false
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub graph: Graph,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn graph(edges: Value) -> Graph {
        let nodes = json!([
            { "id": "r", "kind": "column", "status": "in_review", "x": 0, "y": 0, "prompt": "" },
            { "id": "c", "kind": "condition", "check": "changed", "x": 1, "y": 0 },
            { "id": "a", "kind": "agent", "name": "Review", "x": 2, "y": 0 },
            { "id": "d", "kind": "column", "status": "done", "x": 3, "y": 0 },
        ]);
        serde_json::from_value(json!({ "nodes": nodes, "edges": edges })).unwrap()
    }

    #[test]
    fn agents_review_between_two_columns() {
        let edge = |from: &str, to: &str| json!({ "from": from, "port": "out", "to": to });
        assert!(graph(json!([edge("r", "c"), edge("c", "a")])).reviews());
        assert!(graph(json!([edge("r", "c"), edge("c", "r"), edge("c", "a")])).reviews(), "a way back isn't gone round for ever");
        assert!(!graph(json!([edge("r", "d"), edge("d", "a")])).reviews(), "that one is another column's");
        assert!(!graph(json!([{ "from": "r", "port": "next", "to": "a", "input": "prompt" }])).reviews(), "a value isn't a way");
    }

    #[test]
    fn a_step_keeps_what_isnt_known_of_it() {
        let one = json!({ "id": "a", "kind": "agent", "x": 1.5, "y": 0.0, "name": "Review", "skills": ["tldr"], "later": { "a": 1 } });
        let node: Node = serde_json::from_value(one.clone()).unwrap();
        assert_eq!(serde_json::to_value(node).unwrap(), one);
    }
}

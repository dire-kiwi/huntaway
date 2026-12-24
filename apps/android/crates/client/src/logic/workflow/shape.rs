//! What steps are drawn as, and what goes out of them and into them (apps/web/src/components/settings/workflows/graph.ts).

use super::{Edge, Graph, Node};

pub const WIDTH: f64 = 180.0;
/// How much of a step is above its ways out and in.
pub const HEAD: f64 = 46.0;
pub const PORT: f64 = 18.0;
/// Where the way into a step is.
pub const IN_Y: f64 = 15.0;

/// The ways out of an A/B test.
pub const PATHS: [&str; 8] = ["a", "b", "c", "d", "e", "f", "g", "h"];
pub const MOST_WEIGHT: f64 = 1000.0;
/// How often in a row a line back into In progress gives the agent its work again.
pub const ROUNDS: u32 = 3;
const MOST_JOINED: f64 = 8.0;

/// The names that a template has values for, those without a dot.
pub fn template_inputs(t: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    let mut rest = t;
    while let Some(at) = rest.find("{{") {
        let inner = &rest[at + 2..];
        let trimmed = inner.trim_start();
        let len = trimmed.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(trimmed.len());
        let (name, after) = trimmed.split_at(len);
        let after = after.trim_start();
        if name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && after.starts_with("}}") {
            if !all.iter().any(|n| n == name) {
                all.push(name.to_owned());
            }
            rest = &after[2..];
        } else {
            // A third brace can still begin one.
            rest = &rest[at + 1..];
        }
    }
    all
}

fn owned(all: &[&str]) -> Vec<String> {
    all.iter().map(|s| (*s).to_owned()).collect()
}

impl Node {
    pub fn num(&self, key: &str) -> f64 {
        self.more.get(key).and_then(serde_json::Value::as_f64).unwrap_or_default()
    }

    pub fn flag(&self, key: &str) -> bool {
        self.more.get(key).and_then(serde_json::Value::as_bool).unwrap_or_default()
    }

    pub fn list(&self, key: &str) -> Vec<String> {
        self.more.get(key).and_then(|v| v.as_array()).into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect()
    }

    pub fn weights(&self) -> Vec<f64> {
        self.more.get("weights").and_then(|v| v.as_array()).into_iter().flatten().map(|v| v.as_f64().unwrap_or_default()).collect()
    }

    /// It gives a value rather than doing something.
    pub fn is_value(&self) -> bool {
        matches!(self.kind.as_str(), "text" | "task" | "project_prompt" | "compose" | "join" | "switch")
    }

    /// The ways a run can go on from it.
    pub fn ports(&self) -> Vec<String> {
        owned(match self.kind.as_str() {
            "trigger" => &["out"],
            "column" => &["done"],
            "condition" => &["yes", "no"],
            "agent" if self.said("output") == "verdict" => &["pass", "issues", "failed"],
            "agent" => &["done", "failed"],
            // What comes after its message is the agent's next turn.
            "send_to_task" => &["exhausted"],
            "open_pr" => &["opened", "exists", "failed"],
            "split" => &PATHS[..self.weights().len().min(PATHS.len())],
            _ => &[],
        })
    }

    /// The values it gives.
    pub fn outs(&self) -> &'static [&'static str] {
        match self.kind.as_str() {
            "agent" => &["text", "issues", "verdict"],
            "open_pr" => &["url"],
            "split" => &["path"],
            "column" => &["next"],
            "task" => &["title", "description", "key", "branch", "commit", "pr", "labels"],
            "text" | "project_prompt" | "compose" | "join" | "switch" => &["text"],
            _ => &[],
        }
    }

    /// Where values can go into it.
    pub fn ins(&self) -> Vec<String> {
        match self.kind.as_str() {
            "column" if matches!(self.said("status"), "needs_attention" | "done") => Vec::new(),
            "column" | "agent" => owned(&["prompt"]),
            "send_to_task" => owned(&["message"]),
            "open_pr" => owned(&["title", "body"]),
            "compose" => template_inputs(self.said("template")),
            "join" => (1..=self.num("count").clamp(1.0, MOST_JOINED) as u32).map(|i| format!("in{i}")).collect(),
            "switch" => owned(&["yes", "no"]),
            _ => Vec::new(),
        }
    }

    pub fn height(&self) -> f64 {
        HEAD + (self.ports().len() + self.outs().len() + self.ins().len()) as f64 * PORT + 6.0
    }

    /// Where the way out `port` is, from the top.
    pub fn port_y(&self, port: &str) -> f64 {
        row(self.ports().iter().position(|p| p == port).unwrap_or_default())
    }

    /// Where the value `k` comes out.
    pub fn out_y(&self, k: &str) -> f64 {
        row(self.ports().len() + self.outs().iter().position(|p| *p == k).unwrap_or_default())
    }

    /// Where the value for `k` goes in.
    pub fn in_y(&self, k: &str) -> f64 {
        row(self.ports().len() + self.outs().len() + self.ins().iter().position(|p| p == k).unwrap_or_default())
    }

    pub(super) fn leaves_y(&self, e: &Edge) -> f64 {
        if e.input.is_some() { self.out_y(&e.port) } else { self.port_y(&e.port) }
    }

    pub(super) fn to_y(&self, e: &Edge) -> f64 {
        e.input.as_ref().map_or(IN_Y, |k| self.in_y(k))
    }
}

fn row(i: usize) -> f64 {
    HEAD + i as f64 * PORT + PORT / 2.0
}

impl Graph {
    /// What is wired into `input` of a step.
    pub fn wire(&self, id: &str, input: &str) -> Option<&Edge> {
        self.edges.iter().find(|e| e.to == id && e.input.as_deref() == Some(input))
    }

    /// Whether a run waits at a column for its agent.
    pub fn waits(&self, n: &Node) -> bool {
        n.kind == "column"
            && (matches!(n.said("status"), "in_progress" | "ready_for_merge") || !n.said("prompt").trim().is_empty() || self.wire(&n.id, "prompt").is_some())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn node(v: Value) -> Node {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_template_has_an_input_for_each_name_without_a_dot() {
        assert_eq!(template_inputs("{{a}} {{ b_2 }} {{a}} {{task.key}} {{1}} {{{c}}} {{ }} {{d"), ["a", "b_2", "c"]);
        assert!(template_inputs("é {{ü}} {{").is_empty());
    }

    #[test]
    fn a_step_is_as_high_as_what_goes_out_and_in() {
        let agent = node(json!({ "id": "r", "kind": "agent", "output": "verdict" }));
        assert_eq!((agent.ports().len(), agent.outs().len(), agent.ins().len()), (3, 3, 1));
        assert_eq!(agent.height(), 46.0 + 7.0 * 18.0 + 6.0);
        assert_eq!((agent.port_y("issues"), agent.out_y("text"), agent.in_y("prompt")), (73.0, 109.0, 163.0));
        assert_eq!(node(json!({ "kind": "send_to_task" })).ports(), ["exhausted"], "what is sent isn't gone on from");
        assert_eq!(node(json!({ "kind": "split", "weights": [1, 1, 1] })).ports(), ["a", "b", "c"]);
        assert_eq!(node(json!({ "kind": "join", "count": 90 })).ins().len(), 8);
        assert_eq!(node(json!({ "kind": "join", "count": 0 })).ins(), ["in1"]);
        assert!(node(json!({ "kind": "column", "status": "done" })).ins().is_empty(), "nobody is told anything there");
        assert!(node(json!({ "kind": "later" })).ports().is_empty());
    }

    #[test]
    fn a_column_waits_for_its_agent_when_it_has_something_to_do() {
        let column = |status: &str, prompt: &str| node(json!({ "id": "c", "kind": "column", "status": status, "prompt": prompt }));
        let mut g = Graph::default();
        assert!(g.waits(&column("in_progress", "")) && g.waits(&column("in_review", "Look")) && !g.waits(&column("in_review", " ")));
        g.edges.push(Edge { from: "t".into(), port: "text".into(), to: "c".into(), input: Some("prompt".into()) });
        assert!(g.waits(&column("in_review", "")), "what is wired in is a prompt too");
    }
}

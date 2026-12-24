//! A workflow's steps in words (apps/web/src/components/settings/workflows/text.tsx).

use serde::Deserialize;

use super::board::status_label;
use crate::model::Status;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Node {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub label: Option<String>,
    pub status: Option<String>,
    pub check: String,
    pub value: Option<String>,
    pub prompt: String,
    pub output: String,
    pub input_only: bool,
    pub keep_conversation: bool,
    pub skills: Vec<String>,
    pub tab: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub weights: Vec<f64>,
    pub each_run: bool,
    pub message: String,
    pub max_rounds: u32,
    pub draft: bool,
    pub done_when: String,
    pub text: String,
    pub which: String,
    pub template: String,
    pub count: u32,
    pub separator: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub port: String,
    pub input: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

fn column(status: Option<&str>) -> String {
    let known = status.and_then(|s| serde_json::from_value::<Status>(s.into()).ok());
    known.map_or_else(|| status.unwrap_or("?").to_owned(), |s| status_label(s).to_owned())
}

fn first_line(said: &str) -> &str {
    said.trim().lines().next().unwrap_or_default()
}

/// The share of the runs that take the path that is `i`, in percent.
pub fn share(weights: &[f64], i: usize) -> i64 {
    let total: f64 = weights.iter().map(|w| w.max(0.0)).sum();
    if total > 0.0 { (weights.get(i).map_or(0.0, |w| w.max(0.0)) / total * 100.0).round() as i64 } else { 0 }
}

fn path(i: usize) -> char {
    char::from(b'A' + i.min(7) as u8)
}

impl Node {
    /// It gives the other steps words, rather than doing something.
    pub fn is_data(&self) -> bool {
        matches!(self.kind.as_str(), "text" | "task" | "project_prompt" | "compose" | "join" | "switch")
    }

    fn checks(&self) -> String {
        let label = match self.check.as_str() {
            "changed" => "The work changed since its last run",
            "has_commits" => "The task has commits of its own",
            "has_pr" => "The task has a pull request",
            "task_type" => "The task is of a type",
            "label" => "The task has a label",
            other => other,
        };
        if matches!(self.check.as_str(), "task_type" | "label") { format!("{label}: {}", self.value.as_deref().unwrap_or("?")) } else { label.into() }
    }

    pub fn title(&self) -> String {
        if let Some(own) = self.label.as_deref().map(str::trim).filter(|l| self.is_data() && !l.is_empty()) {
            return own.into();
        }
        match self.kind.as_str() {
            "agent" if self.name.is_empty() => "Agent".into(),
            "agent" => self.name.clone(),
            "column" => column(self.status.as_deref()),
            "trigger" => "Start".into(),
            "condition" => "Check".into(),
            "send_to_task" => "Send to the task's agent".into(),
            "open_pr" => "Open a pull request".into(),
            "split" => "A/B test".into(),
            "text" => "Text".into(),
            "task" => "Task".into(),
            "project_prompt" => "Project prompt".into(),
            "compose" => "Compose".into(),
            "join" => "Join".into(),
            _ => "Switch".into(),
        }
    }

    /// What it does.
    pub fn about(&self, g: &Graph) -> String {
        match self.kind.as_str() {
            "trigger" => "When run by hand".into(),
            "condition" => self.checks(),
            "agent" => {
                let what = if self.output == "verdict" { "Pass or issues" } else { "Writes text" };
                let bits = [
                    self.input_only.then(|| "from the steps before".to_owned()),
                    self.keep_conversation.then(|| "keeps its conversation".to_owned()),
                    self.skills.first().map(|s| format!("/{s}")),
                    self.tab.as_ref().filter(|t| !t.is_empty()).map(|t| format!("{t} tab")),
                ];
                bits.into_iter().flatten().fold(what.to_owned(), |all, bit| format!("{all} · {bit}"))
            }
            "split" => {
                let ways: Vec<String> = (0..self.weights.len().min(8)).map(|i| format!("{} {}%", path(i), share(&self.weights, i))).collect();
                format!("{}{}", ways.join(" · "), if self.each_run { " · each run" } else { "" })
            }
            "send_to_task" => {
                let what = if self.message.trim().is_empty() { "The issues found" } else { "Its own message" };
                format!("{what} · up to {} round{}", self.max_rounds, if self.max_rounds == 1 { "" } else { "s" })
            }
            "open_pr" => format!("{}Pushes the branch", if self.draft { "A draft · " } else { "" }),
            "column" => self.column(g),
            "text" => Some(first_line(&self.text)).filter(|t| !t.is_empty()).unwrap_or("Empty").into(),
            "task" => "Its title, description, branch…".into(),
            "project_prompt" => format!("The {} prompt", self.which),
            "compose" => Some(first_line(&self.template)).filter(|t| !t.is_empty()).unwrap_or("An empty template").into(),
            "join" => format!("{} texts{}", self.count, if matches!(self.separator.as_str(), "\\n\\n" | "\n\n") { ", a blank line between" } else { "" }),
            _ => format!("{}?", self.checks()),
        }
    }

    fn column(&self, g: &Graph) -> String {
        let (status, own) = (self.status.as_deref(), first_line(&self.prompt));
        if status == Some("ready_for_merge") {
            return if own.is_empty() { "Done once merged" } else { "Its merge instructions · done once merged" }.into();
        }
        let wired = g.edges.iter().any(|e| e.to == self.id && e.input.as_deref() == Some("prompt"));
        if status != Some("in_progress") && own.is_empty() && !wired {
            return "When a task moves here".into();
        }
        let until = if self.done_when == "finish" { "until the agent says so" } else { "until the agent's done" };
        format!("{} · {until}", if own.is_empty() { "The start prompt" } else { own })
    }

    /// What the way out of it by `port` is called.
    pub fn port(&self, port: &str) -> String {
        if self.kind == "split"
            && let [at @ b'a'..=b'h'] = port.as_bytes()
        {
            let i = usize::from(at - b'a');
            return format!("{} · {}%", path(i), share(&self.weights, i));
        }
        match port {
            "out" => "then",
            "exhausted" => "out of rounds",
            "exists" => "had one",
            other => other,
        }
        .into()
    }
}

impl Graph {
    /// The columns it goes through, and the agents it runs.
    pub fn said(&self) -> String {
        let of = |kind: &str| self.nodes.iter().filter(move |n| n.kind == kind).collect::<Vec<_>>();
        let columns: Vec<String> = of("column").iter().map(|n| column(n.status.as_deref())).collect();
        let when = match () {
            () if !columns.is_empty() => columns.join(" → "),
            () if of("trigger").is_empty() => "Run by hand".into(),
            () => "When run by hand".into(),
        };
        let step = |n: &Node| match n.kind.as_str() {
            "agent" => Some(n.name.clone()),
            "open_pr" => Some("pull request".into()),
            _ => None,
        };
        let steps: Vec<String> = self.nodes.iter().filter_map(step).collect();
        format!("{when} · {}", if steps.is_empty() { "no agent steps".into() } else { steps.join(", ") })
    }

    pub fn title_of(&self, id: &str) -> String {
        self.nodes.iter().find(|n| n.id == id).map_or_else(|| id.to_owned(), Node::title)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn steps_are_told_in_words() {
        let g: Graph = serde_json::from_value(json!({
            "nodes": [
                { "id": "a", "kind": "column", "status": "in_progress", "prompt": "", "done_when": "finish" },
                { "id": "b", "kind": "agent", "name": "Reviewer", "output": "verdict", "skills": ["check"], "tab": "Review" },
                { "id": "c", "kind": "send_to_task", "message": "", "max_rounds": 1 },
                { "id": "d", "kind": "split", "weights": [1, 3] },
                { "id": "e", "kind": "switch", "check": "label", "value": "docs", "label": " Docs? " },
                { "id": "f", "kind": "column", "status": "in_review", "prompt": "" },
            ],
            "edges": [{ "from": "a", "to": "b", "port": "out" }],
        }))
        .unwrap();
        assert_eq!(g.said(), "In progress → In review · Reviewer");
        let about: Vec<String> = g.nodes.iter().map(|n| n.about(&g)).collect();
        assert_eq!(about[0], "The start prompt · until the agent says so");
        assert_eq!(about[1], "Pass or issues · /check · Review tab");
        assert_eq!(about[2], "The issues found · up to 1 round");
        assert_eq!(about[3], "A 25% · B 75%");
        assert_eq!((g.nodes[4].title().as_str(), about[4].as_str()), ("Docs?", "The task has a label: docs?"));
        assert_eq!(about[5], "When a task moves here");
        assert_eq!((g.nodes[3].port("b").as_str(), g.nodes[2].port("exhausted").as_str()), ("B · 75%", "out of rounds"));
        assert_eq!((g.title_of("b").as_str(), g.title_of("gone").as_str()), ("Reviewer", "gone"));
    }
}

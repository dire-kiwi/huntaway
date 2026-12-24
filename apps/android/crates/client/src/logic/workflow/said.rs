//! What steps are called and what they do, in words (apps/web/src/components/settings/workflows/{text.tsx,graph.ts}).

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::Value;

use super::shape::PATHS;
use super::{Graph, Node};
use crate::logic::board::status_label;
use crate::model::Status;

/// A column's name, for the status a step has of it.
pub fn column(status: &str) -> String {
    Status::deserialize(&Value::from(status)).map_or_else(|_| status.to_owned(), |s| status_label(s).to_owned())
}

fn first_line(said: &str) -> &str {
    said.trim().lines().next().unwrap_or_default()
}

/// What a check looks at.
pub const CHECKS: [(&str, &str); 5] = [
    ("changed", "The work changed since its last run"),
    ("has_commits", "The task has commits of its own"),
    ("has_pr", "The task has a pull request"),
    ("task_type", "The task is of a type"),
    ("label", "The task has a label"),
];

/// How much of the runs path `i` gets, of a hundred.
pub fn share(weights: &[f64], i: usize) -> u32 {
    let total: f64 = weights.iter().map(|w| w.max(0.0)).sum();
    if total > 0.0 { (weights.get(i).copied().unwrap_or_default().max(0.0) / total * 100.0).round() as u32 } else { 0 }
}

/// What a value is called.
pub fn value_label(k: &str) -> &str {
    match k {
        "next" => "what happens next",
        "pr" => "pull request",
        _ => k.strip_prefix("in").filter(|n| matches!(n.as_bytes(), [b'1'..=b'8'])).unwrap_or(k),
    }
}

/// What a way out is called.
pub fn port_label(port: &str) -> &str {
    match port {
        "out" => "then",
        "exhausted" => "out of rounds",
        "exists" => "had one",
        _ => port,
    }
}

impl Node {
    fn check(&self) -> String {
        let check = self.said("check");
        let label = CHECKS.iter().find(|(id, _)| *id == check).map_or(check, |(_, l)| l);
        if matches!(check, "task_type" | "label") {
            let value = Some(self.said("value")).filter(|v| !v.is_empty()).unwrap_or("?");
            return format!("{label}: {value}");
        }
        label.to_owned()
    }

    pub fn kind_title(&self) -> String {
        let known = match self.kind.as_str() {
            "agent" => return Some(self.said("name")).filter(|n| !n.is_empty()).unwrap_or("Agent").to_owned(),
            "column" => return column(self.said("status")),
            "trigger" => "Start",
            "condition" => "Check",
            "send_to_task" => "Send to the task's agent",
            "open_pr" => "Open a pull request",
            "split" => "A/B test",
            "text" => "Text",
            "task" => "Task",
            "project_prompt" => "Project prompt",
            "compose" => "Compose",
            "join" => "Join",
            _ => "Switch",
        };
        known.to_owned()
    }

    pub fn title(&self) -> String {
        let own = Some(self.said("label").trim()).filter(|l| self.is_value() && !l.is_empty());
        own.map_or_else(|| self.kind_title(), str::to_owned)
    }

    /// What it does, on the line below its title.
    pub fn about(&self, g: &Graph) -> String {
        match self.kind.as_str() {
            "trigger" => "When run by hand".into(),
            "condition" => self.check(),
            "agent" => {
                let mut said = if self.said("output") == "verdict" { "Pass or issues" } else { "Writes text" }.to_owned();
                if self.flag("input_only") {
                    said += " · from the steps before";
                }
                if self.flag("keep_conversation") {
                    said += " · keeps its conversation";
                }
                if let Some(skill) = self.list("skills").first() {
                    said += &format!(" · /{skill}");
                }
                let tab = self.said("tab");
                if !tab.is_empty() {
                    said += &format!(" · {tab} tab");
                }
                said
            }
            "split" => {
                let weights = self.weights();
                let one = |(i, path): (usize, &&str)| format!("{} {}%", path.to_uppercase(), share(&weights, i));
                let all: Vec<String> = PATHS.iter().take(weights.len()).enumerate().map(one).collect();
                format!("{}{}", all.join(" · "), if self.flag("each_run") { " · each run" } else { "" })
            }
            "send_to_task" => {
                let (rounds, own) = (self.num("max_rounds"), !self.said("message").trim().is_empty());
                let what = if own { "Its own message" } else { "The issues found" };
                format!("{what} · up to {rounds} round{}", if rounds == 1.0 { "" } else { "s" })
            }
            "open_pr" => format!("{}Pushes the branch", if self.flag("draft") { "A draft · " } else { "" }),
            "column" => {
                let prompt = self.said("prompt").trim();
                if self.said("status") == "ready_for_merge" {
                    return if prompt.is_empty() { "Done once merged" } else { "Its merge instructions · done once merged" }.into();
                }
                if !g.waits(self) {
                    return "When a task moves here".into();
                }
                let until = if self.said("done_when") == "finish" { "until the agent says so" } else { "until the agent's done" };
                format!("{} · {until}", if prompt.is_empty() { "The start prompt" } else { first_line(prompt) })
            }
            "text" => Some(first_line(self.said("text"))).filter(|t| !t.is_empty()).unwrap_or("Empty").to_owned(),
            "task" => "Its title, description, branch…".into(),
            "project_prompt" => format!("The {} prompt", self.said("which")),
            "compose" => Some(first_line(self.said("template"))).filter(|t| !t.is_empty()).unwrap_or("An empty template").to_owned(),
            "join" => {
                let blank = matches!(self.said("separator"), "\n\n" | "\\n\\n");
                format!("{} texts{}", self.num("count"), if blank { ", a blank line between" } else { "" })
            }
            _ => format!("{}?", self.check()),
        }
    }

    /// A way out, with how many runs take it for an A/B test's.
    pub fn port_said(&self, port: &str) -> String {
        match PATHS.iter().position(|p| *p == port).filter(|_| self.kind == "split") {
            Some(i) => format!("{} · {}%", port.to_uppercase(), share(&self.weights(), i)),
            None => port_label(port).to_owned(),
        }
    }

    /// What it has itself for an input that nothing is wired into.
    pub fn own_text(&self, input: &str) -> &str {
        first_line(match self.kind.as_str() {
            "column" | "agent" => self.said("prompt"),
            "send_to_task" => self.said("message"),
            "open_pr" => self.said(if input == "title" { "title" } else { "body" }),
            _ => "",
        })
    }
}

/// All of them on a line.
fn joined(all: &[String]) -> String {
    match all {
        [] => String::new(),
        [one] => one.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

impl Graph {
    /// When it runs, and which steps have agents.
    pub fn about(&self) -> String {
        let columns: Vec<String> = self.nodes.iter().filter(|n| n.kind == "column").map(|n| column(n.said("status"))).collect();
        let when = match columns.len() {
            0 if self.nodes.iter().any(|n| n.kind == "trigger") => "When run by hand".to_owned(),
            0 => "Run by hand".to_owned(),
            _ => columns.join(" → "),
        };
        let step = |n: &Node| match n.kind.as_str() {
            "agent" => Some(n.said("name").to_owned()),
            "open_pr" => Some("pull request".to_owned()),
            _ => None,
        };
        let steps: Vec<String> = self.nodes.iter().filter_map(step).collect();
        format!("{when} · {}", if steps.is_empty() { "no agent steps".to_owned() } else { steps.join(", ") })
    }

    /// What the board does once a column's work is done, up to the next column.
    fn after_done(&self, id: &str) -> Vec<String> {
        let mut then: Vec<String> = Vec::new();
        let mut say = |said: String| {
            if !then.contains(&said) {
                then.push(said);
            }
        };
        let mut seen = BTreeSet::from([id.to_owned()]);
        let after = |id: &str, on: &dyn Fn(&str) -> bool| -> Vec<String> {
            self.edges.iter().filter(|e| e.input.is_none() && e.from == id && on(&e.port)).map(|e| e.to.clone()).collect()
        };
        let mut next = after(id, &|port| port == "done");
        while !next.is_empty() {
            let mut later = Vec::new();
            for to in next {
                if !seen.insert(to.clone()) {
                    continue;
                }
                let Some(n) = self.node(&to) else { continue };
                match n.kind.as_str() {
                    "column" => {
                        say(format!("moves the task to {}", column(n.said("status"))));
                        continue;
                    }
                    "open_pr" => say("pushes your branch and opens its pull request (so don't open one yourself)".into()),
                    "agent" if n.said("output") == "verdict" => say(format!("has \"{}\" review your work", n.said("name"))),
                    "agent" => say(format!("has \"{}\" read your work", n.said("name"))),
                    "send_to_task" => say("sends you what it found to fix".into()),
                    _ => {}
                }
                later.extend(after(&to, &|port| port != "failed" && port != "exhausted"));
            }
            next = later;
        }
        then
    }

    /// What a column's agent is told of what comes after its work.
    pub fn done_note(&self, id: &str) -> String {
        let Some(node) = self.node(id).filter(|n| n.kind == "column") else { return String::new() };
        let (list, finish) = (self.after_done(id), node.said("done_when") == "finish");
        if list.is_empty() && !finish {
            return String::new();
        }
        let said = if finish {
            "When the work you were asked for here is complete, call `finish_work`, then end your turn with a summary of what you did. A turn that ends without it leaves the task in Needs attention."
        } else {
            "When you're done, end your turn with a summary of what you did."
        };
        if list.is_empty() { said.to_owned() } else { format!("{said} The board then {}.", joined(&list)) }
    }

    /// The same of Ready for merge.
    pub fn merge_note(&self, id: &str) -> String {
        let list = self.after_done(id);
        if !list.iter().any(|l| l == "moves the task to Done") {
            return String::new();
        }
        format!(
            "Once it is merged, call `finish_work`, then end your turn with a summary of what you did: the board then {}. Don't set the task's status yourself. A turn that ends without `finish_work` leaves the task in Needs attention.",
            joined(&list)
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::presets::{PRESETS, Source};
    use super::*;

    fn node(v: Value) -> Node {
        serde_json::from_value(v).unwrap()
    }

    fn preset(name: &str) -> Graph {
        (PRESETS.iter().find(|p| p.name == name).unwrap().graph)(&Source::default())
    }

    #[test]
    fn steps_say_what_they_do() {
        let g = Graph::default();
        let said = |v: Value| node(v).about(&g);
        assert_eq!(
            said(json!({ "kind": "agent", "output": "verdict", "input_only": true, "keep_conversation": true, "skills": ["a", "b"], "tab": "Review" })),
            "Pass or issues · from the steps before · keeps its conversation · /a · Review tab"
        );
        assert_eq!(said(json!({ "kind": "split", "weights": [1, 2], "each_run": true })), "A 33% · B 67% · each run");
        assert_eq!(said(json!({ "kind": "send_to_task", "message": "", "max_rounds": 1 })), "The issues found · up to 1 round");
        assert_eq!(said(json!({ "kind": "column", "status": "in_review", "prompt": "" })), "When a task moves here");
        assert_eq!(
            said(json!({ "kind": "column", "status": "in_progress", "prompt": "", "done_when": "finish" })),
            "The start prompt · until the agent says so"
        );
        assert_eq!(said(json!({ "kind": "column", "status": "in_review", "prompt": "Look\nmore" })), "Look · until the agent's done");
        assert_eq!(said(json!({ "kind": "switch", "check": "label", "value": "plan" })), "The task has a label: plan?");
        assert_eq!(said(json!({ "kind": "join", "separator": "\n\n", "count": 2 })), "2 texts, a blank line between");
    }

    #[test]
    fn only_a_value_is_called_by_its_label() {
        assert_eq!(node(json!({ "kind": "text", "label": " Notes " })).title(), "Notes");
        assert_eq!(node(json!({ "kind": "split", "label": "Notes" })).title(), "A/B test");
        assert_eq!(node(json!({ "kind": "column", "status": "ready_for_merge" })).title(), "Ready for merge");
        assert_eq!(node(json!({ "kind": "column", "status": "later" })).title(), "later");
        assert_eq!((value_label("in3"), value_label("in9"), value_label("pr")), ("3", "in9", "pull request"));
        assert_eq!(node(json!({ "kind": "split", "weights": [1, 0] })).port_said("a"), "A · 100%");
        assert_eq!(share(&[0.0, 0.0], 0), 0);
    }

    #[test]
    fn a_workflow_says_when_it_runs_and_who_works_in_it() {
        assert_eq!(preset("Work, PR and review").about(), "In progress → In review → Needs attention · pull request, Reviewer, Summary");
        assert_eq!(preset("New workflow").about(), "When run by hand · no agent steps");
        assert_eq!(Graph::default().about(), "Run by hand · no agent steps");
    }

    #[test]
    fn an_agent_is_told_what_comes_after_its_work() {
        let g = preset("Work, PR and review");
        assert_eq!(
            g.done_note("work"),
            "When you're done, end your turn with a summary of what you did. The board then pushes your branch and opens its pull request (so don't open one yourself) and moves the task to In review."
        );
        assert_eq!(
            g.done_note("review"),
            "When you're done, end your turn with a summary of what you did. The board then has \"Reviewer\" review your work, sends you what it found to fix and has \"Summary\" read your work."
        );
        assert_eq!(g.done_note("attention"), "");
        assert_eq!(g.done_note("reviewer"), "", "that one isn't a column");
        let g = preset("Board's default");
        assert!(
            g.merge_note("merge").starts_with("Once it is merged, call `finish_work`")
                && g.merge_note("merge").contains("the board then moves the task to Done.")
        );
        assert_eq!(g.merge_note("review"), "");
    }
}

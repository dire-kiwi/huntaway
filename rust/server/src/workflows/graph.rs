//! A workflow's graph: its nodes, their ports, the values on its wires, and what follows a column's work.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::contract::types::*;
use crate::prompts::workflow_done::workflow_done;

pub const PATHS: [&str; 8] = ["a", "b", "c", "d", "e", "f", "g", "h"];
pub const MAX_JOIN: i64 = 8;

/// Takes a field that every kind of node has.
macro_rules! each {
    ($node:expr, $field:ident) => {{
        use WorkflowNode as N;
        match $node {
            N::Trigger { $field, .. }
            | N::Column { $field, .. }
            | N::Condition { $field, .. }
            | N::Agent { $field, .. }
            | N::Split { $field, .. }
            | N::SendToTask { $field, .. }
            | N::OpenPr { $field, .. }
            | N::Text { $field, .. }
            | N::Task { $field, .. }
            | N::ProjectPrompt { $field, .. }
            | N::Compose { $field, .. }
            | N::Join { $field, .. }
            | N::Switch { $field, .. } => $field,
        }
    }};
}
pub(super) use each;

pub fn status_label(status: Status) -> &'static str {
    crate::merge::decide::column(status)
}
/// An A/B test's path, as it's shown.
pub fn path_name(port: &str) -> String {
    port.to_uppercase()
}

/// The inputs a template takes, `{{name}}`.
pub fn template_inputs(template: &str) -> Vec<String> {
    static INPUT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}\}").expect("a pattern"));
    let mut out: Vec<String> = vec![];
    for m in INPUT.captures_iter(template) {
        if !out.iter().any(|n| *n == m[1]) {
            out.push(m[1].to_owned());
        }
    }
    out
}

impl WorkflowNode {
    pub fn id(&self) -> &str {
        each!(self, id)
    }
    pub fn joins_all(&self) -> bool {
        *each!(self, join) == Some(WorkflowJoin::All)
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Trigger { .. } => "trigger",
            Self::Column { .. } => "column",
            Self::Condition { .. } => "condition",
            Self::Agent { .. } => "agent",
            Self::Split { .. } => "split",
            Self::SendToTask { .. } => "send_to_task",
            Self::OpenPr { .. } => "open_pr",
            Self::Text { .. } => "text",
            Self::Task { .. } => "task",
            Self::ProjectPrompt { .. } => "project_prompt",
            Self::Compose { .. } => "compose",
            Self::Join { .. } => "join",
            Self::Switch { .. } => "switch",
        }
    }
    /// Whether it only gives values: no run goes into it.
    pub fn is_data(&self) -> bool {
        matches!(self, Self::Text { .. } | Self::Task { .. } | Self::ProjectPrompt { .. } | Self::Compose { .. } | Self::Join { .. } | Self::Switch { .. })
    }
    pub fn name(&self) -> String {
        match self {
            Self::Agent { name, .. } => name.clone(),
            Self::Column { status, .. } => status_label(*status).into(),
            Self::Trigger { .. } => "Trigger".into(),
            Self::Condition { .. } => "Condition".into(),
            Self::SendToTask { .. } => "Send to the task's agent".into(),
            Self::OpenPr { .. } => "Open a pull request".into(),
            Self::Split { .. } => "A/B test".into(),
            _ => self.kind().into(),
        }
    }
    pub fn column(&self) -> Option<Status> {
        match self {
            Self::Column { status, .. } => Some(*status),
            _ => None,
        }
    }
    pub fn is_column(&self) -> bool {
        self.column().is_some()
    }
    /// Whether it's a column whose work is done once the agent says so.
    pub fn finishes(&self) -> bool {
        matches!(self, Self::Column { done_when: Some(WorkflowDoneWhen::Finish), .. })
    }
    /// Whether it's an agent step that gives a verdict.
    pub fn gives_verdict(&self) -> bool {
        matches!(self, Self::Agent { output: WorkflowOutput::Verdict, .. })
    }

    /// The ways a run goes on from it.
    pub fn ports(&self) -> &'static [&'static str] {
        match self {
            Self::Trigger { .. } => &["out"],
            Self::Column { .. } => &["done"],
            Self::Condition { .. } => &["yes", "no"],
            Self::Agent { output: WorkflowOutput::Verdict, .. } => &["pass", "issues", "failed"],
            Self::Agent { .. } => &["done", "failed"],
            Self::SendToTask { .. } => &["sent", "exhausted"],
            Self::OpenPr { .. } => &["opened", "exists", "failed"],
            Self::Split { weights, .. } => &PATHS[..weights.len().min(PATHS.len())],
            _ => &[],
        }
    }
    pub fn inputs(&self) -> Vec<String> {
        let named = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
        match self {
            Self::Column { status: Status::NeedsAttention | Status::Done, .. } => vec![],
            Self::Column { .. } | Self::Agent { .. } => named(&["prompt"]),
            Self::SendToTask { .. } => named(&["message"]),
            Self::OpenPr { .. } => named(&["title", "body"]),
            Self::Compose { template, .. } => template_inputs(template),
            Self::Join { count, .. } => (1..=(*count).clamp(1, MAX_JOIN)).map(|i| format!("in{i}")).collect(),
            Self::Switch { .. } => named(&["yes", "no"]),
            _ => vec![],
        }
    }
    pub fn outputs(&self) -> &'static [&'static str] {
        match self {
            Self::Agent { .. } => &["text", "issues", "verdict"],
            Self::OpenPr { .. } => &["url"],
            Self::Split { .. } => &["path"],
            Self::Column { .. } => &["next"],
            Self::Task { .. } => &["title", "description", "key", "branch", "commit", "pr", "labels"],
            Self::Trigger { .. } | Self::Condition { .. } | Self::SendToTask { .. } => &[],
            _ => &["text"],
        }
    }
}

impl WorkflowGraph {
    pub fn node(&self, id: &str) -> Option<&WorkflowNode> {
        self.nodes.iter().find(|n| n.id() == id)
    }
    pub fn trigger(&self) -> Option<&WorkflowNode> {
        self.nodes.iter().find(|n| matches!(n, WorkflowNode::Trigger { .. }))
    }
    pub fn column(&self, status: Status) -> Option<&WorkflowNode> {
        self.nodes.iter().find(|n| n.column() == Some(status))
    }
    /// The edges runs follow, without the wires values go along.
    pub fn flow(&self) -> impl Iterator<Item = &WorkflowEdge> {
        self.edges.iter().filter(|e| e.input.is_none())
    }
    pub fn flow_from<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a WorkflowEdge> {
        self.flow().filter(move |e| e.from == id)
    }
    pub fn wire(&self, id: &str, input: &str) -> Option<&WorkflowEdge> {
        self.edges.iter().find(|e| e.to == id && e.input.as_deref() == Some(input))
    }
    /// Whether it's a column where the task's agent works, which a run waits for.
    pub fn waits_at(&self, n: &WorkflowNode) -> bool {
        let WorkflowNode::Column { status, prompt, id, .. } = n else { return false };
        matches!(status, Status::InProgress | Status::ReadyForMerge) || !prompt.trim().is_empty() || self.wire(id, "prompt").is_some()
    }

    /// What the board does once a column's work is done, in words, up to the next column.
    pub fn after_done(&self, id: &str) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        let mut seen = HashSet::from([id]);
        let mut next: Vec<&str> = self.flow_from(id).filter(|e| e.port == "done").map(|e| e.to.as_str()).collect();
        while !next.is_empty() {
            let mut later = vec![];
            for to in next {
                if !seen.insert(to) {
                    continue;
                }
                let what = match self.node(to) {
                    None => continue,
                    Some(WorkflowNode::Column { status, .. }) => {
                        out.push(format!("moves the task to {}", status_label(*status)));
                        continue;
                    }
                    Some(WorkflowNode::OpenPr { .. }) => Some("pushes your branch and opens its pull request (so don't open one yourself)".into()),
                    Some(WorkflowNode::Agent { name, output: WorkflowOutput::Verdict, .. }) => Some(format!("has \"{name}\" review your work")),
                    Some(WorkflowNode::Agent { name, .. }) => Some(format!("has \"{name}\" read your work")),
                    Some(WorkflowNode::SendToTask { .. }) => Some("sends you what it found to fix".into()),
                    Some(_) => None,
                };
                out.extend(what);
                later.extend(self.flow_from(to).filter(|e| e.port != "failed" && e.port != "exhausted").map(|e| e.to.as_str()));
            }
            next = later;
        }
        let mut told = HashSet::new();
        out.retain(|x| told.insert(x.clone()));
        out
    }
    /// The nodes that only a run after a merge reaches.
    pub fn after_merge(&self) -> HashSet<&str> {
        let Some(merge) = self.column(Status::ReadyForMerge) else { return HashSet::new() };
        let reach = |from: &'_ str, port: Option<&str>| {
            let mut out: HashSet<&str> = HashSet::new();
            let mut stack: Vec<&str> = self.node(from).map(WorkflowNode::id).into_iter().collect();
            while let Some(id) = stack.pop() {
                if out.insert(id) {
                    let next = self.flow_from(id).filter(|e| id != from || port.is_none_or(|p| e.port == p));
                    stack.extend(next.map(|e| e.to.as_str()).filter(|to| !self.node(to).is_some_and(WorkflowNode::is_column)));
                }
            }
            out
        };
        let mut merged = reach(merge.id(), Some("done"));
        for n in self.nodes.iter().filter(|n| n.id() != merge.id() && (n.is_column() || matches!(n, WorkflowNode::Trigger { .. }))) {
            for id in reach(n.id(), None) {
                if id != merge.id() {
                    merged.remove(id);
                }
            }
        }
        merged
    }
    /// Whether the board opens the task's pull request once a column's work is done.
    pub fn opens_pr(&self, id: &str) -> bool {
        let mut seen = HashSet::from([id]);
        let mut stack: Vec<&str> = self.flow_from(id).filter(|e| e.port == "done").map(|e| e.to.as_str()).collect();
        while let Some(to) = stack.pop() {
            if !seen.insert(to) {
                continue;
            }
            match self.node(to) {
                None | Some(WorkflowNode::Column { .. }) => {}
                Some(WorkflowNode::OpenPr { .. }) => return true,
                Some(_) => stack.extend(self.flow_from(to).map(|e| e.to.as_str())),
            }
        }
        false
    }
    /// The agent steps on the ways to a node: each one's id and name.
    pub fn agents_before(&self, id: &str) -> Vec<(&str, &str)> {
        let mut seen: HashSet<&str> = HashSet::new();
        let mut stack = vec![id];
        while let Some(to) = stack.pop() {
            for e in self.flow().filter(|e| e.to == to) {
                if seen.insert(&e.from) {
                    stack.push(&e.from);
                }
            }
        }
        let steps = self.nodes.iter().filter_map(|n| match n {
            WorkflowNode::Agent { id: own, name, .. } if own != id && seen.contains(own.as_str()) => Some((own.as_str(), name.as_str())),
            _ => None,
        });
        steps.collect()
    }

    /// What the agent is told follows its work in a column.
    pub fn done_note(&self, column: &WorkflowNode) -> String {
        workflow_done(&self.after_done(column.id()), column.finishes())
    }
    /// What the board does after a merge, when that moves the task to Done.
    pub fn merge_finish(&self, column: &WorkflowNode) -> Option<Vec<String>> {
        let then = self.after_done(column.id());
        then.contains(&format!("moves the task to {}", status_label(Status::Done))).then_some(then)
    }
}

/// Whether the agent has to say when its work in a column is done. A task that isn't given the project's start prompt is
/// never told how to.
pub fn asks_finish(column: &WorkflowNode, takes_start: bool) -> bool {
    column.finishes() && (column.column() != Some(Status::InProgress) || takes_start)
}

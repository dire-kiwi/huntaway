//! What a workflow's templates and wires say: from the task, its project's prompts and what the steps before said.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use rusqlite::Connection;

use super::graph::{MAX_JOIN, path_name, template_inputs};
use super::state::RunState;
use super::store;
use crate::contract::types::*;
use crate::error::Res;
use crate::platform::text::some;
use crate::prompts::project_defaults::{DEFAULT_MERGE, DEFAULT_REVIEW, DEFAULT_START};
use crate::prompts::workflow_fixes::numbered;

/// How many values may take one another.
const DEPTH: usize = 40;

fn own_or(own: Option<&String>, default: &str) -> String {
    own.and_then(|p| some(p)).unwrap_or_else(|| default.to_owned())
}
pub fn project_start(project: Option<&Project>) -> String {
    own_or(project.and_then(|p| p.start_prompt.as_ref()), DEFAULT_START)
}
pub fn project_review(project: Option<&Project>) -> String {
    own_or(project.and_then(|p| p.review_prompt.as_ref()), DEFAULT_REVIEW)
}

/// Whether a check that only needs the task holds.
pub fn holds(task: &Task, check: WorkflowCheck, value: Option<&str>) -> bool {
    match check {
        WorkflowCheck::HasPr => task.pr_url.as_deref().and_then(some).is_some(),
        WorkflowCheck::TaskType => task.task_type.map_or("code", TaskType::as_str) == value.unwrap_or("code"),
        WorkflowCheck::Label => value.is_some_and(|v| task.labels.iter().any(|l| l.as_str() == v)),
        WorkflowCheck::Changed | WorkflowCheck::HasCommits => false,
    }
}

pub struct Source<'a> {
    pub graph: &'a WorkflowGraph,
    pub workflow: &'a str,
    pub task: &'a Task,
    pub project: Option<&'a Project>,
    pub run: Option<&'a RunState>,
    /// The workflow's runs on the task before, the latest first.
    pub earlier: Vec<RunState>,
}
impl<'a> Source<'a> {
    pub fn of(c: &Connection, w: &'a Workflow, task: &'a Task, project: Option<&'a Project>, run: Option<&'a RunState>) -> Res<Self> {
        let earlier = store::earlier(c, &w.id, &task.id, run.map_or("", |r| &r.id), false)?;
        Ok(Self { graph: run.map_or(&w.graph, |r| &r.graph), workflow: &w.name, task, project, run, earlier })
    }

    fn named(&self, name: &str) -> Option<String> {
        let task = self.task;
        let builtin = match name {
            "task.key" => Some(task.key.clone()),
            "task.title" => Some(task.title.clone()),
            "task.description" => Some(task.description.clone()),
            "branch" => Some(task.branch.clone().unwrap_or_default()),
            "commit" => Some(self.run.and_then(|r| r.head.clone()).unwrap_or_default()),
            "workflow" => Some(self.workflow.to_owned()),
            "issues" => Some(self.run.map(|r| numbered(&r.issues())).unwrap_or_default()),
            _ => None,
        };
        if builtin.is_some() {
            return builtin;
        }
        let (id, field) = name.split_once('.')?;
        let run = self.run?;
        let node = run.nodes.get(id)?;
        match field {
            "text" => Some(node.text.clone().unwrap_or_default()),
            "issues" => Some(numbered(&node.issues.clone().unwrap_or_default())),
            "verdict" => Some(node.verdict.map(|v| v.to_string()).unwrap_or_default()),
            "path" if matches!(run.graph.node(id), Some(WorkflowNode::Split { .. })) => Some(node.port.as_deref().map(path_name).unwrap_or_default()),
            _ => None,
        }
    }
    /// A template with what it names filled in; what isn't known stays as it is.
    fn render(&self, text: &str, vars: &HashMap<String, String>) -> String {
        static NAMED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{([^}]*)\}\}").expect("a pattern"));
        let fill = |m: &Captures<'_>| {
            let name = m[1].trim();
            vars.get(name).cloned().or_else(|| self.named(name)).unwrap_or_else(|| m[0].to_owned())
        };
        NAMED.replace_all(text, fill).into_owned()
    }

    /// What a step left: in this run, or in the latest before that got to it.
    fn left(&self, id: &str) -> Option<&WorkflowNodeRun> {
        let done = |r: &'_ RunState| r.node_state(id) == WorkflowNodeRunState::Done;
        self.run.into_iter().chain(&self.earlier).find(|r| done(r))?.nodes.get(id)
    }
    /// What an input is given: over its wire, or its own text.
    pub fn input(&self, node: &str, input: &str, own: &str) -> String {
        match self.graph.wire(node, input) {
            Some(e) => self.output(&e.from, &e.port, 0),
            None => self.render(own, &HashMap::new()),
        }
    }
    fn output(&self, id: &str, port: &str, depth: usize) -> String {
        use WorkflowNode as N;
        let Some(node) = self.graph.node(id).filter(|_| depth <= DEPTH) else { return String::new() };
        let wired = |name: &str| self.graph.wire(id, name).map(|e| self.output(&e.from, &e.port, depth + 1));
        let input = |name: &str| wired(name).unwrap_or_default();
        let task = self.task;
        let said = || self.left(id).and_then(|r| r.text.clone());
        match node {
            N::Agent { .. } => match (port, self.left(id)) {
                (_, None) => String::new(),
                ("issues", Some(r)) => numbered(&r.issues.clone().unwrap_or_default()),
                ("verdict", Some(r)) => r.verdict.map(|v| v.to_string()).unwrap_or_default(),
                (_, Some(r)) => r.text.clone().unwrap_or_default(),
            },
            N::OpenPr { .. } => said().or_else(|| task.pr_url.clone()).unwrap_or_default(),
            N::Split { .. } => said().unwrap_or_default(),
            N::Column { .. } => self.graph.done_note(node),
            N::Text { text, .. } => self.render(text, &HashMap::new()),
            N::Task { .. } => match port {
                "title" => task.title.clone(),
                "description" => task.description.clone(),
                "key" => task.key.clone(),
                "branch" => task.branch.clone().unwrap_or_default(),
                "commit" => self.run.and_then(|r| r.head.clone()).unwrap_or_default(),
                "pr" => task.pr_url.clone().unwrap_or_default(),
                "labels" => task.labels.iter().map(|l| l.as_str()).collect::<Vec<_>>().join(", "),
                _ => String::new(),
            },
            N::ProjectPrompt { which, .. } => match which {
                WorkflowNodeWhich::Start => project_start(self.project),
                WorkflowNodeWhich::Review => project_review(self.project),
                WorkflowNodeWhich::Merge => own_or(self.project.and_then(|p| p.merge_prompt.as_ref()), DEFAULT_MERGE),
            },
            N::Compose { template, .. } => {
                let vars = template_inputs(template).into_iter().filter_map(|name| wired(&name).map(|value| (name, value))).collect();
                self.render(template, &vars)
            }
            N::Join { separator, count, .. } => {
                let given: Vec<String> = (1..=(*count).clamp(1, MAX_JOIN)).map(|i| input(&format!("in{i}")).trim().to_owned()).collect();
                given.into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(&separator.replace("\\n", "\n"))
            }
            N::Switch { check, value, .. } => input(if holds(task, *check, value.as_deref()) { "yes" } else { "no" }),
            N::Trigger { .. } | N::Condition { .. } | N::SendToTask { .. } => String::new(),
        }
    }

    /// What the agent is sent for its work in a column, with what follows it unless that is wired somewhere.
    pub fn column_text(&self, column: &WorkflowNode, fallback: &str) -> String {
        let WorkflowNode::Column { id, prompt, .. } = column else { return String::new() };
        let own = some(&self.input(id, "prompt", prompt)).unwrap_or_else(|| fallback.to_owned());
        let wired = self.graph.edges.iter().any(|e| e.input.is_some() && e.from == *id && e.port == "next");
        let note = if wired { String::new() } else { self.graph.done_note(column) };
        [own, note].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n")
    }
}

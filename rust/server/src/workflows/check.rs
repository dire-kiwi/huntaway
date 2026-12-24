//! What a workflow may be: each node filled in, each edge between ports there are, and no way round but through a column.

use std::collections::{BTreeMap, HashSet};

use super::graph::{MAX_JOIN, PATHS, each, status_label, template_inputs};
use crate::contract::types::*;
use crate::platform::text::some;

pub const MAX_NODES: usize = 80;
pub const MAX_AGENTS: usize = 8;
pub const MAX_ROUNDS: i64 = 20;
/// Bytes.
pub const MAX_TEXT: usize = 20_000;
pub const MAX_SKILLS: usize = 10;
const MAX_WEIGHT: f64 = 1000.0;
const TASK_TYPES: [&str; 2] = ["code", "scratch"];

type Checked<T> = Result<T, String>;

fn chars(s: &str) -> usize {
    s.chars().count()
}
fn list<T: Copy>(all: &[T], word: fn(T) -> &'static str) -> String {
    all.iter().map(|x| word(*x)).collect::<Vec<_>>().join(", ")
}
fn or_none(names: &[impl AsRef<str>], none: &str) -> String {
    if names.is_empty() { none.into() } else { names.iter().map(AsRef::as_ref).collect::<Vec<_>>().join(", ") }
}
pub fn model_ok(model: &str) -> bool {
    chars(model) <= 100 && !model.starts_with('-') && !model.contains(|c: char| c.is_whitespace() || c.is_control())
}
/// A skill's name without what it's called with.
pub fn skill_name(s: &str) -> String {
    s.trim().trim_start_matches(['/', '$']).to_owned()
}
pub fn name(given: &str) -> Checked<String> {
    some(given).filter(|n| chars(n) <= 100).ok_or_else(|| "name must be 1 to 100 characters".into())
}

/// A text that fits, or which one it is that doesn't.
fn fits(text: &str, max: usize, what: impl FnOnce() -> String) -> Checked<()> {
    if text.len() <= max { Ok(()) } else { Err(format!("{} is longer than {max} bytes", what())) }
}
fn check_value(what: &str, id: &str, check: WorkflowCheck, value: &mut Option<String>) -> Checked<()> {
    let given = value.take().as_deref().and_then(some);
    let is = |all: &[&str]| given.as_deref().is_some_and(|v| all.contains(&v));
    *value = match check {
        WorkflowCheck::TaskType if is(&TASK_TYPES) => given,
        WorkflowCheck::TaskType => return Err(format!("{what} {id} needs a task type: {}", TASK_TYPES.join(" or "))),
        WorkflowCheck::Label if given.as_deref().is_some_and(|v| DocumentLabel::read(v).is_some()) => given,
        WorkflowCheck::Label => return Err(format!("{what} {id} needs a label: {}", list(DocumentLabel::ALL, DocumentLabel::as_str))),
        _ => None,
    };
    Ok(())
}
fn dropped(flag: &mut Option<bool>) {
    *flag = flag.filter(|f| *f);
}

/// A node as it is kept. `waits`: it is a column where the task's agent works.
fn check_node(mut node: WorkflowNode, waits: bool, configs: &[String]) -> Checked<WorkflowNode> {
    use WorkflowNode as N;
    let is_data = node.is_data();
    let id = node.id().trim().to_owned();
    if !(1..=40).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(format!("node id \"{id}\" must be 1 to 40 letters, digits, - or _"));
    }
    each!(&mut node, id).clone_from(&id);
    let join = each!(&mut node, join);
    *join = join.filter(|j| *j == WorkflowJoin::All);
    let label = each!(&mut node, label);
    *label = label.take().as_deref().and_then(some).filter(|_| is_data);
    if label.as_deref().is_some_and(|l| chars(l) > 60) {
        return Err(format!("value {id}'s name is longer than 60 characters"));
    }
    match &mut node {
        N::Column { status, prompt, done_when, max_rounds, .. } => {
            let blank = prompt.trim().is_empty();
            match status {
                Status::Done if !blank => return Err(format!("column {id} can't have a prompt: the agent has no work in Done")),
                Status::NeedsAttention if !blank => {
                    return Err(format!("column {id} can't have a prompt: in Needs attention the agent waits for the user"));
                }
                _ => fits(prompt, MAX_TEXT, || format!("column {id}'s prompt"))?,
            }
            *done_when = done_when.filter(|d| waits && *d == WorkflowDoneWhen::Finish);
            if done_when.is_some() && *status == Status::ReadyForMerge {
                return Err(format!("column {id}'s work is done when the task is merged, not when the agent says so"));
            }
            *max_rounds = max_rounds.filter(|_| *status == Status::InProgress);
            if max_rounds.is_some_and(|r| !(1..=MAX_ROUNDS).contains(&r)) {
                return Err(format!("column {id} can give the agent its work 1 to {MAX_ROUNDS} times in a row"));
            }
        }
        N::Condition { check, value, .. } => check_value("condition", &id, *check, value)?,
        N::Switch { check, value, .. } => {
            if matches!(check, WorkflowCheck::Changed | WorkflowCheck::HasCommits) {
                return Err(format!("switch {id} checks has_pr, task_type, label"));
            }
            check_value("switch", &id, *check, value)?;
        }
        N::Agent { name, prompt, claude_config_id, model, effort, skills, disabled_mcp_servers, tab, input_only, keep_conversation, .. } => {
            *name = some(name).filter(|n| chars(n) <= 60).ok_or_else(|| format!("agent step {id} needs a name of 1 to 60 characters"))?;
            fits(prompt, MAX_TEXT, || format!("agent step {id}'s prompt"))?;
            for text in [&mut *claude_config_id, &mut *model, &mut *effort, &mut *tab] {
                *text = text.take().as_deref().and_then(some);
            }
            if let Some(config) = claude_config_id.as_ref().filter(|c| !configs.contains(c)) {
                return Err(format!("agent step {id}'s claude_config_id {config} isn't one of the project's (or profile's) agent configs"));
            }
            if model.as_deref().is_some_and(|m| !model_ok(m)) {
                return Err(format!("agent step {id}'s model must be a model's name of up to 100 characters, without spaces"));
            }
            if effort.as_deref().is_some_and(|e| Effort::read(e).is_none()) {
                return Err(format!("agent step {id}'s effort must be one of {}", list(Effort::ALL, Effort::as_str)));
            }
            let used: Vec<String> = skills.take().unwrap_or_default().iter().filter(|s| !s.trim().is_empty()).map(|s| skill_name(s)).collect();
            if used.len() > MAX_SKILLS {
                return Err(format!("agent step {id} has more than {MAX_SKILLS} skills"));
            }
            *skills = Some(used).filter(|s| !s.is_empty());
            let mut off: Vec<String> = vec![];
            for server in disabled_mcp_servers.take().unwrap_or_default().iter().filter_map(|s| some(s)) {
                if !off.contains(&server) {
                    off.push(server);
                }
            }
            if off.len() > 50 || off.iter().any(|s| chars(s) > 100) {
                return Err(format!("agent step {id} turns off more than 50 MCP servers, or one with a name over 100 characters"));
            }
            *disabled_mcp_servers = Some(off).filter(|s| !s.is_empty());
            if tab.as_deref().is_some_and(|t| chars(t) > 30) {
                return Err(format!("agent step {id}'s tab name is longer than 30 characters"));
            }
            dropped(input_only);
            dropped(keep_conversation);
        }
        N::Split { weights, each_run, .. } => {
            if !(2..=PATHS.len()).contains(&weights.len()) {
                return Err(format!("A/B test {id} has 2 to {} paths", PATHS.len()));
            }
            if weights.iter().any(|w| !(0.0..=MAX_WEIGHT).contains(w)) {
                return Err(format!("A/B test {id}'s weights must be 0 to {MAX_WEIGHT}"));
            }
            if weights.iter().all(|w| *w <= 0.0) {
                return Err(format!("A/B test {id} needs a path with a weight above 0"));
            }
            dropped(each_run);
        }
        N::SendToTask { message, max_rounds, .. } => {
            fits(message, MAX_TEXT, || format!("send step {id}'s message"))?;
            if !(0..=MAX_ROUNDS).contains(max_rounds) {
                return Err(format!("send step {id} can have at most {MAX_ROUNDS} rounds"));
            }
        }
        N::OpenPr { title, body, draft, .. } => {
            *title = title.trim().to_owned();
            fits(title, 1000, || format!("pull request step {id}'s title"))?;
            fits(body, MAX_TEXT, || format!("pull request step {id}'s body"))?;
            dropped(draft);
        }
        N::Text { text, .. } => fits(text, MAX_TEXT, || format!("text {id}"))?,
        N::Compose { template, .. } => {
            fits(template, MAX_TEXT, || format!("compose {id}'s template"))?;
            if template_inputs(template).len() > 20 {
                return Err(format!("compose {id} has more than 20 inputs"));
            }
        }
        N::Join { count, separator, .. } => {
            if !(1..=MAX_JOIN).contains(count) {
                return Err(format!("join {id} takes 1 to {MAX_JOIN} inputs"));
            }
            if chars(separator) > 100 {
                return Err(format!("join {id}'s separator is longer than 100 characters"));
            }
        }
        N::Trigger { on, .. } => "manual".clone_into(on),
        N::Task { .. } | N::ProjectPrompt { .. } => {}
    }
    Ok(node)
}

fn check_edges(g: &WorkflowGraph) -> Checked<()> {
    let merged = g.after_merge();
    let mut seen: HashSet<(&str, &str, &str)> = HashSet::new();
    for e in &g.edges {
        let WorkflowEdge { from, port, to, input } = e;
        let source = g.node(from).ok_or_else(|| format!("an edge comes from node {from}, which isn't in the graph"))?;
        let target = g.node(to).ok_or_else(|| format!("an edge goes to node {to}, which isn't in the graph"))?;
        if let Some(input) = input {
            let (outs, ins) = (source.outputs(), target.inputs());
            if !outs.contains(&port.as_str()) {
                return Err(format!("node {from} gives no value {port} (it gives {})", or_none(outs, "none")));
            }
            if !ins.contains(input) {
                return Err(format!("node {to} has no input {input} (it has {})", or_none(&ins, "none")));
            }
            if !seen.insert((to, input, "")) {
                return Err(format!("node {to}'s input {input} has two wires into it"));
            }
            continue;
        }
        let outs = source.ports();
        if !outs.contains(&port.as_str()) {
            return Err(format!("node {from} has no port {port} (it has {})", or_none(outs, "none: it gives values")));
        }
        if matches!(target, WorkflowNode::Trigger { .. }) {
            return Err("no edge can go into the start".into());
        }
        if target.is_data() {
            return Err(format!("node {to} gives values, so no run goes into it: wire a value into one of its inputs instead"));
        }
        if target.column() == Some(Status::Done) && !merged.contains(from.as_str()) {
            return Err("only Ready for merge's done (and the steps after it) can go into Done: a task is done once it's merged".into());
        }
        if !seen.insert((from, port, to)) {
            return Err(format!("the edge from {from}.{port} to {to} is there twice"));
        }
    }
    Ok(())
}

/// The first node, by its id, on a way round along these edges, or after one.
fn cycle<'a>(nodes: impl Iterator<Item = &'a WorkflowNode>, edges: &[&'a WorkflowEdge]) -> Option<&'a str> {
    let mut into: BTreeMap<&str, usize> = nodes.map(|n| (n.id(), 0)).collect();
    for e in edges {
        *into.entry(&e.to).or_default() += 1;
    }
    let mut ready: Vec<&str> = into.iter().filter(|(_, n)| **n == 0).map(|(id, _)| *id).collect();
    while let Some(id) = ready.pop() {
        into.remove(id);
        for e in edges.iter().filter(|e| e.from == id) {
            let left = into.entry(&e.to).or_default();
            *left -= 1;
            if *left == 0 {
                ready.push(&e.to);
            }
        }
    }
    into.into_keys().next()
}

/// A graph as it is kept, or why there can't be one like it.
pub fn graph(given: &WorkflowGraph, configs: &[String]) -> Checked<WorkflowGraph> {
    if given.nodes.len() > MAX_NODES {
        return Err(format!("a workflow has at most {MAX_NODES} nodes"));
    }
    let mut g = given.clone();
    for n in &mut g.nodes {
        let id = each!(n, id);
        *id = id.trim().to_owned();
    }
    for e in &mut g.edges {
        (e.from, e.to) = (e.from.trim().to_owned(), e.to.trim().to_owned());
    }
    g.nodes = g.nodes.iter().map(|n| check_node(n.clone(), g.waits_at(n), configs)).collect::<Result<_, _>>()?;
    let (mut ids, mut columns) = (HashSet::new(), HashSet::new());
    for n in &g.nodes {
        if !ids.insert(n.id()) {
            return Err(format!("two nodes have the id {}", n.id()));
        }
        if let Some(status) = n.column().filter(|s| !columns.insert(*s)) {
            return Err(format!("two nodes are the column {}: a workflow has one node for each column", status_label(status)));
        }
    }
    let count = |is: fn(&WorkflowNode) -> bool| g.nodes.iter().filter(|n| is(n)).count();
    match count(|n| matches!(n, WorkflowNode::Trigger { .. })) {
        0 if columns.is_empty() => return Err("a workflow needs a column node (or a start, to run it only by hand)".into()),
        0 | 1 => {}
        _ => return Err("a workflow has one start for runs by hand at most".into()),
    }
    if count(|n| matches!(n, WorkflowNode::Agent { .. })) > MAX_AGENTS {
        return Err(format!("a workflow has at most {MAX_AGENTS} agent steps"));
    }
    check_edges(&g)?;
    let runs: Vec<&WorkflowEdge> = g.flow().filter(|e| !g.node(&e.to).is_some_and(WorkflowNode::is_column)).collect();
    if let Some(at) = cycle(g.nodes.iter(), &runs) {
        return Err(format!(
            "the graph goes round in a loop through {at}: a run goes forward from where it starts (go round again through a column, or by sending to the task's agent)"
        ));
    }
    let is_data = |id: &str| g.node(id).is_some_and(WorkflowNode::is_data);
    let wires: Vec<&WorkflowEdge> = g.edges.iter().filter(|e| e.input.is_some() && is_data(&e.from) && is_data(&e.to)).collect();
    if let Some(at) = cycle(g.nodes.iter().filter(|n| n.is_data()), &wires) {
        return Err(format!("values go round in a loop through {at}: a data node can't take its own value"));
    }
    Ok(g)
}

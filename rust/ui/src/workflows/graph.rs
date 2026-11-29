//! A workflow's graph as the editor changes it (settings/workflows/graph.ts and useGraph.ts's rules): what every node
//! has (its place, label and join), what the board adds to a column's prompt, which lines would make a loop, fresh ids,
//! and a node changed by a patch of its fields.

use huntaway_protocol::contracts::{
    Status, WORKFLOW_PATHS, WorkflowDoneWhen, WorkflowEdge, WorkflowGraph, WorkflowJoin,
    WorkflowNode, WorkflowOutput,
};
use huntaway_protocol::domain::workflow::{is_data_node, workflow_data_inputs};
use serde_json::{Map, Value};

use super::text::status_label;

/// `$body` with `$p` bound to the node's fields, whichever its kind.
macro_rules! each {
    ($n:expr, $p:ident => $body:expr) => {
        match $n {
            WorkflowNode::Trigger($p) => $body,
            WorkflowNode::Column($p) => $body,
            WorkflowNode::Condition($p) => $body,
            WorkflowNode::Agent($p) => $body,
            WorkflowNode::Split($p) => $body,
            WorkflowNode::SendToTask($p) => $body,
            WorkflowNode::OpenPr($p) => $body,
            WorkflowNode::Text($p) => $body,
            WorkflowNode::Task($p) => $body,
            WorkflowNode::ProjectPrompt($p) => $body,
            WorkflowNode::Compose($p) => $body,
            WorkflowNode::Join($p) => $body,
            WorkflowNode::Switch($p) => $body,
        }
    };
}

/// Where the node is on the canvas.
pub fn pos(n: &WorkflowNode) -> (f32, f32) {
    each!(n, p => (p.x as f32, p.y as f32))
}

pub fn set_pos(n: &mut WorkflowNode, x: f64, y: f64) {
    each!(n, p => { p.x = x; p.y = y; })
}

pub fn set_id(n: &mut WorkflowNode, id: &str) {
    each!(n, p => p.id = id.to_string())
}

pub fn label_of(n: &WorkflowNode) -> Option<&str> {
    each!(n, p => p.label.as_deref())
}

pub fn join_of(n: &WorkflowNode) -> Option<WorkflowJoin> {
    each!(n, p => p.join)
}

pub fn node<'a>(g: &'a WorkflowGraph, id: &str) -> Option<&'a WorkflowNode> {
    g.nodes.iter().find(|n| n.id() == id)
}

fn flow(g: &WorkflowGraph) -> impl Iterator<Item = &WorkflowEdge> {
    g.edges.iter().filter(|e| e.input.is_none())
}

fn is_column(g: &WorkflowGraph, id: &str) -> bool {
    matches!(node(g, id), Some(WorkflowNode::Column(_)))
}

/// What the board does once column node `id`'s work is done: the steps after its done, up to the columns they move
/// the task to.
pub fn after_done(g: &WorkflowGraph, id: &str) -> Vec<String> {
    let mut then: Vec<String> = Vec::new();
    let mut seen = vec![id.to_string()];
    let mut next: Vec<String> = flow(g)
        .filter(|e| e.from == id && e.port == "done")
        .map(|e| e.to.clone())
        .collect();
    while !next.is_empty() {
        let mut later = Vec::new();
        for to in &next {
            if seen.contains(to) {
                continue;
            }
            seen.push(to.clone());
            let Some(n) = node(g, to) else { continue };
            match n {
                WorkflowNode::Column(c) => {
                    then.push(format!("moves the task to {}", status_label(c.status)));
                    continue;
                }
                WorkflowNode::OpenPr(_) => then.push(
                    "pushes your branch and opens its pull request (so don't open one yourself)"
                        .into(),
                ),
                WorkflowNode::Agent(a) => then.push(if a.output == WorkflowOutput::Verdict {
                    format!("has \"{}\" review your work", a.name)
                } else {
                    format!("has \"{}\" read your work", a.name)
                }),
                WorkflowNode::SendToTask(_) => then.push("sends you what it found to fix".into()),
                _ => {}
            }
            // What happens when it goes well: not after a failure, or a send out of rounds.
            later.extend(
                flow(g)
                    .filter(|e| e.from == *to && e.port != "failed" && e.port != "exhausted")
                    .map(|e| e.to.clone()),
            );
        }
        next = later;
    }
    let mut out: Vec<String> = Vec::new();
    for t in then {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

fn joined(l: &[String]) -> String {
    match l {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What the board adds to a column's prompt: how the agent says it's done, and what the board does then.
pub fn done_note(g: &WorkflowGraph, id: &str) -> String {
    let Some(WorkflowNode::Column(c)) = node(g, id) else {
        return String::new();
    };
    let list = after_done(g, id);
    let finish = c.done_when == Some(WorkflowDoneWhen::Finish);
    if list.is_empty() && !finish {
        return String::new();
    }
    let mut p = if finish {
        "When the work you were asked for here is complete, call `finish_work`, then end your turn with a summary of what you did. A turn that ends without it leaves the task in Needs attention.".to_string()
    } else {
        "When you're done, end your turn with a summary of what you did.".to_string()
    };
    if !list.is_empty() {
        p.push_str(&format!(" The board then {}.", joined(&list)));
    }
    p
}

/// How the merging agent says it's merged, when the workflow's Ready for merge node `id` goes on to Done.
pub fn merge_note(g: &WorkflowGraph, id: &str) -> String {
    let list = after_done(g, id);
    if !list.iter().any(|l| l == "moves the task to Done") {
        return String::new();
    }
    format!(
        "Once it is merged, call `finish_work`, then end your turn with a summary of what you did: the board then {}. Don't set the task's status yourself. A turn that ends without `finish_work` leaves the task in Needs attention.",
        joined(&list)
    )
}

/// Ready for merge's node and the steps after its done that no other column or start reaches: what can go into Done.
pub fn after_merge(g: &WorkflowGraph) -> Vec<String> {
    let Some(merge) = g
        .nodes
        .iter()
        .find(|n| matches!(n, WorkflowNode::Column(c) if c.status == Status::ReadyForMerge))
    else {
        return vec![];
    };
    let reach = |from: &str, first: &dyn Fn(&WorkflowEdge) -> bool| {
        let mut out: Vec<String> = Vec::new();
        let mut next = vec![from.to_string()];
        while !next.is_empty() {
            let mut later = Vec::new();
            for id in &next {
                if out.contains(id) {
                    continue;
                }
                out.push(id.clone());
                for e in flow(g) {
                    if e.from == *id && (id != from || first(e)) && !is_column(g, &e.to) {
                        later.push(e.to.clone());
                    }
                }
            }
            next = later;
        }
        out
    };
    let mut merged = reach(merge.id(), &|e| e.port == "done");
    for n in &g.nodes {
        if n.id() == merge.id() || !matches!(n, WorkflowNode::Column(_) | WorkflowNode::Trigger(_))
        {
            continue;
        }
        for id in reach(n.id(), &|_| true) {
            if id != merge.id() {
                merged.retain(|m| *m != id);
            }
        }
    }
    merged
}

/// Whether `to` reaches `from` already, so an edge from `from` to `to` would make a loop (a path into a column ends
/// there).
pub fn reaches(g: &WorkflowGraph, to: &str, from: &str) -> bool {
    if is_column(g, to) {
        return false;
    }
    let mut seen: Vec<String> = Vec::new();
    let mut stack = vec![to.to_string()];
    while let Some(id) = stack.pop() {
        if id == from {
            return true;
        }
        if seen.contains(&id) {
            continue;
        }
        seen.push(id.clone());
        for e in flow(g) {
            if e.from == id && !is_column(g, &e.to) {
                stack.push(e.to.clone());
            }
        }
    }
    false
}

/// Whether a wire from data node `from` into data node `to` would make its value depend on itself.
pub fn data_loop(g: &WorkflowGraph, from: &str, to: &str) -> bool {
    let data = |id: &str| node(g, id).is_some_and(is_data_node);
    if !data(from) || !data(to) {
        return false;
    }
    let mut seen: Vec<String> = Vec::new();
    let mut stack = vec![to.to_string()];
    while let Some(id) = stack.pop() {
        if id == from {
            return true;
        }
        if seen.contains(&id) {
            continue;
        }
        seen.push(id.clone());
        for e in &g.edges {
            if e.input.is_some() && e.from == id && data(&e.to) {
                stack.push(e.to.clone());
            }
        }
    }
    false
}

/// A free id for a new node of a kind, e.g. `agent2`.
pub fn fresh_id(g: &WorkflowGraph, base: &str) -> String {
    (1..)
        .map(|i| format!("{base}{i}"))
        .find(|id| node(g, id).is_none())
        .unwrap_or_default()
}

/// Node `n` with `patch` made to it (a key given as `None` is taken off); as it was if that wouldn't be a node.
pub fn patch_node(n: &WorkflowNode, patch: &[(&str, Option<Value>)]) -> WorkflowNode {
    let Ok(Value::Object(mut out)) = serde_json::to_value(n) else {
        return n.clone();
    };
    for (k, v) in patch {
        match v {
            None => {
                out.remove(*k);
            }
            Some(v) => {
                out.insert(k.to_string(), v.clone());
            }
        }
    }
    serde_json::from_value(Value::Object(out)).unwrap_or_else(|_| n.clone())
}

/// A node of `body`'s settings (its kind's fields) at `id`, (`x`, `y`).
pub fn make_node(body: Value, id: &str, x: f64, y: f64) -> Option<WorkflowNode> {
    let Value::Object(mut m) = body else {
        return None;
    };
    m.insert("id".into(), Value::from(id));
    m.insert("x".into(), Value::from(x));
    m.insert("y".into(), Value::from(y));
    serde_json::from_value(Value::Object(m)).ok()
}

/// The graph with node `id` changed by `patch`, and the wires into inputs it no longer has gone.
pub fn update_node(g: &mut WorkflowGraph, id: &str, patch: &[(&str, Option<Value>)]) {
    for n in g.nodes.iter_mut() {
        if n.id() == id {
            *n = patch_node(n, patch);
        }
    }
    let inputs = node(g, id).map(workflow_data_inputs).unwrap_or_default();
    g.edges
        .retain(|e| e.to != id || e.input.as_ref().is_none_or(|i| inputs.contains(i)));
}

/// Takes an A/B test's path `i` out, with its lines; the paths after it move up a letter, with theirs.
pub fn remove_path(g: &mut WorkflowGraph, id: &str, i: usize) {
    for n in g.nodes.iter_mut() {
        if let WorkflowNode::Split(s) = n
            && s.id == id
            && i < s.weights.len()
        {
            s.weights.remove(i);
        }
    }
    let edges = std::mem::take(&mut g.edges);
    for mut e in edges {
        let k = if e.from == id && e.input.is_none() {
            WORKFLOW_PATHS.iter().position(|p| *p == e.port)
        } else {
            None
        };
        match k {
            Some(k) if k >= i => {
                if k == i || k == 0 {
                    continue;
                }
                e.port = WORKFLOW_PATHS[k - 1].to_string();
                g.edges.push(e);
            }
            _ => g.edges.push(e),
        }
    }
}

/// Renames node `id` to what's left of `raw` (letters, digits, `_` and `-`, 40 at most), with its edges; the new id,
/// or none when it can't be.
pub fn rename_node(g: &mut WorkflowGraph, id: &str, raw: &str) -> Option<String> {
    let next: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(40)
        .collect();
    if next.is_empty() || next == id || node(g, &next).is_some() {
        return None;
    }
    for n in g.nodes.iter_mut() {
        if n.id() == id {
            set_id(n, &next);
        }
    }
    for e in g.edges.iter_mut() {
        if e.from == id {
            e.from = next.clone();
        }
        if e.to == id {
            e.to = next.clone();
        }
    }
    Some(next)
}

/// The value of a node's field, as the JSON it saves.
pub fn field(n: &WorkflowNode, key: &str) -> Value {
    match serde_json::to_value(n) {
        Ok(Value::Object(m)) => m.get(key).cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// A JSON object of `pairs` (a node's body).
pub fn obj(pairs: &[(&str, Value)]) -> Value {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert(k.to_string(), v.clone());
    }
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn g(v: Value) -> WorkflowGraph {
        serde_json::from_value(v).unwrap()
    }

    fn review() -> WorkflowGraph {
        g(json!({"nodes": [
            {"id": "work", "kind": "column", "status": "in_progress", "prompt": "", "x": 20, "y": 120},
            {"id": "pr", "kind": "open_pr", "title": "", "body": "", "x": 420, "y": 40},
            {"id": "reviewer", "kind": "agent", "name": "Reviewer", "prompt": "", "output": "verdict", "x": 0, "y": 0},
            {"id": "fix", "kind": "send_to_task", "message": "", "max_rounds": 2, "x": 0, "y": 0},
            {"id": "review", "kind": "column", "status": "in_review", "prompt": "", "x": 650, "y": 120},
            {"id": "merge", "kind": "column", "status": "ready_for_merge", "prompt": "", "x": 0, "y": 0},
            {"id": "done", "kind": "column", "status": "done", "prompt": "", "x": 0, "y": 0}
        ], "edges": [
            {"from": "work", "port": "done", "to": "pr"},
            {"from": "pr", "port": "opened", "to": "reviewer"},
            {"from": "pr", "port": "failed", "to": "fix"},
            {"from": "reviewer", "port": "issues", "to": "fix"},
            {"from": "reviewer", "port": "pass", "to": "review"},
            {"from": "merge", "port": "done", "to": "done"}
        ]}))
    }

    #[test]
    fn a_columns_note_says_what_the_board_does_then() {
        let g = review();
        assert_eq!(
            done_note(&g, "work"),
            "When you're done, end your turn with a summary of what you did. The board then pushes your branch and opens its pull request (so don't open one yourself), has \"Reviewer\" review your work, sends you what it found to fix and moves the task to In review."
        );
        assert_eq!(done_note(&g, "review"), "");
        assert!(merge_note(&g, "merge").contains("the board then moves the task to Done."));
        assert_eq!(after_merge(&g), vec!["merge".to_string()]);
    }

    #[test]
    fn loops_and_ids() {
        let mut g = review();
        assert!(reaches(&g, "pr", "fix"));
        assert!(!reaches(&g, "review", "fix"));
        assert_eq!(fresh_id(&g, "agent"), "agent1");
        assert_eq!(
            rename_node(&mut g, "pr", "p r!"),
            Some("pr".into()).filter(|_| false)
        );
        assert_eq!(rename_node(&mut g, "pr", "open-pr"), Some("open-pr".into()));
        assert!(g.edges.iter().any(|e| e.from == "open-pr"));
    }

    #[test]
    fn a_patch_makes_a_node_or_leaves_it() {
        let g = review();
        let n = patch_node(&g.nodes[3], &[("max_rounds", Some(json!(5)))]);
        assert_eq!(field(&n, "max_rounds"), json!(5));
        let same = patch_node(&g.nodes[3], &[("max_rounds", None)]);
        assert_eq!(same, g.nodes[3]);
    }

    #[test]
    fn removing_a_path_moves_the_later_ones_up() {
        let mut g = g(json!({"nodes": [
            {"id": "ab", "kind": "split", "weights": [1, 2, 3], "x": 0, "y": 0}
        ], "edges": [
            {"from": "ab", "port": "a", "to": "x"},
            {"from": "ab", "port": "b", "to": "y"},
            {"from": "ab", "port": "c", "to": "z"}
        ]}));
        remove_path(&mut g, "ab", 1);
        let ports: Vec<_> = g
            .edges
            .iter()
            .map(|e| (e.port.as_str(), e.to.as_str()))
            .collect();
        assert_eq!(ports, vec![("a", "x"), ("b", "z")]);
    }
}

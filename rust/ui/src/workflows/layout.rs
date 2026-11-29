//! Arranging a workflow's nodes (the editor's Arrange, settings/workflows/workflowLayout.ts): its steps in columns by
//! how far along a run they come, each value in the column before the step it goes into, and each column's nodes in the
//! order that keeps the wires between them straightest, so that few cross.

use std::collections::{HashMap, HashSet};

use huntaway_protocol::contracts::{Status, WorkflowEdge, WorkflowGraph, WorkflowNode};
use huntaway_protocol::domain::workflow::is_data_node;

use super::geometry::{IN_Y, NODE_W, in_y, node_h, out_y, port_y, ports_of};
use super::graph::{pos, set_pos};

const GAP_X: f32 = 90.;
const GAP_Y: f32 = 30.;
const ORIGIN: f32 = 20.;
const SWEEPS: usize = 8;
const COLUMNS: [Status; 7] = [
    Status::Backlog,
    Status::Todo,
    Status::InProgress,
    Status::InReview,
    Status::ReadyForMerge,
    Status::NeedsAttention,
    Status::Done,
];

fn from_y(n: &WorkflowNode, e: &WorkflowEdge) -> f32 {
    if e.input.is_some() {
        out_y(n, &e.port)
    } else {
        port_y(ports_of(n).iter().position(|p| *p == e.port).unwrap_or(0))
    }
}

fn to_y(n: &WorkflowNode, e: &WorkflowEdge) -> f32 {
    match &e.input {
        Some(i) => in_y(n, i),
        None => IN_Y,
    }
}

/// Where runs start: the start, then the columns in the board's order, then the other steps.
fn rank(n: &WorkflowNode) -> i32 {
    match n {
        WorkflowNode::Trigger(_) => -1,
        WorkflowNode::Column(c) => COLUMNS
            .iter()
            .position(|s| *s == c.status)
            .map_or(8, |i| i as i32 + 1),
        _ => COLUMNS.len() as i32 + 2,
    }
}

fn by_start(a: &WorkflowNode, b: &WorkflowNode) -> std::cmp::Ordering {
    let (ax, ay) = pos(a);
    let (bx, by) = pos(b);
    rank(a)
        .cmp(&rank(b))
        .then(ax.total_cmp(&bx))
        .then(ay.total_cmp(&by))
}

/// `graph` with its nodes moved to their arranged places (its edges as they are).
pub fn arrange(graph: &WorkflowGraph) -> WorkflowGraph {
    let nodes = &graph.nodes;
    if nodes.is_empty() {
        return graph.clone();
    }
    let by_id: HashMap<&str, &WorkflowNode> = nodes.iter().map(|n| (n.id(), n)).collect();
    let data = |id: &str| by_id.get(id).is_some_and(|n| is_data_node(n));
    let edges: Vec<&WorkflowEdge> = graph
        .edges
        .iter()
        .filter(|e| {
            by_id.contains_key(e.from.as_str())
                && by_id.contains_key(e.to.as_str())
                && e.from != e.to
        })
        .collect();
    let flow: Vec<&WorkflowEdge> = edges
        .iter()
        .copied()
        .filter(|e| e.input.is_none() && !data(&e.from) && !data(&e.to))
        .collect();
    let wires: Vec<&WorkflowEdge> = edges
        .iter()
        .copied()
        .filter(|e| e.input.is_some())
        .collect();
    let steps: Vec<&WorkflowNode> = nodes.iter().filter(|n| !is_data_node(n)).collect();

    // The lines that go back round don't count for the columns: a depth-first walk from where runs start finds them.
    let mut out: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, e) in flow.iter().enumerate() {
        out.entry(e.from.as_str()).or_default().push(i);
    }
    let into: HashSet<&str> = flow.iter().map(|e| e.to.as_str()).collect();
    let mut roots: Vec<&WorkflowNode> = steps
        .iter()
        .copied()
        .filter(|n| !into.contains(n.id()))
        .collect();
    roots.sort_by(|a, b| by_start(a, b));
    let mut all = steps.clone();
    all.sort_by(|a, b| by_start(a, b));
    roots.extend(all);
    let mut back: HashSet<usize> = HashSet::new();
    let mut state: HashMap<&str, bool> = HashMap::new(); // false: open, true: done
    fn walk<'a>(
        id: &'a str,
        flow: &[&'a WorkflowEdge],
        out: &HashMap<&'a str, Vec<usize>>,
        state: &mut HashMap<&'a str, bool>,
        back: &mut HashSet<usize>,
    ) {
        state.insert(id, false);
        for &i in out.get(id).map(Vec::as_slice).unwrap_or(&[]) {
            let to = flow[i].to.as_str();
            match state.get(to) {
                Some(false) => {
                    back.insert(i);
                }
                Some(true) => {}
                None => walk(to, flow, out, state, back),
            }
        }
        state.insert(id, true);
    }
    for r in &roots {
        if !state.contains_key(r.id()) {
            walk(r.id(), &flow, &out, &mut state, &mut back);
        }
    }

    // A step's column: the longest way to it from a start.
    let mut col: HashMap<String, i64> = HashMap::new();
    let mut ins: HashMap<&str, Vec<&WorkflowEdge>> = HashMap::new();
    for (i, e) in flow.iter().enumerate() {
        if !back.contains(&i) {
            ins.entry(e.to.as_str()).or_default().push(e);
        }
    }
    fn step_col(
        id: &str,
        ins: &HashMap<&str, Vec<&WorkflowEdge>>,
        col: &mut HashMap<String, i64>,
    ) -> i64 {
        if let Some(c) = col.get(id) {
            return *c;
        }
        col.insert(id.to_string(), 0);
        let mut c = 0;
        for e in ins.get(id).map(Vec::as_slice).unwrap_or(&[]) {
            c = c.max(step_col(&e.from, ins, col) + 1);
        }
        col.insert(id.to_string(), c);
        c
    }
    for n in &steps {
        step_col(n.id(), &ins, &mut col);
    }
    // A value's: the one before the first step (or value) it goes into; one that goes nowhere, the first.
    let mut uses: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in &wires {
        uses.entry(e.from.as_str()).or_default().push(e.to.as_str());
    }
    let mut seen: HashSet<String> = HashSet::new();
    #[allow(clippy::too_many_arguments)]
    fn value_col(
        id: &str,
        uses: &HashMap<&str, Vec<&str>>,
        data: &dyn Fn(&str) -> bool,
        ins: &HashMap<&str, Vec<&WorkflowEdge>>,
        col: &mut HashMap<String, i64>,
        seen: &mut HashSet<String>,
    ) -> i64 {
        if let Some(c) = col.get(id) {
            return *c;
        }
        if !seen.insert(id.to_string()) {
            return 0;
        }
        let to = uses.get(id).cloned().unwrap_or_default();
        let c = if to.is_empty() {
            0
        } else {
            to.iter()
                .map(|t| {
                    (if data(t) {
                        value_col(t, uses, data, ins, col, seen)
                    } else {
                        step_col(t, ins, col)
                    }) - 1
                })
                .min()
                .unwrap_or(0)
        };
        col.insert(id.to_string(), c);
        c
    }
    for n in nodes.iter().filter(|n| is_data_node(n)) {
        value_col(n.id(), &uses, &data, &ins, &mut col, &mut seen);
    }
    let least = col.values().copied().min().unwrap_or(0);
    let mut columns: Vec<Vec<&WorkflowNode>> = Vec::new();
    for n in nodes {
        let c = (col.get(n.id()).copied().unwrap_or(0) - least) as usize;
        if columns.len() <= c {
            columns.resize(c + 1, Vec::new());
        }
        columns[c].push(n);
    }
    for c in columns.iter_mut() {
        c.sort_by(|a, b| {
            let (ax, ay) = pos(a);
            let (bx, by) = pos(b);
            ay.total_cmp(&by).then(ax.total_cmp(&bx))
        });
    }

    let mut place: HashMap<String, (f32, f32)> = HashMap::new();
    for (i, c) in columns.iter().enumerate() {
        let mut y = ORIGIN;
        for n in c {
            place.insert(
                n.id().to_string(),
                (ORIGIN + i as f32 * (NODE_W + GAP_X), y),
            );
            y += node_h(n) + GAP_Y;
        }
    }
    let ends: Vec<&WorkflowEdge> = edges
        .iter()
        .copied()
        .filter(|e| {
            !flow
                .iter()
                .enumerate()
                .any(|(i, f)| back.contains(&i) && std::ptr::eq(*f, *e))
        })
        .collect();
    let at = |place: &HashMap<String, (f32, f32)>, id: &str| {
        place.get(id).copied().unwrap_or((ORIGIN, ORIGIN))
    };
    let level =
        |place: &HashMap<String, (f32, f32)>, n: &WorkflowNode, from_left: bool| -> Option<f32> {
            let mut ys = Vec::new();
            for e in &ends {
                let (Some(from), Some(to)) = (by_id.get(e.from.as_str()), by_id.get(e.to.as_str()))
                else {
                    continue;
                };
                if from_left && e.to == n.id() {
                    ys.push(at(place, &e.from).1 + from_y(from, e) - to_y(n, e));
                }
                if !from_left && e.from == n.id() {
                    ys.push(at(place, &e.to).1 + to_y(to, e) - from_y(n, e));
                }
            }
            (!ys.is_empty()).then(|| ys.iter().sum::<f32>() / ys.len() as f32)
        };
    let sweep =
        |place: &mut HashMap<String, (f32, f32)>, c: &mut Vec<&WorkflowNode>, from_left: bool| {
            let wanted: HashMap<String, f32> = c
                .iter()
                .map(|n| {
                    (
                        n.id().to_string(),
                        level(place, n, from_left).unwrap_or(at(place, n.id()).1),
                    )
                })
                .collect();
            let want = |n: &WorkflowNode| wanted.get(n.id()).copied().unwrap_or(0.);
            c.sort_by(|a, b| want(a).total_cmp(&want(b)));
            let mut next = ORIGIN;
            for n in c.iter() {
                let y = next.max((want(n) / 10.).round() * 10.);
                let p = place.entry(n.id().to_string()).or_insert((ORIGIN, ORIGIN));
                p.1 = y;
                next = y + node_h(n) + GAP_Y;
            }
        };
    let mut filled: Vec<Vec<&WorkflowNode>> =
        columns.into_iter().filter(|c| !c.is_empty()).collect();
    let len = filled.len();
    for _ in 0..SWEEPS {
        for c in filled.iter_mut().skip(1) {
            sweep(&mut place, c, true);
        }
        for i in (0..len.saturating_sub(1)).rev() {
            sweep(&mut place, &mut filled[i], false);
        }
    }
    for c in filled.iter_mut().skip(1) {
        sweep(&mut place, c, true);
    }
    let top = place.values().map(|p| p.1).fold(f32::INFINITY, f32::min);
    let mut g = graph.clone();
    for n in g.nodes.iter_mut() {
        let (x, y) = at(&place, n.id());
        set_pos(n, x as f64, (y - top + ORIGIN) as f64);
    }
    g
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn steps_go_in_columns_along_the_way_a_run_goes() {
        let g: WorkflowGraph = serde_json::from_value(json!({"nodes": [
            {"id": "b", "kind": "condition", "check": "has_pr", "x": 0, "y": 0},
            {"id": "a", "kind": "trigger", "on": "manual", "x": 500, "y": 300},
            {"id": "t", "kind": "text", "text": "", "x": 0, "y": 0},
            {"id": "s", "kind": "send_to_task", "message": "", "max_rounds": 1, "x": 0, "y": 0}
        ], "edges": [
            {"from": "a", "port": "out", "to": "b"},
            {"from": "b", "port": "yes", "to": "s"},
            {"from": "t", "port": "text", "to": "s", "input": "message"}
        ]}))
        .unwrap();
        let out = arrange(&g);
        let x = |id: &str| pos(out.nodes.iter().find(|n| n.id() == id).unwrap()).0;
        assert_eq!(x("a"), 20.);
        assert_eq!(x("b"), 20. + 270.);
        assert_eq!(x("s"), 20. + 540.);
        assert_eq!(x("t"), 20. + 270.);
    }
}

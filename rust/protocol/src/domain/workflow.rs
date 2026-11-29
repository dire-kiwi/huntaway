//! A project's workflow graph (packages/contracts/src/workflow.ts): the vocabulary the server and the editor share,
//! over the generated [`WorkflowNode`], [`WorkflowGraph`], [`WorkflowEdge`] and [`WorkflowRun`]. The constants
//! (`WORKFLOW_DATA_KINDS`, `WORKFLOW_PATHS`, `MAX_JOIN`…) are generated too.

use crate::contracts::{
    ColumnNode, MAX_JOIN, Status, WORKFLOW_DATA_KINDS, WORKFLOW_PATHS, WorkflowEdge, WorkflowGraph,
    WorkflowNode, WorkflowOutput, WorkflowRun, WorkflowRunState,
};
use crate::domain::learning_guide::{is_js_whitespace, js_trim};

impl WorkflowNode {
    /// The node's `kind`, as the wire tags it (`column`, `send_to_task`…).
    pub fn kind(&self) -> &'static str {
        match self {
            WorkflowNode::Trigger(_) => "trigger",
            WorkflowNode::Column(_) => "column",
            WorkflowNode::Condition(_) => "condition",
            WorkflowNode::Agent(_) => "agent",
            WorkflowNode::Split(_) => "split",
            WorkflowNode::SendToTask(_) => "send_to_task",
            WorkflowNode::OpenPr(_) => "open_pr",
            WorkflowNode::Text(_) => "text",
            WorkflowNode::Task(_) => "task",
            WorkflowNode::ProjectPrompt(_) => "project_prompt",
            WorkflowNode::Compose(_) => "compose",
            WorkflowNode::Join(_) => "join",
            WorkflowNode::Switch(_) => "switch",
        }
    }

    /// The node's `id`, which every kind has.
    pub fn id(&self) -> &str {
        match self {
            WorkflowNode::Trigger(n) => &n.id,
            WorkflowNode::Column(n) => &n.id,
            WorkflowNode::Condition(n) => &n.id,
            WorkflowNode::Agent(n) => &n.id,
            WorkflowNode::Split(n) => &n.id,
            WorkflowNode::SendToTask(n) => &n.id,
            WorkflowNode::OpenPr(n) => &n.id,
            WorkflowNode::Text(n) => &n.id,
            WorkflowNode::Task(n) => &n.id,
            WorkflowNode::ProjectPrompt(n) => &n.id,
            WorkflowNode::Compose(n) => &n.id,
            WorkflowNode::Join(n) => &n.id,
            WorkflowNode::Switch(n) => &n.id,
        }
    }
}

/// Whether it's a data node, which gives values and no run goes into.
pub fn is_data_node(n: &WorkflowNode) -> bool {
    WORKFLOW_DATA_KINDS.contains(&n.kind())
}

/// The `{{name}}`s of a compose template that are its inputs: those without a dot, in order, each once (JavaScript's
/// `/\{\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}\}/g`).
pub fn template_inputs(t: &str) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    let mut at = 0;
    while let Some(found) = t[at..].find("{{") {
        let open = at + found;
        match placeholder(t, open + 2) {
            Some((name, end)) => {
                if !out.contains(&name) {
                    out.push(name);
                }
                at = end;
            }
            // The regex tries again one place on: `{{{a}}` is `{{a}}` from its second brace.
            None => at = open + 1,
        }
    }
    out
}

/// `\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}\}` from byte `at`: the name and where the match ends.
fn placeholder(t: &str, at: usize) -> Option<(&str, usize)> {
    let skip_ws = |from: usize| {
        t[from..]
            .char_indices()
            .find(|&(_, c)| !is_js_whitespace(c))
            .map_or(t.len(), |(i, _)| from + i)
    };
    let start = skip_ws(at);
    let bytes = t.as_bytes();
    if !matches!(bytes.get(start), Some(b) if b.is_ascii_alphabetic() || *b == b'_') {
        return None;
    }
    let mut end = start + 1;
    while matches!(bytes.get(end), Some(b) if b.is_ascii_alphanumeric() || *b == b'_') {
        end += 1;
    }
    let close = skip_ws(end);
    t[close..]
        .starts_with("}}")
        .then(|| (&t[start..end], close + 2))
}

/// The inputs a node takes values on, which a data wire replaces its own text in.
pub fn workflow_data_inputs(n: &WorkflowNode) -> Vec<String> {
    let fixed = |names: &[&str]| names.iter().map(|s| s.to_string()).collect();
    match n {
        WorkflowNode::Column(c) => {
            if matches!(c.status, Status::NeedsAttention | Status::Done) {
                vec![]
            } else {
                fixed(&["prompt"])
            }
        }
        WorkflowNode::Agent(_) => fixed(&["prompt"]),
        WorkflowNode::SendToTask(_) => fixed(&["message"]),
        WorkflowNode::OpenPr(_) => fixed(&["title", "body"]),
        WorkflowNode::Compose(c) => template_inputs(&c.template)
            .into_iter()
            .map(str::to_owned)
            .collect(),
        WorkflowNode::Join(j) => (1..=j.count.clamp(1, MAX_JOIN))
            .map(|i| format!("in{i}"))
            .collect(),
        WorkflowNode::Switch(_) => fixed(&["yes", "no"]),
        WorkflowNode::Trigger(_)
        | WorkflowNode::Condition(_)
        | WorkflowNode::Split(_)
        | WorkflowNode::Text(_)
        | WorkflowNode::Task(_)
        | WorkflowNode::ProjectPrompt(_) => vec![],
    }
}

/// The values a node gives other nodes' inputs.
pub fn workflow_data_outputs(n: &WorkflowNode) -> &'static [&'static str] {
    match n {
        WorkflowNode::Agent(_) => &["text", "issues", "verdict"],
        WorkflowNode::OpenPr(_) => &["url"],
        WorkflowNode::Split(_) => &["path"],
        WorkflowNode::Column(_) => &["next"],
        WorkflowNode::Task(_) => &[
            "title",
            "description",
            "key",
            "branch",
            "commit",
            "pr",
            "labels",
        ],
        WorkflowNode::Text(_)
        | WorkflowNode::ProjectPrompt(_)
        | WorkflowNode::Compose(_)
        | WorkflowNode::Join(_)
        | WorkflowNode::Switch(_) => &["text"],
        WorkflowNode::Trigger(_) | WorkflowNode::Condition(_) | WorkflowNode::SendToTask(_) => &[],
    }
}

/// The ports a node ends on, which its flow edges go out of.
pub fn workflow_ports(n: &WorkflowNode) -> &'static [&'static str] {
    match n {
        WorkflowNode::Trigger(_) => &["out"],
        WorkflowNode::Column(_) => &["done"],
        WorkflowNode::Condition(_) => &["yes", "no"],
        WorkflowNode::Agent(a) => match a.output {
            WorkflowOutput::Verdict => &["pass", "issues", "failed"],
            WorkflowOutput::Text => &["done", "failed"],
        },
        WorkflowNode::SendToTask(_) => &["sent", "exhausted"],
        WorkflowNode::OpenPr(_) => &["opened", "exists", "failed"],
        WorkflowNode::Split(s) => &WORKFLOW_PATHS[..s.weights.len().min(WORKFLOW_PATHS.len())],
        WorkflowNode::Text(_)
        | WorkflowNode::Task(_)
        | WorkflowNode::ProjectPrompt(_)
        | WorkflowNode::Compose(_)
        | WorkflowNode::Join(_)
        | WorkflowNode::Switch(_) => &[],
    }
}

/// The data wire into node `id`'s input `input`, if any (the graph's first).
pub fn workflow_wire<'a>(
    edges: &'a [WorkflowEdge],
    id: &str,
    input: &str,
) -> Option<&'a WorkflowEdge> {
    edges
        .iter()
        .find(|e| e.to == id && e.input.as_deref() == Some(input))
}

/// Whether the task's agent works in column node `n`'s column, so that its `done` waits for that work: In progress,
/// Ready for merge (its merge), and any other column with a prompt (or a wire into it).
pub fn workflow_waits(n: &WorkflowNode, edges: &[WorkflowEdge]) -> bool {
    let WorkflowNode::Column(c) = n else {
        return false;
    };
    matches!(c.status, Status::InProgress | Status::ReadyForMerge)
        || !js_trim(&c.prompt).is_empty()
        || workflow_wire(edges, &c.id, "prompt").is_some()
}

/// The column node a run waits at for the task's agent's work there, which it was sent the prompt of: the graph's
/// first column node that the run started at and is running.
pub fn workflow_waiting_at(r: &WorkflowRun) -> Option<&ColumnNode> {
    if r.state != WorkflowRunState::Running {
        return None;
    }
    r.graph.nodes.iter().find_map(|n| match n {
        WorkflowNode::Column(c) => r
            .nodes
            .get(&c.id)
            .filter(|s| {
                s.start == Some(true) && s.state == crate::contracts::WorkflowNodeState::Running
            })
            .map(|_| c),
        _ => None,
    })
}

/// The columns a workflow has nodes for, in the graph's order.
pub fn workflow_columns(g: &WorkflowGraph) -> Vec<Status> {
    g.nodes
        .iter()
        .filter_map(|n| match n {
            WorkflowNode::Column(c) => Some(c.status),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn node(v: Value) -> WorkflowNode {
        let mut v = v;
        let place = json!({ "id": v["kind"].clone(), "x": 0, "y": 0 });
        if let (Value::Object(o), Value::Object(p)) = (&mut v, place) {
            for (k, val) in p {
                o.entry(k).or_insert(val);
            }
        }
        serde_json::from_value(v).expect("a node")
    }

    fn column(status: &str, prompt: &str) -> WorkflowNode {
        node(
            json!({ "kind": "column", "id": format!("c-{status}"), "status": status, "prompt": prompt }),
        )
    }

    /// One node of every kind.
    fn every_kind() -> Vec<WorkflowNode> {
        vec![
            node(json!({ "kind": "trigger", "on": "manual" })),
            column("todo", ""),
            node(json!({ "kind": "condition", "check": "has_pr" })),
            node(
                json!({ "kind": "agent", "name": "Reviewer", "prompt": "Review", "output": "text" }),
            ),
            node(json!({ "kind": "split", "weights": [1, 1] })),
            node(json!({ "kind": "send_to_task", "message": "", "max_rounds": 3 })),
            node(json!({ "kind": "open_pr", "title": "", "body": "" })),
            node(json!({ "kind": "text", "text": "hello" })),
            node(json!({ "kind": "task" })),
            node(json!({ "kind": "project_prompt", "which": "start" })),
            node(json!({ "kind": "compose", "template": "{{a}}" })),
            node(json!({ "kind": "join", "separator": "\n", "count": 2 })),
            node(json!({ "kind": "switch", "check": "label", "value": "plan" })),
        ]
    }

    #[test]
    fn kinds_ids_and_data_nodes() {
        let kinds: Vec<&str> = every_kind().iter().map(WorkflowNode::kind).collect();
        assert_eq!(
            kinds,
            [
                "trigger",
                "column",
                "condition",
                "agent",
                "split",
                "send_to_task",
                "open_pr",
                "text",
                "task",
                "project_prompt",
                "compose",
                "join",
                "switch"
            ]
        );
        for n in every_kind() {
            let v = serde_json::to_value(&n).unwrap();
            assert_eq!(v["kind"], n.kind());
            assert_eq!(v["id"], n.id());
        }
        let data: Vec<&str> = every_kind()
            .iter()
            .filter(|n| is_data_node(n))
            .map(WorkflowNode::kind)
            .collect();
        assert_eq!(
            data,
            [
                "text",
                "task",
                "project_prompt",
                "compose",
                "join",
                "switch"
            ]
        );
    }

    #[test]
    fn template_inputs_are_the_names_without_a_dot_in_order_once() {
        assert_eq!(
            template_inputs("Hi {{ name }}, {{task.title}} {{name}} {{other_1}}{{  _x\t}}"),
            ["name", "other_1", "_x"]
        );
        assert_eq!(template_inputs("{{{a}}}"), ["a"]);
        assert_eq!(
            template_inputs("{{1a}} {{a b}} {{ a } } {a}} {{}}"),
            Vec::<&str>::new()
        );
        assert_eq!(template_inputs("{{{{b}}"), ["b"]);
        // JavaScript's `\s`, not Rust's whitespace: U+00A0, U+3000 and U+FEFF are, U+0085 isn't.
        assert_eq!(
            template_inputs("{{\u{a0}x\u{3000}}} {{\u{feff}y}}"),
            ["x", "y"]
        );
        assert_eq!(template_inputs("{{\u{85}z}}"), Vec::<&str>::new());
        assert_eq!(template_inputs("é{{ü}} {{ä_}}"), Vec::<&str>::new());
    }

    #[test]
    fn data_inputs() {
        let inputs = |n: &WorkflowNode| workflow_data_inputs(n);
        assert_eq!(inputs(&column("in_progress", "")), ["prompt"]);
        assert_eq!(
            inputs(&column("needs_attention", "x")),
            Vec::<String>::new()
        );
        assert_eq!(inputs(&column("done", "x")), Vec::<String>::new());
        let all: Vec<Vec<String>> = every_kind().iter().map(inputs).collect();
        let expected: Vec<Vec<&str>> = vec![
            vec![],
            vec!["prompt"],
            vec![],
            vec!["prompt"],
            vec![],
            vec!["message"],
            vec!["title", "body"],
            vec![],
            vec![],
            vec![],
            vec!["a"],
            vec!["in1", "in2"],
            vec!["yes", "no"],
        ];
        assert_eq!(all, expected);
        let join = |count: i64| {
            inputs(&node(
                json!({ "kind": "join", "separator": "", "count": count }),
            ))
            .len()
        };
        assert_eq!(
            [join(-2), join(0), join(1), join(8), join(20)],
            [1, 1, 1, 8, 8]
        );
        let compose =
            node(json!({ "kind": "compose", "template": "{{b}} {{a}} {{b}} {{task.key}}" }));
        assert_eq!(inputs(&compose), ["b", "a"]);
    }

    #[test]
    fn data_outputs() {
        let all: Vec<&[&str]> = every_kind().iter().map(workflow_data_outputs).collect();
        let expected: Vec<&[&str]> = vec![
            &[],
            &["next"],
            &[],
            &["text", "issues", "verdict"],
            &["path"],
            &[],
            &["url"],
            &["text"],
            &[
                "title",
                "description",
                "key",
                "branch",
                "commit",
                "pr",
                "labels",
            ],
            &["text"],
            &["text"],
            &["text"],
            &["text"],
        ];
        assert_eq!(all, expected);
    }

    #[test]
    fn ports() {
        let all: Vec<&[&str]> = every_kind().iter().map(workflow_ports).collect();
        let expected: Vec<&[&str]> = vec![
            &["out"],
            &["done"],
            &["yes", "no"],
            &["done", "failed"],
            &["a", "b"],
            &["sent", "exhausted"],
            &["opened", "exists", "failed"],
            &[],
            &[],
            &[],
            &[],
            &[],
            &[],
        ];
        assert_eq!(all, expected);
        let verdict =
            node(json!({ "kind": "agent", "name": "R", "prompt": "", "output": "verdict" }));
        assert_eq!(workflow_ports(&verdict), ["pass", "issues", "failed"]);
        let split = |n: usize| {
            workflow_ports(&node(json!({ "kind": "split", "weights": vec![1; n] }))).len()
        };
        assert_eq!([split(0), split(3), split(8), split(12)], [0, 3, 8, 8]);
    }

    fn edge(from: &str, port: &str, to: &str, input: Option<&str>) -> WorkflowEdge {
        WorkflowEdge {
            from: from.into(),
            port: port.into(),
            to: to.into(),
            input: input.map(str::to_owned),
        }
    }

    #[test]
    fn wires_and_waits() {
        let edges = vec![
            edge("text", "text", "c-todo", Some("message")),
            edge("trigger", "out", "c-todo", None),
            edge("text", "text", "c-todo", Some("prompt")),
            edge("compose", "text", "c-todo", Some("prompt")),
        ];
        assert_eq!(workflow_wire(&edges, "c-todo", "prompt"), Some(&edges[2]));
        assert_eq!(workflow_wire(&edges, "c-todo", "title"), None);
        assert_eq!(workflow_wire(&edges, "c-backlog", "prompt"), None);

        assert!(workflow_waits(&column("in_progress", ""), &[]));
        assert!(workflow_waits(&column("ready_for_merge", ""), &[]));
        assert!(!workflow_waits(&column("todo", ""), &[]));
        assert!(!workflow_waits(&column("todo", " \n\t\u{a0}\u{feff}"), &[]));
        assert!(workflow_waits(&column("todo", "\u{85}"), &[]));
        assert!(workflow_waits(&column("in_review", " Review it "), &[]));
        assert!(workflow_waits(&column("todo", ""), &edges));
        assert!(!workflow_waits(&column("todo", ""), &edges[..2]));
        let agent = node(
            json!({ "kind": "agent", "id": "c-todo", "name": "R", "prompt": "x", "output": "text" }),
        );
        assert!(!workflow_waits(&agent, &edges));
    }

    fn run(state: &str, nodes: Value) -> WorkflowRun {
        let graph = json!({
            "nodes": [
                { "kind": "trigger", "on": "manual", "id": "t", "x": 0, "y": 0 },
                { "kind": "column", "status": "todo", "prompt": "", "id": "a", "x": 0, "y": 0 },
                { "kind": "agent", "name": "R", "prompt": "", "output": "text", "id": "r", "x": 0, "y": 0 },
                { "kind": "column", "status": "in_progress", "prompt": "Go", "id": "b", "x": 0, "y": 0 },
                { "kind": "column", "status": "done", "prompt": "", "id": "c", "x": 0, "y": 0 },
            ],
            "edges": [],
        });
        serde_json::from_value(json!({
            "id": "run-1",
            "workflow_id": "w-1",
            "workflow_name": "Flow",
            "task_id": "t-1",
            "source": "status",
            "state": state,
            "head": null,
            "graph": graph,
            "nodes": nodes,
            "rounds": {},
            "detail": null,
            "created_at": "2026-11-30T00:00:00.000Z",
            "updated_at": "2026-11-30T00:00:00.000Z",
            "finished_at": null,
        }))
        .expect("a run")
    }

    #[test]
    fn waiting_at() {
        let nodes = json!({
            "r": { "state": "running", "start": true },
            "a": { "state": "running" },
            "b": { "state": "running", "start": true },
            "c": { "state": "running", "start": true },
        });
        let at = |r: &WorkflowRun| workflow_waiting_at(r).map(|c| c.id.clone());
        assert_eq!(at(&run("running", nodes.clone())), Some("b".into()));
        assert_eq!(at(&run("done", nodes.clone())), None);
        assert_eq!(at(&run("stopped", nodes)), None);
        let done = json!({ "b": { "state": "done", "start": true }, "a": { "state": "running", "start": false } });
        assert_eq!(at(&run("running", done)), None);
        assert_eq!(at(&run("running", json!({}))), None);
    }

    #[test]
    fn columns() {
        let r = run("running", json!({}));
        assert_eq!(
            workflow_columns(&r.graph),
            [Status::Todo, Status::InProgress, Status::Done]
        );
        let empty = WorkflowGraph {
            nodes: vec![],
            edges: vec![],
        };
        assert_eq!(workflow_columns(&empty), []);
    }
}

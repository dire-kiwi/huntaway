//! check.test.ts's cases: a graph as an agent gives it is read (`read_graph`), then checked against the project's agent
//! configs (`check_graph`). Where the TypeScript's refusal is Effect Schema's decoding message, only its `graph: `
//! prefix is checked (this reader's words are its own).

use huntaway_protocol::contracts::{WorkflowGraph, WorkflowNode};
use serde_json::{Value, json};

use super::super::read::read_graph;
use super::check_graph;

fn checked(g: Value, configs: &[&str]) -> Result<WorkflowGraph, String> {
    let read = read_graph(&g).map_err(|e| format!("graph: {e}"))?;
    let configs: Vec<String> = configs.iter().map(|s| s.to_string()).collect();
    check_graph(&read, &configs)
}

fn ok(g: Value) -> WorkflowGraph {
    ok_with(g, &[])
}

fn ok_with(g: Value, configs: &[&str]) -> WorkflowGraph {
    checked(g, configs).unwrap_or_else(|e| panic!("refused: {e}"))
}

fn bad(g: Value, what: &str) {
    match checked(g, &[]) {
        Ok(_) => panic!("not refused: {what}"),
        Err(e) => assert!(e.contains(what), "{e:?} doesn't say {what:?}"),
    }
}

fn v<T: serde::Serialize>(t: &T) -> Value {
    serde_json::to_value(t).unwrap()
}

fn review_graph() -> Value {
    json!({
        "nodes": [
            { "id": "start", "kind": "trigger", "on": "status", "status": "in_review" },
            { "id": "changed", "kind": "condition", "check": "changed" },
            { "id": "review", "kind": "agent", "name": "Reviewer", "output": "verdict", "tab": "Review" },
            { "id": "fix", "kind": "send_to_task", "max_rounds": 1 },
            { "id": "summary", "kind": "agent", "name": "Summary", "output": "text", "tab": "Summary", "prompt": "Summarise {{task.key}}." },
        ],
        "edges": [
            { "from": "start", "port": "out", "to": "changed" },
            { "from": "changed", "port": "yes", "to": "review" },
            { "from": "review", "port": "issues", "to": "fix" },
            { "from": "review", "port": "pass", "to": "summary" },
        ],
    })
}

fn ab_graph(split: Value, paths: usize) -> Value {
    let mut ab = json!({ "id": "ab", "kind": "split" });
    for (k, x) in split.as_object().unwrap() {
        ab[k] = x.clone();
    }
    let mut nodes = vec![json!({ "id": "t", "kind": "trigger", "on": "manual" }), ab];
    let mut edges = vec![json!({ "from": "t", "port": "out", "to": "ab" })];
    for i in 0..paths {
        nodes.push(json!({ "id": format!("s{i}"), "kind": "agent", "name": format!("S{i}") }));
        edges.push(json!({ "from": "ab", "port": &"abcdefgh"[i..i + 1], "to": format!("s{i}") }));
    }
    json!({ "nodes": nodes, "edges": edges })
}

fn manual() -> Value {
    json!({ "id": "a", "kind": "trigger", "on": "manual" })
}

fn graph(o: Value) -> Value {
    let mut a = json!({ "id": "a", "kind": "agent", "name": "A", "output": "text" });
    for (k, x) in o.as_object().unwrap() {
        a[k] = x.clone();
    }
    json!({
        "nodes": [{ "id": "t", "kind": "trigger", "on": "manual" }, a],
        "edges": [{ "from": "t", "port": "out", "to": "a" }],
    })
}

fn in_progress(n: Value) -> Value {
    let mut w = json!({ "id": "work", "kind": "column", "status": "in_progress" });
    for (k, x) in n.as_object().unwrap() {
        w[k] = x.clone();
    }
    json!({
        "nodes": [w, { "id": "c", "kind": "condition", "check": "has_pr" }],
        "edges": [{ "from": "work", "port": "done", "to": "c" }],
    })
}

fn node<'a>(g: &'a WorkflowGraph, id: &str) -> &'a WorkflowNode {
    g.nodes.iter().find(|n| n.id() == id).unwrap()
}

#[test]
fn a_graph_needs_a_start_real_ports_and_no_loops() {
    ok(review_graph());
    bad(json!({ "nodes": [], "edges": [] }), "needs a column node");
    bad(
        json!({ "nodes": [{ "id": "a", "kind": "trigger", "on": "status" }], "edges": [] }),
        "needs its column",
    );
    bad(
        json!({ "nodes": [manual(), { "id": "b", "kind": "trigger", "on": "manual" }], "edges": [] }),
        "one start",
    );
    bad(
        json!({ "nodes": [manual(), { "id": "b", "kind": "set_status", "status": "todo" }], "edges": [{ "from": "a", "port": "yes", "to": "b" }] }),
        "has no port yes",
    );
    bad(
        json!({ "nodes": [manual(), { "id": "b", "kind": "set_status", "status": "todo" }], "edges": [{ "from": "b", "port": "out", "to": "a" }] }),
        "into the start",
    );
    bad(
        json!({
            "nodes": [manual(), { "id": "b", "kind": "agent", "name": "B" }, { "id": "c", "kind": "agent", "name": "C" }],
            "edges": [
                { "from": "a", "port": "out", "to": "b" },
                { "from": "b", "port": "done", "to": "c" },
                { "from": "c", "port": "done", "to": "b" },
            ],
        }),
        "loop through b",
    );
    // Round again through a column is no loop.
    ok(json!({
        "nodes": [
            { "id": "w", "kind": "column", "status": "in_progress" },
            { "id": "r", "kind": "agent", "name": "R", "output": "verdict" },
            { "id": "v", "kind": "column", "status": "in_review" },
        ],
        "edges": [
            { "from": "w", "port": "done", "to": "v" },
            { "from": "v", "port": "done", "to": "r" },
            { "from": "r", "port": "issues", "to": "w" },
        ],
    }));
    bad(
        json!({ "nodes": [manual(), { "id": "b", "kind": "column", "status": "nowhere" }], "edges": [] }),
        "unknown column",
    );
    bad(
        json!({ "nodes": [manual(), { "id": "b", "kind": "column", "status": "done", "prompt": "Hi" }], "edges": [] }),
        "no work in Done",
    );
    bad(
        json!({ "nodes": [manual(), { "id": "b", "kind": "column", "status": "needs_attention", "prompt": "Hi" }], "edges": [] }),
        "waits for the user",
    );
    bad(
        json!({ "nodes": [manual(), { "id": "b", "kind": "column", "status": "done" }], "edges": [{ "from": "a", "port": "out", "to": "b" }] }),
        "into Done",
    );
    bad(
        json!({ "nodes": [
            { "id": "b", "kind": "column", "status": "in_review" },
            { "id": "c", "kind": "set_status", "status": "in_review" },
        ], "edges": [] }),
        "two nodes are the column In review",
    );
    bad(
        json!({ "nodes": [{ "id": "b", "kind": "column", "status": "ready_for_merge", "done_when": "finish" }], "edges": [] }),
        "when the task is merged",
    );
    bad(
        json!({ "nodes": [manual(), { "id": "b", "kind": "agent", "name": " " }], "edges": [] }),
        "needs a name",
    );
    bad(
        json!({ "nodes": [manual(), { "id": "b", "kind": "agent", "name": "R", "claude_config_id": "nope" }], "edges": [] }),
        "agent configs",
    );
    bad(
        json!({ "nodes": [manual(), { "id": "a", "kind": "set_status", "status": "todo" }], "edges": [] }),
        "two nodes",
    );
    // What the reader refuses.
    bad(
        json!({ "nodes": [manual(), { "id": "b", "kind": "teleport" }], "edges": [] }),
        "graph: ",
    );
    bad(
        json!({ "nodes": [manual(), { "id": "b", "kind": "set_status" }], "edges": [] }),
        "graph: ",
    );
    // Blank settings are dropped, and a manual trigger keeps no column.
    let g = ok(json!({
        "nodes": [
            { "id": "a", "kind": "trigger", "on": "manual", "status": "todo" },
            { "id": "b", "kind": "agent", "name": " R ", "model": " ", "skills": ["/tldr", ""], "disabled_mcp_servers": [" docs ", "docs", ""], "label": "Not a value" },
            { "id": "c", "kind": "text", "text": "Hi", "label": " Rules " },
            { "id": "d", "kind": "agent", "name": "S", "disabled_mcp_servers": [" "] },
        ],
        "edges": [],
    }));
    assert_eq!(
        v(&g.nodes[0]),
        json!({ "id": "a", "kind": "trigger", "on": "manual", "x": 0, "y": 0 })
    );
    let WorkflowNode::Agent(b) = &g.nodes[1] else {
        panic!()
    };
    assert_eq!(b.name, "R");
    assert_eq!(b.model, None);
    assert_eq!(b.skills, Some(vec!["tldr".to_owned()]));
    assert_eq!(b.disabled_mcp_servers, Some(vec!["docs".to_owned()]));
    // A value's label is kept, trimmed; a step has its name instead.
    assert_eq!(b.label, None);
    assert_eq!(v(&g.nodes[2])["label"], json!("Rules"));
    assert!(v(&g.nodes[3]).get("disabled_mcp_servers").is_none());
    bad(
        json!({ "nodes": [manual(), { "id": "c", "kind": "text", "text": "", "label": "x".repeat(61) }], "edges": [] }),
        "name is longer than 60",
    );
}

#[test]
fn an_agent_steps_effort_and_model_are_checked() {
    for wrong in [
        json!({ "effort": "extreme" }),
        json!({ "model": "--dangerously-skip-permissions" }),
        json!({ "model": "opus plus" }),
        json!({ "model": "x".repeat(101) }),
    ] {
        assert!(checked(graph(wrong.clone()), &[]).is_err(), "{wrong}");
    }
    let g = ok(graph(
        json!({ "effort": " high ", "model": " claude-opus-5-5[1m] " }),
    ));
    let a = v(node(&g, "a"));
    assert_eq!(
        (a["effort"].clone(), a["model"].clone()),
        (json!("high"), json!("claude-opus-5-5[1m]"))
    );
    let blank = v(node(&ok(graph(json!({ "effort": " ", "model": "" }))), "a"));
    assert!(blank.get("effort").is_none() && blank.get("model").is_none());
    // One of the project's configs is taken.
    ok_with(graph(json!({ "claude_config_id": "c1" })), &["c1"]);
}

#[test]
fn the_new_nodes_are_checked() {
    let g = ok(json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "finished", "status": "in_review" },
            { "id": "pr", "kind": "open_pr", "title": " {{task.key}} ", "draft": true },
            { "id": "a", "kind": "agent", "name": "A", "input_only": true },
        ],
        "edges": [
            { "from": "t", "port": "out", "to": "pr" },
            { "from": "pr", "port": "opened", "to": "a" },
            { "from": "pr", "port": "exists", "to": "a" },
        ],
    }));
    // A start on the agent finishing, from before column nodes, is In progress's node, and its `out` is `done`.
    assert_eq!(
        v(&g.nodes[0]),
        json!({ "id": "t", "kind": "column", "status": "in_progress", "prompt": "", "x": 0, "y": 0 })
    );
    assert_eq!(
        v(&g.edges[0]),
        json!({ "from": "t", "port": "done", "to": "pr" })
    );
    assert_eq!(
        v(&g.nodes[1]),
        json!({ "id": "pr", "kind": "open_pr", "title": "{{task.key}}", "body": "", "draft": true, "x": 0, "y": 0 })
    );
    assert_eq!(v(&g.nodes[2])["input_only"], json!(true));
    let plain = ok(
        json!({ "nodes": [manual(), { "id": "b", "kind": "agent", "name": "A" }], "edges": [] }),
    );
    assert!(v(&plain.nodes[1]).get("input_only").is_none());
    assert!(
        checked(
            json!({ "nodes": [manual(), { "id": "pr", "kind": "open_pr" }], "edges": [{ "from": "pr", "port": "out", "to": "a" }] }),
            &[]
        )
        .is_err()
    );
}

#[test]
fn old_starts_and_moves_are_read_as_column_nodes() {
    let g = read_graph(&json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "status", "status": "in_review" },
            { "id": "m", "kind": "set_status", "status": "needs_attention" },
            { "id": "h", "kind": "trigger", "on": "manual" },
        ],
        "edges": [
            { "from": "t", "port": "out", "to": "m" },
            { "from": "h", "port": "out", "to": "m" },
        ],
    }))
    .unwrap();
    let kinds: Vec<(String, String)> = g
        .nodes
        .iter()
        .map(|n| {
            let x = v(n);
            let second = x
                .get("status")
                .or_else(|| x.get("on"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            (n.kind().to_owned(), second)
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("column".into(), "in_review".into()),
            ("column".into(), "needs_attention".into()),
            ("trigger".into(), "manual".into()),
        ]
    );
    let ports: Vec<&str> = g.edges.iter().map(|e| e.port.as_str()).collect();
    assert_eq!(ports, ["done", "out"]);
}

#[test]
fn data_wires_go_from_a_value_to_an_input_one_each_and_never_round() {
    let nodes = json!([
        { "id": "work", "kind": "column", "status": "in_progress" },
        { "id": "t", "kind": "text", "text": "Use TDD." },
        { "id": "u", "kind": "text", "text": "Be brief." },
        { "id": "c", "kind": "compose", "template": "{{a}} {{b}}" },
        { "id": "d", "kind": "compose", "template": "{{x}}" },
    ]);
    let with = |edges: Value| json!({ "nodes": nodes.clone(), "edges": edges });
    ok(with(json!([
        { "from": "t", "port": "text", "to": "c", "input": "a" },
        { "from": "u", "port": "text", "to": "c", "input": "b" },
        { "from": "c", "port": "text", "to": "work", "input": "prompt" },
    ])));
    bad(
        with(json!([{ "from": "t", "port": "nope", "to": "c", "input": "a" }])),
        "gives no value nope",
    );
    bad(
        with(json!([{ "from": "t", "port": "text", "to": "c", "input": "zz" }])),
        "has no input zz",
    );
    bad(
        with(json!([
            { "from": "t", "port": "text", "to": "c", "input": "a" },
            { "from": "u", "port": "text", "to": "c", "input": "a" },
        ])),
        "two wires",
    );
    bad(
        with(json!([{ "from": "work", "port": "done", "to": "t" }])),
        "gives values, so no run goes into it",
    );
    bad(
        with(json!([{ "from": "t", "port": "done", "to": "work" }])),
        "has no port done",
    );
    bad(
        with(json!([
            { "from": "c", "port": "text", "to": "d", "input": "x" },
            { "from": "d", "port": "text", "to": "c", "input": "a" },
        ])),
        "values go round in a loop",
    );
    // A step's value back into a step before it is no loop.
    ok(json!({
        "nodes": [
            { "id": "work", "kind": "column", "status": "in_progress" },
            { "id": "r", "kind": "agent", "name": "R", "output": "verdict" },
        ],
        "edges": [
            { "from": "work", "port": "done", "to": "r" },
            { "from": "r", "port": "issues", "to": "work", "input": "prompt" },
        ],
    }));
}

#[test]
fn an_in_progress_nodes_max_rounds_is_checked() {
    let five = ok(in_progress(json!({ "max_rounds": 5 })));
    assert_eq!(v(&five.nodes[0])["max_rounds"], json!(5));
    bad(in_progress(json!({ "max_rounds": 0 })), "1 to 20 times");
    bad(in_progress(json!({ "max_rounds": 21 })), "1 to 20 times");
    let review = ok(
        json!({ "nodes": [{ "id": "r", "kind": "column", "status": "in_review", "max_rounds": 5 }], "edges": [] }),
    );
    assert!(v(&review.nodes[0]).get("max_rounds").is_none());
}

#[test]
fn an_ab_tests_paths_and_weights_are_checked() {
    let g = ok(json!({ "nodes": [manual(), { "id": "ab", "kind": "split" }], "edges": [] }));
    assert_eq!(
        v(&g.nodes[1]),
        json!({ "id": "ab", "kind": "split", "weights": [50, 50], "x": 0, "y": 0 })
    );
    ok(ab_graph(
        json!({ "weights": [1, 0, 3], "each_run": true }),
        3,
    ));
    let wrong = |split: Value, what: &str, paths: usize| bad(ab_graph(split, paths), what);
    wrong(json!({ "weights": [1] }), "2 to 8 paths", 1);
    wrong(
        json!({ "weights": [1, 1, 1, 1, 1, 1, 1, 1, 1] }),
        "2 to 8 paths",
        8,
    );
    wrong(
        json!({ "weights": [1, -1] }),
        "weights must be 0 to 1000",
        2,
    );
    wrong(
        json!({ "weights": [1, 1001] }),
        "weights must be 0 to 1000",
        2,
    );
    wrong(json!({ "weights": [0, 0] }), "a weight above 0", 2);
    wrong(json!({ "weights": [1, "2"] }), "graph: ", 2);
    // A path it doesn't have.
    wrong(json!({ "weights": [1, 1] }), "has no port c", 3);
}

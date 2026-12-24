//! Graphs as agents give them: with what may be left out filled in, and the kinds there were before column nodes.

use std::collections::HashSet;

use serde_json::{Map, Value, json};

use crate::contract::types::{Status, WorkflowEdge, WorkflowGraph, WorkflowNode};

/// What a node has when it says nothing of it.
fn defaults(kind: &str) -> Value {
    match kind {
        "column" => json!({"prompt": ""}),
        "agent" => json!({"prompt": "", "output": "text"}),
        "split" => json!({"weights": [50, 50]}),
        "send_to_task" => json!({"message": "", "max_rounds": 2}),
        "open_pr" => json!({"title": "", "body": ""}),
        "text" => json!({"text": ""}),
        "project_prompt" => json!({"which": "start"}),
        "compose" => json!({"template": ""}),
        "join" => json!({"separator": "\n\n", "count": 2}),
        _ => json!({}),
    }
}
/// What says the same as leaving it out.
fn says_nothing(name: &str, v: &Value) -> bool {
    match name {
        "join" => v == "any",
        "done_when" => v == "run_end",
        "skills" | "disabled_mcp_servers" => v == &json!([]),
        "input_only" | "keep_conversation" | "each_run" | "draft" => v == &json!(false),
        _ => v.is_null(),
    }
}

/// The node, and whether it was read as a column.
fn node(given: &Value) -> Result<(WorkflowNode, bool), String> {
    let mut n: Map<String, Value> = given.as_object().ok_or("a node is an object")?.clone();
    n.retain(|name, v| !v.is_null() && !says_nothing(name, v));
    let word = |n: &Map<String, Value>, name: &str| n.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
    let (kind, on) = (word(&n, "kind"), word(&n, "on"));
    let as_column = match (kind.as_str(), on.as_str()) {
        ("trigger", "finished") => Some("in_progress".to_owned()),
        ("trigger", "status") if !n.contains_key("status") => return Err("a start on a column needs its column (`status`)".into()),
        ("trigger", "status") | ("set_status", _) => Some(word(&n, "status")),
        ("trigger", "manual") => None,
        ("trigger", _) => return Err("a start is `on` manual, status or finished".into()),
        _ => None,
    };
    if let Some(status) = &as_column {
        n.retain(|name, _| ["id", "x", "y", "join", "label"].contains(&name.as_str()));
        n.insert("kind".into(), json!("column"));
        n.insert("status".into(), json!(status));
    }
    let kind = word(&n, "kind");
    let status = word(&n, "status");
    if kind == "column" && Status::read(&status).is_none() {
        return Err(format!("unknown column `{status}`"));
    }
    for (name, value) in [("x", json!(0)), ("y", json!(0))]
        .into_iter()
        .chain(defaults(&kind).as_object().cloned().unwrap_or_default().iter().map(|(k, v)| (k.as_str(), v.clone())))
    {
        n.entry(name.to_owned()).or_insert(value);
    }
    let of = n.get("id").and_then(Value::as_str).map(|id| format!("node {id}: ")).unwrap_or_default();
    let read: WorkflowNode = serde_json::from_value(Value::Object(n)).map_err(|e| format!("{of}{e}"))?;
    match read {
        WorkflowNode::Column { max_rounds: Some(..0), .. } | WorkflowNode::SendToTask { max_rounds: ..0, .. } => Err(format!("{of}max_rounds is 0 or more")),
        read => Ok((read, as_column.is_some())),
    }
}

pub fn read_graph(v: &Value) -> Result<WorkflowGraph, String> {
    let list = |name: &str| v[name].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut nodes = vec![];
    let mut columns: HashSet<String> = HashSet::new();
    for given in list("nodes") {
        let (n, as_column) = node(given)?;
        if as_column {
            columns.insert(n.id().to_owned());
        }
        nodes.push(n);
    }
    let edge = |given: &Value| {
        let text = |name: &str| given[name].as_str().map(str::to_owned);
        let end = |name: &str| text(name).ok_or_else(|| format!("an edge needs `{name}`, a node's id"));
        let (from, to, input) = (end("from")?, end("to")?, text("input"));
        let port = text("port").unwrap_or_else(|| "out".into());
        // What went out of a start goes out of the column's work now.
        let port = if input.is_none() && port == "out" && columns.contains(&from) { "done".into() } else { port };
        Ok(WorkflowEdge { from, port, to, input })
    };
    let edges = list("edges").iter().map(edge).collect::<Result<_, String>>()?;
    Ok(WorkflowGraph { nodes, edges })
}

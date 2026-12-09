//! Reading a graph an agent gives (`create_workflow`, `update_workflow`; apps/server/src/workflows/read.ts): a kind's
//! fields defaulted as the old reader did, null read as not given, and the kinds from before column nodes read as
//! column nodes (`trigger` on `status` or `finished`, `set_status`), with their `out` edges as `done`. What it gives is
//! checked by `check`.
//!
//! Where a value is of the wrong type the TypeScript says what Effect's schema decoder says; here the words are this
//! reader's own (`<field>: expected <type>`), as the board tools' other decoding failures are.

use std::collections::HashSet;

use huntaway_protocol::contracts::{Status, WorkflowEdge, WorkflowGraph, WorkflowNode};
use serde_json::{Map, Value, json};

type Obj = Map<String, Value>;

fn given<'a>(o: &'a Obj, k: &str) -> Option<&'a Value> {
    o.get(k).filter(|v| !v.is_null())
}

fn string(o: &Obj, k: &str, default: Option<&str>) -> Result<Value, String> {
    match o.get(k) {
        None => default
            .map(|d| json!(d))
            .ok_or_else(|| format!("{k}: is missing")),
        Some(Value::String(s)) => Ok(json!(s)),
        Some(_) => Err(format!("{k}: expected a string")),
    }
}

fn number(o: &Obj, k: &str, default: f64) -> Result<Value, String> {
    match o.get(k) {
        None => Ok(json!(default)),
        Some(Value::Number(n)) => Ok(Value::Number(n.clone())),
        Some(_) => Err(format!("{k}: expected a number")),
    }
}

fn int(o: &Obj, k: &str, default: i64) -> Result<Value, String> {
    match o.get(k) {
        None => Ok(json!(default)),
        Some(Value::Number(n)) if n.as_i64().is_some_and(|i| i >= 0) => Ok(json!(n.as_i64())),
        Some(Value::Number(n)) if n.as_f64().is_some_and(|f| f.fract() == 0.0 && f >= 0.0) => {
            Ok(json!(n.as_f64().unwrap_or(0.0) as i64))
        }
        Some(_) => Err(format!("{k}: expected an integer of 0 or more")),
    }
}

/// An optional field that's of `kind` when given (null as not given).
fn opt(o: &Obj, k: &str, ok: fn(&Value) -> bool, what: &str) -> Result<Option<Value>, String> {
    match given(o, k) {
        None => Ok(None),
        Some(v) if ok(v) => Ok(Some(v.clone())),
        Some(_) => Err(format!("{k}: expected {what}")),
    }
}

fn literal(o: &Obj, k: &str, of: &[&str], default: Option<&str>) -> Result<Value, String> {
    match o.get(k) {
        None if default.is_some() => Ok(json!(default)),
        Some(Value::String(s)) if of.contains(&s.as_str()) => Ok(json!(s)),
        _ => Err(format!(
            "{k}: expected one of {}",
            of.iter()
                .map(|x| format!("\"{x}\""))
                .collect::<Vec<_>>()
                .join(" | ")
        )),
    }
}

fn is_str(v: &Value) -> bool {
    v.is_string()
}
fn is_bool(v: &Value) -> bool {
    v.is_boolean()
}
fn is_strs(v: &Value) -> bool {
    v.as_array().is_some_and(|a| a.iter().all(Value::is_string))
}

const CHECKS: &[&str] = &["changed", "has_commits", "has_pr", "task_type", "label"];

/// One node, as the board keeps it. The error says why it can't be read.
fn node(raw: &Value) -> Result<(WorkflowNode, bool), String> {
    let Some(o) = raw.as_object() else {
        return Err("a node must be an object".into());
    };
    let kind = match o.get("kind") {
        Some(Value::String(k)) => k.clone(),
        _ => return Err("kind: is missing".into()),
    };
    let mut out = Obj::new();
    let id = string(o, "id", None)?;
    let x = number(o, "x", 0.0)?;
    let y = number(o, "y", 0.0)?;
    let join = match given(o, "join") {
        None => None,
        Some(Value::String(j)) if j == "any" || j == "all" => Some(j.clone()),
        Some(_) => return Err("join: expected \"any\" | \"all\"".into()),
    };
    let label = opt(o, "label", is_str, "a string")?;
    let place = |out: &mut Obj| {
        out.insert("id".into(), id.clone());
        out.insert("x".into(), x.clone());
        out.insert("y".into(), y.clone());
        if join.as_deref() == Some("all") {
            out.insert("join".into(), json!("all"));
        }
        if let Some(l) = &label {
            out.insert("label".into(), l.clone());
        }
    };
    let column = |status: &str| -> Result<Obj, String> {
        if Status::parse(status).is_none() {
            return Err(format!("unknown column `{status}`"));
        }
        let mut c = Obj::new();
        c.insert("kind".into(), json!("column"));
        c.insert("status".into(), json!(status));
        c.insert("prompt".into(), json!(""));
        Ok(c)
    };
    let mut as_column = false;
    match kind.as_str() {
        "trigger" => {
            let on = literal(o, "on", &["manual", "status", "finished"], None)?;
            match on.as_str() {
                Some("manual") => {
                    out.insert("kind".into(), json!("trigger"));
                    out.insert("on".into(), json!("manual"));
                }
                Some("finished") => {
                    out = column("in_progress")?;
                    as_column = true;
                }
                _ => {
                    let status = opt(o, "status", is_str, "a string")?;
                    let Some(Value::String(s)) = status else {
                        return Err("a start on a column needs its column (`status`)".into());
                    };
                    out = column(&s)?;
                    as_column = true;
                }
            }
        }
        "set_status" => {
            let Value::String(s) = string(o, "status", None)? else {
                unreachable!()
            };
            out = column(&s)?;
            as_column = true;
        }
        "column" => {
            let Value::String(s) = string(o, "status", None)? else {
                unreachable!()
            };
            if Status::parse(&s).is_none() {
                return Err(format!("unknown column `{s}`"));
            }
            out.insert("kind".into(), json!("column"));
            out.insert("status".into(), json!(s));
            out.insert("prompt".into(), string(o, "prompt", Some(""))?);
            match given(o, "done_when") {
                None => {}
                Some(Value::String(d)) if d == "finish" => {
                    out.insert("done_when".into(), json!("finish"));
                }
                Some(Value::String(d)) if d == "run_end" => {}
                Some(_) => return Err("done_when: expected \"run_end\" | \"finish\"".into()),
            }
            if given(o, "max_rounds").is_some() {
                out.insert("max_rounds".into(), int(o, "max_rounds", 0)?);
            }
        }
        "condition" | "switch" => {
            out.insert("kind".into(), json!(kind));
            out.insert("check".into(), literal(o, "check", CHECKS, None)?);
            if let Some(v) = opt(o, "value", is_str, "a string")? {
                out.insert("value".into(), v);
            }
        }
        "agent" => {
            out.insert("kind".into(), json!("agent"));
            out.insert("name".into(), string(o, "name", None)?);
            out.insert("prompt".into(), string(o, "prompt", Some(""))?);
            out.insert(
                "output".into(),
                literal(o, "output", &["text", "verdict"], Some("text"))?,
            );
            for k in ["claude_config_id", "model", "effort"] {
                if let Some(v) = opt(o, k, is_str, "a string")? {
                    out.insert(k.into(), v);
                }
            }
            for k in ["skills", "disabled_mcp_servers"] {
                if let Some(v) = opt(o, k, is_strs, "an array of strings")?
                    && v.as_array().is_some_and(|a| !a.is_empty())
                {
                    out.insert(k.into(), v);
                }
            }
            if let Some(v) = opt(o, "tab", is_str, "a string")? {
                out.insert("tab".into(), v);
            }
            for k in ["input_only", "keep_conversation"] {
                if opt(o, k, is_bool, "a boolean")? == Some(json!(true)) {
                    out.insert(k.into(), json!(true));
                }
            }
        }
        "split" => {
            out.insert("kind".into(), json!("split"));
            let weights = match o.get("weights") {
                None => json!([50, 50]),
                Some(Value::Array(a)) if a.iter().all(Value::is_number) => json!(a),
                Some(_) => return Err("weights: expected an array of numbers".into()),
            };
            out.insert("weights".into(), weights);
            if opt(o, "each_run", is_bool, "a boolean")? == Some(json!(true)) {
                out.insert("each_run".into(), json!(true));
            }
        }
        "send_to_task" => {
            out.insert("kind".into(), json!("send_to_task"));
            out.insert("message".into(), string(o, "message", Some(""))?);
            out.insert("max_rounds".into(), int(o, "max_rounds", 2)?);
        }
        "open_pr" => {
            out.insert("kind".into(), json!("open_pr"));
            out.insert("title".into(), string(o, "title", Some(""))?);
            out.insert("body".into(), string(o, "body", Some(""))?);
            if opt(o, "draft", is_bool, "a boolean")? == Some(json!(true)) {
                out.insert("draft".into(), json!(true));
            }
        }
        "text" => {
            out.insert("kind".into(), json!("text"));
            out.insert("text".into(), string(o, "text", Some(""))?);
        }
        "task" => {
            out.insert("kind".into(), json!("task"));
        }
        "project_prompt" => {
            out.insert("kind".into(), json!("project_prompt"));
            out.insert(
                "which".into(),
                literal(o, "which", &["start", "review", "merge"], Some("start"))?,
            );
        }
        "compose" => {
            out.insert("kind".into(), json!("compose"));
            out.insert("template".into(), string(o, "template", Some(""))?);
        }
        "join" => {
            out.insert("kind".into(), json!("join"));
            out.insert("separator".into(), string(o, "separator", Some("\n\n"))?);
            out.insert("count".into(), int(o, "count", 2)?);
        }
        _ => return Err("a node of no kind a workflow has".into()),
    }
    place(&mut out);
    let n: WorkflowNode = serde_json::from_value(Value::Object(out)).map_err(|e| e.to_string())?;
    Ok((n, as_column))
}

/// A graph given as JSON, read as the board keeps it; the error says why it can't be read.
pub fn read_graph(v: &Value) -> Result<WorkflowGraph, String> {
    let Some(g) = v.as_object() else {
        return Err("expected an object with nodes and edges".into());
    };
    let raw_nodes = match g.get("nodes") {
        None => vec![],
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return Err("nodes: expected an array".into()),
    };
    let raw_edges = match g.get("edges") {
        None => vec![],
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return Err("edges: expected an array".into()),
    };
    let mut edges_in = vec![];
    for e in &raw_edges {
        let Some(o) = e.as_object() else {
            return Err("an edge must be an object".into());
        };
        let from = string(o, "from", None)?;
        let port = string(o, "port", Some("out"))?;
        let to = string(o, "to", None)?;
        let input = opt(o, "input", is_str, "a string")?;
        edges_in.push((from, port, to, input));
    }
    let mut nodes = vec![];
    let mut read_as_column: HashSet<String> = HashSet::new();
    for raw in &raw_nodes {
        let (n, as_column) = node(raw)?;
        if as_column {
            read_as_column.insert(n.id().to_owned());
        }
        nodes.push(n);
    }
    let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
    let edges = edges_in
        .into_iter()
        .map(|(from, port, to, input)| {
            let (from, port, to) = (text(&from), text(&port), text(&to));
            match input {
                Some(i) => WorkflowEdge {
                    from,
                    port,
                    to,
                    input: Some(text(&i)),
                },
                None => WorkflowEdge {
                    port: if port == "out" && read_as_column.contains(&from) {
                        "done".into()
                    } else {
                        port
                    },
                    from,
                    to,
                    input: None,
                },
            }
        })
        .collect();
    Ok(WorkflowGraph { nodes, edges })
}

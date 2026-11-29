//! Rows as their wire types: a task (`TaskRepo.toTask`), a project, a pen. The same conversions as
//! huntaway-server's `board.rs` (the reads), here for the writes, which give back what they wrote as the wire has it.
//! When the reads move here (R1.4) they share these.
//!
//! A row serializes as its columns by name, which are the wire type's field names: what the wire adds (a task's `key`,
//! `queued_message` and `steering`) or reads otherwise (a null list column as `[]`) is changed in that JSON, and the
//! wire type is decoded from it.

use std::collections::HashMap;

use huntaway_protocol::contracts::{Pen, Project, Task};
use huntaway_store::rows::json::Status;
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::task::{QueueRow, SteerRow, TaskRow};
use huntaway_store::rows::{pen, project, task};
use rusqlite::Connection;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::Fail;

/// A row's columns as JSON, by name.
pub fn columns(row: &impl Serialize) -> Result<Map<String, Value>, Fail> {
    match serde_json::to_value(row) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(Fail::Defect("a row that isn't an object".into())),
        Err(e) => Err(Fail::Defect(format!("a row that doesn't encode: {e}"))),
    }
}

/// The wire type `T` from its fields' JSON.
pub fn decode<T: DeserializeOwned>(what: &str, fields: Map<String, Value>) -> Result<T, Fail> {
    serde_json::from_value(Value::Object(fields))
        .map_err(|e| Fail::Defect(format!("{what} doesn't fit the contract: {e}")))
}

/// A row as wire type `T`, field for column.
pub fn wire<T: DeserializeOwned>(what: &str, row: &impl Serialize) -> Result<T, Fail> {
    decode(what, columns(row)?)
}

/// A null list column reads as an empty list (`JsonColumn(…, [])`).
fn empty_lists(fields: &mut Map<String, Value>, names: &[&str]) {
    for name in names {
        if let Some(v) = fields.get_mut(*name)
            && v.is_null()
        {
            *v = json!([]);
        }
    }
}

/// Whether a message counts as another agent's rather than the user's (`fromAgent`).
fn from_agent(source: &str, text: &str) -> bool {
    source == "agent" || source == "routine" || (source == "automation" && !text.trim().is_empty())
}

fn steer(s: &SteerRow) -> Value {
    let source = s.source.as_str();
    let mut fields = Map::new();
    fields.insert("id".into(), json!(s.id));
    fields.insert("text".into(), json!(s.text));
    fields.insert("from_agent".into(), json!(from_agent(source, &s.text)));
    fields.insert("run_id".into(), json!(s.run_id));
    fields.insert("written".into(), json!(s.written));
    if let Some(run) = &s.automation_run_id {
        fields.insert("routine_runs".into(), json!([run]));
    }
    if source == "routine" || source == "automation" {
        fields.insert("routine".into(), json!(true));
    }
    Value::Object(fields)
}

/// The wire `Task` of a row (`toTask`).
pub fn wire_task(
    row: &TaskRow,
    project_key: Option<&str>,
    queue: &[QueueRow],
    steers: &[SteerRow],
) -> Result<Task, Fail> {
    let mut fields = columns(row)?;
    empty_lists(
        &mut fields,
        &["external_links", "todos", "tracked", "servers"],
    );
    fields.insert("key".into(), json!(task::key(row, project_key)));
    fields.insert("queued_message".into(), json!(task::queued_message(queue)));
    fields.insert(
        "steering".into(),
        Value::Array(steers.iter().map(steer).collect()),
    );
    decode("task", fields)
}

/// Rows as wire tasks, with their projects' keys, queues and steers.
pub fn tasks(c: &Connection, rows: Vec<TaskRow>) -> Result<Vec<Task>, Fail> {
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let keys = project::keys(c)?;
    let (queues, steers) = if rows.len() <= 4 {
        let mut queues = HashMap::new();
        let mut steers = HashMap::new();
        for r in &rows {
            queues.insert(r.id.clone(), task::queued(c, &r.id)?);
            steers.insert(r.id.clone(), task::steers(c, &r.id)?);
        }
        (queues, steers)
    } else {
        (task::all_queued(c)?, task::all_steers(c)?)
    };
    rows.iter()
        .map(|t| {
            let key = t
                .project_id
                .as_ref()
                .and_then(|p| keys.get(p))
                .map(String::as_str);
            wire_task(
                t,
                key,
                queues.get(&t.id).map(Vec::as_slice).unwrap_or(&[]),
                steers.get(&t.id).map(Vec::as_slice).unwrap_or(&[]),
            )
        })
        .collect()
}

/// One row as its wire task.
pub fn one_task(c: &Connection, row: TaskRow) -> Result<Task, Fail> {
    Ok(tasks(c, vec![row])?.remove(0))
}

/// `status_scripts`: a script per status; a stored value that isn't one reads as `{}`, and keys that aren't statuses
/// are dropped.
fn status_scripts(stored: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for (k, v) in stored {
        if Status::parse(k).is_none() {
            continue;
        }
        if !v.is_string() {
            return Map::new();
        }
        out.insert(k.clone(), v.clone());
    }
    out
}

/// The wire `Project` of a row.
pub fn wire_project(row: &ProjectRow) -> Result<Project, Fail> {
    let mut fields = columns(row)?;
    empty_lists(&mut fields, &["reviewers", "summarizers"]);
    fields.insert(
        "status_scripts".into(),
        Value::Object(status_scripts(&row.status_scripts)),
    );
    decode("project", fields)
}

/// A profile's projects, archived ones too, by name whatever its case (`ProjectRepo.list`).
pub fn projects_of(c: &Connection, profile_id: &str) -> Result<Vec<Project>, Fail> {
    project::list(c, profile_id)?
        .iter()
        .map(wire_project)
        .collect()
}

/// The wire `Pen` of a row.
pub fn wire_pen(row: &pen::PenRow) -> Result<Pen, Fail> {
    wire("pen", row)
}

/// A profile's pens as the wire has them (`PenRepo.list`).
pub fn pens_of(c: &Connection, profile_id: &str) -> Result<Vec<Pen>, Fail> {
    pen::of_profile(c, profile_id)?
        .iter()
        .map(wire_pen)
        .collect()
}

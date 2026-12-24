//! What was asked, and what came of it.

use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};

use super::prompts::{TOOL, shown_kind};
use crate::contract::types::ActionOutcome;
use crate::error::Res;
use crate::platform::row::{Cols, Rows};

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Row {
    pub id: String,
    pub task_id: String,
    pub write_no: i64,
    pub tool_name: String,
    pub input: String,
    /// `pending`, `allowed`, `denied`, `expired` or `skipped`.
    pub status: ActionOutcome,
    /// `tool`, or what of the board's own: `project`, `delete_task`, `automation`.
    pub kind: String,
    pub call_id: Option<String>,
    pub note: Option<String>,
    pub expires_at: Option<String>,
    /// The rule that asked.
    pub rule: Option<String>,
    pub created_at: String,
    pub run_id: Option<String>,
    /// The request of the agent's CLI that waits for the answer, and whether it has it.
    pub control_id: Option<String>,
    pub answered: bool,
}

const COLUMNS: &str = "id, task_id, write_no, tool_name, input, status, kind, call_id, note, expires_at, rule, created_at, run_id, control_id, answered";
const PENDING: &str = "status = 'pending'";
const BY_AGE: &str = "ORDER BY created_at, rowid";

/// Which of the open ones are over.
#[derive(Clone, Copy, Debug)]
pub enum Scope<'a> {
    Task(&'a str),
    Run(&'a str),
    Call(&'a str),
    Project(&'a str),
    DeletionsOf(&'a str),
    Automation(&'a str),
    Workflow(&'a str),
}
impl Scope<'_> {
    fn holds(&self) -> (&'static str, &str) {
        match self {
            Self::Task(id) => ("task_id = ?", id),
            Self::Run(id) => ("run_id = ?", id),
            Self::Call(id) => ("call_id = ?", id),
            Self::Project(id) => ("kind IN ('project','delete_task','automation') AND json_extract(input, '$.project.id') = ?", id),
            Self::DeletionsOf(id) => ("kind = 'delete_task' AND json_extract(input, '$.delete.id') = ?", id),
            Self::Automation(id) => ("kind = 'automation' AND json_extract(input, '$.automation.id') = ?", id),
            Self::Workflow(id) => ("kind = 'automation' AND json_extract(input, '$.workflow.id') = ?", id),
        }
    }
}

fn select(c: &Connection, holds: &str, with: impl rusqlite::Params) -> Res<Vec<Row>> {
    c.rows(&format!("SELECT {COLUMNS} FROM permission_requests WHERE {holds} {BY_AGE}"), with)
}

impl Row {
    pub fn is_tool(&self) -> bool {
        self.kind == TOOL
    }
    pub fn input(&self) -> Value {
        serde_json::from_str(&self.input).unwrap_or_else(|_| json!(self.input))
    }

    /// What its request in the thread has of it.
    pub fn metadata(&self, request_type: &str, input: &Value) -> Value {
        let mut out = json!({"tool_name": self.tool_name, "request_id": self.id, "status": self.status, "message_id": self.write_no});
        if request_type != "permission" {
            out["input"] = input.clone();
        }
        if !self.is_tool() {
            out["kind"] = json!(shown_kind(&self.kind, input));
        }
        if let Some(at) = &self.expires_at {
            out["expires_at"] = json!(at);
        }
        if let Some(rule) = &self.rule {
            out["rule"] = json!({"tool": rule, "decision": "ask"});
        }
        if let Some(note) = &self.note {
            out["note"] = json!(note);
        }
        out
    }

    /// One of the board's own, as its list of approvals has it.
    pub fn approval(&self) -> Option<Value> {
        let input = self.input();
        (!self.is_tool()).then(|| {
            json!({
                "request_id": self.id, "status": self.status, "note": self.note, "task_id": self.task_id, "created_at": self.created_at,
                "kind": shown_kind(&self.kind, &input), "tool_name": self.tool_name, "input": input,
            })
        })
    }
}

pub fn get(c: &Connection, id: &str) -> Res<Option<Row>> {
    Ok(select(c, "id = ?", [id])?.pop())
}
pub fn by_call(c: &Connection, call: &str, tool: &str) -> Res<Option<Row>> {
    Ok(select(c, "call_id = ? AND tool_name = ?", [call, tool])?.pop())
}
/// The board's own approval that a call asked for.
pub fn asked(c: &Connection, call: &str) -> Res<Option<Row>> {
    Ok(select(c, "call_id = ? AND kind IN ('project','delete_task','automation')", [call])?.pop())
}
pub fn insert(c: &Connection, r: &Row) -> Res<()> {
    let cols = Cols::new()
        .set("id", &r.id)
        .set("task_id", &r.task_id)
        .set("write_no", r.write_no)
        .set("tool_name", &r.tool_name)
        .set("input", &r.input)
        .set("status", "pending")
        .set("kind", &r.kind)
        .set("call_id", &r.call_id)
        .set("expires_at", &r.expires_at)
        .set("rule", &r.rule)
        .set("created_at", &r.created_at)
        .set("run_id", &r.run_id)
        .set("control_id", &r.control_id);
    c.insert("permission_requests", &cols)
}
/// Answers false when it wasn't `from` any more.
pub fn settle(c: &Connection, id: &str, from: ActionOutcome, to: ActionOutcome, note: Option<&str>, input: &str) -> Res<bool> {
    let sql = "UPDATE permission_requests SET status = ?, note = ?, input = ? WHERE id = ? AND status = ?";
    Ok(c.run(sql, params![to.as_str(), note, input, id, from.as_str()])? > 0)
}
pub fn mark_answered(c: &Connection, id: &str) -> Res<()> {
    c.run("UPDATE permission_requests SET answered = 1 WHERE id = ?", [id]).map(drop)
}
pub fn pending(c: &Connection, task: Option<&str>, profile: Option<&str>) -> Res<Vec<Row>> {
    let holds = format!("{PENDING} AND (?1 IS NULL OR task_id = ?1) AND (?2 IS NULL OR task_id IN (SELECT id FROM tasks WHERE profile_id = ?2))");
    select(c, &holds, [task, profile])
}
pub fn any_pending(c: &Connection, task: &str) -> Res<bool> {
    Ok(c.count("SELECT EXISTS(SELECT 1 FROM permission_requests WHERE task_id = ? AND status = 'pending')", [task])? != 0)
}
pub fn pending_in(c: &Connection, scope: Scope<'_>) -> Res<Vec<Row>> {
    let (holds, id) = scope.holds();
    select(c, &format!("{PENDING} AND {holds}"), [id])
}
pub fn due(c: &Connection, at: &str) -> Res<Vec<Row>> {
    select(c, &format!("{PENDING} AND expires_at IS NOT NULL AND expires_at <= ?"), [at])
}
/// The open ones whose run is over.
pub fn orphans(c: &Connection) -> Res<Vec<Row>> {
    let over = "(run_id IS NULL OR NOT EXISTS (SELECT 1 FROM runs r WHERE r.id = run_id AND r.status != 'exited'))";
    select(c, &format!("{PENDING} AND {over}"), [])
}
/// The ones a run's agent waits for the answer of.
pub fn unanswered(c: &Connection, run: &str) -> Res<Vec<Row>> {
    select(c, "run_id = ? AND control_id IS NOT NULL AND answered = 0", [run])
}
pub fn approvals(c: &Connection) -> Res<Vec<Row>> {
    select(c, &format!("kind != 'tool' AND {PENDING}"), [])
}

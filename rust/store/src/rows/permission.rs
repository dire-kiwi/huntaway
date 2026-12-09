//! `permission_requests` (apps/server/src/permissions/PermissionRepo.ts; docs/plan/inventory/03-mcp.md 3): what an
//! agent's run, or the board itself, asks the user to allow. A prompt's durable record and its one source of truth (the
//! thread's request is written from it). The board's own requests (kind other than `tool`: a project change, a
//! deletion, an automation or workflow) are its approvals. Statements only; nothing here waits.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::Result;
use crate::rows::text_enum;

text_enum! {
    /// `skipped`: the user sent the thread a message instead of answering, so it was denied.
    PromptStatus {
        Pending = "pending",
        Allowed = "allowed",
        Denied = "denied",
        Expired = "expired",
        Skipped = "skipped",
    }
}

/// A prompt as stored. `input` is JSON text (or, for a row an old board wrote, text that isn't).
#[derive(Debug, Clone, PartialEq)]
pub struct PromptRow {
    pub id: String,
    pub task_id: String,
    /// The thread write its request was opened with.
    pub write_no: i64,
    pub tool_name: String,
    pub input: String,
    pub status: PromptStatus,
    /// `tool`, or one of the board's own approvals (`project`, `delete_task`, `automation`).
    pub kind: String,
    /// The call that raised it: an MCP call's id, or `stdio:<run>:<request>` for a `can_use_tool`.
    pub call_id: Option<String>,
    pub note: Option<String>,
    pub expires_at: Option<String>,
    /// The approval rule that asked it.
    pub rule: Option<String>,
    pub created_at: String,
    pub run_id: Option<String>,
    /// The control request it answers on the run's input.
    pub control_id: Option<String>,
    /// Its answer is on the run's input.
    pub answered: bool,
}

const COLUMNS: &str = "id, task_id, write_no, tool_name, input, status, kind, call_id, note, expires_at, rule, created_at, run_id, control_id, answered";

impl PromptRow {
    fn from_row(row: &Row) -> rusqlite::Result<PromptRow> {
        Ok(PromptRow {
            id: row.get("id")?,
            task_id: row.get("task_id")?,
            write_no: row.get("write_no")?,
            tool_name: row.get("tool_name")?,
            input: row.get("input")?,
            status: row.get("status")?,
            kind: row.get("kind")?,
            call_id: row.get("call_id")?,
            note: row.get("note")?,
            expires_at: row.get("expires_at")?,
            rule: row.get("rule")?,
            created_at: row.get("created_at")?,
            run_id: row.get("run_id")?,
            control_id: row.get("control_id")?,
            answered: row.get::<_, i64>("answered")? != 0,
        })
    }
}

/// Which pending prompts to expire (`ExpireScope`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpireScope {
    /// A thread's: its run ended (and no later one started), or it is being deleted.
    Task(String),
    /// A run's (a later run's on its thread stay).
    Run(String),
    /// The one call that raised it, which its agent no longer wants answered.
    Call(String),
    /// Approvals of changes to a project being deleted (and of deleting its tasks, and of its automations).
    Project(String),
    /// Requests to delete a task that is being deleted anyway.
    DeletionsOf(String),
    /// Requests to change or delete an automation or a workflow that has been deleted.
    Automation(String),
    Workflow(String),
}

impl ExpireScope {
    /// The condition (with its one parameter) that picks the prompts of the scope.
    fn condition(&self) -> (&'static str, &str) {
        match self {
            ExpireScope::Task(t) => ("task_id = ?1", t),
            ExpireScope::Run(r) => ("run_id = ?1", r),
            ExpireScope::Call(c) => ("call_id = ?1", c),
            ExpireScope::Project(p) => (
                "kind IN ('project','delete_task','automation') AND json_extract(input, '$.project.id') = ?1",
                p,
            ),
            ExpireScope::DeletionsOf(t) => (
                "kind = 'delete_task' AND json_extract(input, '$.delete.id') = ?1",
                t,
            ),
            ExpireScope::Automation(a) => (
                "kind = 'automation' AND json_extract(input, '$.automation.id') = ?1",
                a,
            ),
            ExpireScope::Workflow(w) => (
                "kind = 'automation' AND json_extract(input, '$.workflow.id') = ?1",
                w,
            ),
        }
    }
}

const BY_AGE: &str = " ORDER BY created_at, rowid";

fn select(
    conn: &Connection,
    condition: &str,
    params: impl rusqlite::Params,
    order: &str,
) -> Result<Vec<PromptRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM permission_requests WHERE {condition}{order}"
    ))?;
    let rows = statement
        .query_map(params, PromptRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn one(
    conn: &Connection,
    condition: &str,
    params: impl rusqlite::Params,
) -> Result<Option<PromptRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM permission_requests WHERE {condition}"
    ))?;
    Ok(statement
        .query_row(params, PromptRow::from_row)
        .optional()?)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<PromptRow>> {
    one(conn, "id = ?1", [id])
}

/// The prompt call `call` raised for `tool` (one call can ask twice: a rule, then the tool itself).
pub fn by_call(conn: &Connection, call: &str, tool: &str) -> Result<Option<PromptRow>> {
    one(conn, "call_id = ?1 AND tool_name = ?2", [call, tool])
}

/// A new prompt, pending (its status, note and `answered` are the columns' defaults).
pub fn insert(conn: &Connection, p: &PromptRow) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO permission_requests (id, task_id, write_no, tool_name, input, status, kind, call_id, expires_at, rule, created_at, run_id, control_id)
          VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )?
    .execute(params![
        p.id,
        p.task_id,
        p.write_no,
        p.tool_name,
        p.input,
        p.kind,
        p.call_id,
        p.expires_at,
        p.rule,
        p.created_at,
        p.run_id,
        p.control_id
    ])?;
    Ok(())
}

/// Settles prompt `id` if it is still `from`: the one conditional update that makes the first answer win.
pub fn settle(
    conn: &Connection,
    id: &str,
    from: PromptStatus,
    status: PromptStatus,
    note: Option<&str>,
    input: &str,
) -> Result<bool> {
    let changed = conn
        .prepare_cached(
            "UPDATE permission_requests SET status = ?2, note = ?3, input = ?4 WHERE id = ?1 AND status = ?5",
        )?
        .execute(params![id, status, note, input, from])?;
    Ok(changed > 0)
}

/// Its answer is on the run's input.
pub fn mark_answered(conn: &Connection, id: &str) -> Result<()> {
    conn.prepare_cached("UPDATE permission_requests SET answered = 1 WHERE id = ?1")?
        .execute([id])?;
    Ok(())
}

/// Pending prompts, oldest first: all of them, a task's, or a profile's tasks'.
pub fn pending(
    conn: &Connection,
    task: Option<&str>,
    profile: Option<&str>,
) -> Result<Vec<PromptRow>> {
    select(
        conn,
        "status = 'pending' AND (?1 IS NULL OR task_id = ?1) AND (?2 IS NULL OR task_id IN (SELECT id FROM tasks WHERE profile_id = ?2))",
        params![task, profile],
        BY_AGE,
    )
}

/// Whether the task has a prompt pending.
pub fn any_pending(conn: &Connection, task: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM permission_requests WHERE task_id = ?1 AND status = 'pending')",
        )?
        .query_row([task], |r| r.get::<_, i64>(0))?
        != 0)
}

/// The pending prompts `scope` covers.
pub fn pending_in(conn: &Connection, scope: &ExpireScope) -> Result<Vec<PromptRow>> {
    let (condition, value) = scope.condition();
    select(
        conn,
        &format!("status = 'pending' AND {condition}"),
        [value],
        BY_AGE,
    )
}

/// Pending prompts whose expiry is at or before `at`.
pub fn due(conn: &Connection, at: &str) -> Result<Vec<PromptRow>> {
    select(
        conn,
        "status = 'pending' AND expires_at IS NOT NULL AND expires_at <= ?1",
        [at],
        BY_AGE,
    )
}

/// Pending prompts whose run has exited or is gone (or that have none): Recovery expires them.
pub fn orphans(conn: &Connection) -> Result<Vec<PromptRow>> {
    select(
        conn,
        "status = 'pending' AND (run_id IS NULL OR NOT EXISTS (SELECT 1 FROM runs r WHERE r.id = run_id AND r.status != 'exited'))",
        [],
        BY_AGE,
    )
}

/// Run `run`'s `can_use_tool` prompts whose answer is not on its input yet: a re-attached run takes them up again.
pub fn unanswered(conn: &Connection, run: &str) -> Result<Vec<PromptRow>> {
    select(
        conn,
        "run_id = ?1 AND control_id IS NOT NULL AND answered = 0",
        [run],
        BY_AGE,
    )
}

/// The board's own approvals (not tool prompts) still pending, oldest first.
pub fn approvals(conn: &Connection) -> Result<Vec<PromptRow>> {
    select(conn, "kind != 'tool' AND status = 'pending'", [], BY_AGE)
}

/// What a board approval call `call` asked the user, if it asked (its input as saved).
pub fn asked(conn: &Connection, call: &str) -> Result<Option<PromptRow>> {
    one(
        conn,
        "call_id = ?1 AND kind IN ('project','delete_task','automation')",
        [call],
    )
}

/// The columns of a request the board's approvals show.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalRow {
    pub id: String,
    pub task_id: String,
    pub tool_name: String,
    /// JSON as stored.
    pub input: String,
    pub status: String,
    pub kind: String,
    pub note: Option<String>,
    pub created_at: String,
}

/// The board's own requests (not tool prompts) still pending, oldest first (`Permissions.approvals`).
pub fn pending_approvals(conn: &Connection) -> Result<Vec<ApprovalRow>> {
    Ok(approvals(conn)?
        .into_iter()
        .map(|r| ApprovalRow {
            id: r.id,
            task_id: r.task_id,
            tool_name: r.tool_name,
            input: r.input,
            status: r.status.as_str().to_owned(),
            kind: r.kind,
            note: r.note,
            created_at: r.created_at,
        })
        .collect())
}

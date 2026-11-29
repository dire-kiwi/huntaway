//! A profile's approval rules (`profiles.approval_rules`, JSON, null for the defaults) and its action log
//! (`approval_log`): apps/server/src/agents/ApprovalRulesRepo.ts. Single statements and small groups; nothing here
//! waits.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::Result;

/// How many entries a profile's action log keeps: older ones go.
pub const KEEP: i64 = 5000;

/// A row of the action log: a call that hit an ask or never rule (the wire's `ApprovalAction`).
#[derive(Debug, Clone, PartialEq)]
pub struct ActionRow {
    pub id: String,
    pub task_id: String,
    /// The prompt it raised, for an ask.
    pub request_id: Option<String>,
    pub tool_name: String,
    pub summary: String,
    pub rule: String,
    /// `ask` or `never`.
    pub decision: String,
    /// `pending`, `allowed`, `denied`, `expired`, `skipped` or `blocked`.
    pub outcome: String,
    pub answered_by: Option<String>,
    pub created_at: String,
    pub decided_at: Option<String>,
}

const COLUMNS: &str = "id, task_id, request_id, tool_name, summary, rule, decision, outcome, answered_by, created_at, decided_at";

impl ActionRow {
    fn from_row(row: &Row) -> rusqlite::Result<ActionRow> {
        Ok(ActionRow {
            id: row.get("id")?,
            task_id: row.get("task_id")?,
            request_id: row.get("request_id")?,
            tool_name: row.get("tool_name")?,
            summary: row.get("summary")?,
            rule: row.get("rule")?,
            decision: row.get("decision")?,
            outcome: row.get("outcome")?,
            answered_by: row.get("answered_by")?,
            created_at: row.get("created_at")?,
            decided_at: row.get("decided_at")?,
        })
    }
}

/// The text of a profile's `approval_rules` column: None for no such profile, Some(None) for null (the defaults).
pub fn saved_rules(conn: &Connection, profile: &str) -> Result<Option<Option<String>>> {
    Ok(conn
        .prepare_cached("SELECT approval_rules FROM profiles WHERE id = ?1")?
        .query_row([profile], |r| r.get::<_, Option<String>>(0))
        .optional()?)
}

/// Saves a profile's rules as JSON text; None goes back to the defaults.
pub fn save_rules(conn: &Connection, profile: &str, rules: Option<&str>) -> Result<()> {
    conn.prepare_cached("UPDATE profiles SET approval_rules = ?2 WHERE id = ?1")?
        .execute(params![profile, rules])?;
    Ok(())
}

/// Adds an entry to the action log, and drops the profile's entries past the newest [`KEEP`].
pub fn insert(conn: &Connection, profile: &str, a: &ActionRow) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO approval_log (id, profile_id, task_id, request_id, tool_name, summary, rule, decision, outcome, answered_by, created_at, decided_at)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )?
    .execute(params![
        a.id,
        profile,
        a.task_id,
        a.request_id,
        a.tool_name,
        a.summary,
        a.rule,
        a.decision,
        a.outcome,
        a.answered_by,
        a.created_at,
        a.decided_at
    ])?;
    conn.prepare_cached(
        "DELETE FROM approval_log WHERE profile_id = ?1 AND id NOT IN
          (SELECT id FROM approval_log WHERE profile_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2)",
    )?
    .execute(params![profile, KEEP])?;
    Ok(())
}

/// Prompt `request` was answered: its pending entry, settled, with its profile, if it had one; with `summary`, what
/// the call was allowed with in place of its own.
pub fn settle(
    conn: &Connection,
    request: &str,
    outcome: &str,
    by: &str,
    at: &str,
    summary: Option<&str>,
) -> Result<Option<(String, ActionRow)>> {
    let changed = conn
        .prepare_cached(
            "UPDATE approval_log SET outcome = ?2, answered_by = ?3, decided_at = ?4, summary = COALESCE(?5, summary)
              WHERE request_id = ?1 AND outcome = 'pending'",
        )?
        .execute(params![request, outcome, by, at, summary])?;
    if changed == 0 {
        return Ok(None);
    }
    Ok(conn
        .prepare_cached(&format!(
            "SELECT {COLUMNS}, profile_id FROM approval_log WHERE request_id = ?1"
        ))?
        .query_row([request], |r| {
            Ok((r.get::<_, String>("profile_id")?, ActionRow::from_row(r)?))
        })
        .optional()?)
}

/// A profile's action log, newest first: `limit` entries.
pub fn list(conn: &Connection, profile: &str, limit: i64) -> Result<Vec<ActionRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM approval_log WHERE profile_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2"
    ))?;
    let rows = statement
        .query_map(params![profile, limit], ActionRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

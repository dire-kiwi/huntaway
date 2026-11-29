//! `profiles`: one person's board on a host (`ProfileRepo`, packages/contracts/src/profile.ts).

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::json::Reviewer;
use super::{insert_sql, update_sql};
use crate::Result;
use crate::columns::{bit, json, json_or, to_json, to_json_or};

/// A `profiles` row: every column. It serializes as its columns by name, but the Asana token.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ProfileRow {
    pub id: String,
    pub name: String,
    pub default_model: Option<String>,
    pub created_at: String,
    /// JSON list of agent config ids, `'[]'` by default.
    pub claude_config_ids: Vec<String>,
    pub agent_access: Vec<String>,
    pub github_account: Option<String>,
    pub clone_dir: Option<String>,
    /// A secret: only `ProfileRepo.asanaToken` reads it in the TypeScript, and no wire type has it.
    #[serde(skip)]
    pub asana_token: Option<String>,
    pub asana_user: Option<String>,
    pub asana_enabled: bool,
    pub limit_wait: bool,
    pub limit_switch: bool,
    /// Null in the column reads as none (`JsonColumn(…, [])`); written as the list.
    pub reviewers: Option<Vec<Reviewer>>,
    pub summarizers: Option<Vec<Reviewer>>,
    pub merge_approval: bool,
    pub require_pr_approval: bool,
    pub assistant_host: Option<String>,
    pub assistant_config_id: Option<String>,
    pub threads_config_id: Option<String>,
    pub telemetry: bool,
    pub telemetry_titles: bool,
    pub tint: Option<String>,
    /// The approval rules (`ApprovalRulesRepo`), JSON kept as it is; null for the defaults.
    pub approval_rules: Option<serde_json::Value>,
    pub default_output_style: Option<String>,
}

/// The columns in table order.
pub const COLUMNS: &[&str] = &[
    "id",
    "name",
    "default_model",
    "created_at",
    "claude_config_ids",
    "agent_access",
    "github_account",
    "clone_dir",
    "asana_token",
    "asana_user",
    "asana_enabled",
    "limit_wait",
    "limit_switch",
    "reviewers",
    "summarizers",
    "merge_approval",
    "require_pr_approval",
    "assistant_host",
    "assistant_config_id",
    "threads_config_id",
    "telemetry",
    "telemetry_titles",
    "tint",
    "approval_rules",
    "default_output_style",
];

impl ProfileRow {
    /// A new profile with the table's defaults.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        created_at: impl Into<String>,
    ) -> Self {
        ProfileRow {
            id: id.into(),
            name: name.into(),
            default_model: None,
            created_at: created_at.into(),
            claude_config_ids: Vec::new(),
            agent_access: Vec::new(),
            github_account: None,
            clone_dir: None,
            asana_token: None,
            asana_user: None,
            asana_enabled: true,
            limit_wait: false,
            limit_switch: false,
            reviewers: None,
            summarizers: None,
            merge_approval: false,
            require_pr_approval: false,
            assistant_host: None,
            assistant_config_id: None,
            threads_config_id: None,
            telemetry: false,
            telemetry_titles: true,
            tint: None,
            approval_rules: None,
            default_output_style: None,
        }
    }

    pub fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(ProfileRow {
            id: row.get("id")?,
            name: row.get("name")?,
            default_model: row.get("default_model")?,
            created_at: row.get("created_at")?,
            claude_config_ids: json(row, "claude_config_ids")?,
            agent_access: json(row, "agent_access")?,
            github_account: row.get("github_account")?,
            clone_dir: row.get("clone_dir")?,
            asana_token: row.get("asana_token")?,
            asana_user: row.get("asana_user")?,
            asana_enabled: bit(row, "asana_enabled")?,
            limit_wait: bit(row, "limit_wait")?,
            limit_switch: bit(row, "limit_switch")?,
            reviewers: json_or(row, "reviewers")?,
            summarizers: json_or(row, "summarizers")?,
            merge_approval: bit(row, "merge_approval")?,
            require_pr_approval: bit(row, "require_pr_approval")?,
            assistant_host: row.get("assistant_host")?,
            assistant_config_id: row.get("assistant_config_id")?,
            threads_config_id: row.get("threads_config_id")?,
            telemetry: bit(row, "telemetry")?,
            telemetry_titles: bit(row, "telemetry_titles")?,
            tint: row.get("tint")?,
            approval_rules: json_or(row, "approval_rules")?,
            default_output_style: row.get("default_output_style")?,
        })
    }

    fn write(&self, conn: &Connection, sql: &str) -> Result<()> {
        conn.prepare_cached(sql)?.execute(params![
            self.id,
            self.name,
            self.default_model,
            self.created_at,
            to_json(&self.claude_config_ids),
            to_json(&self.agent_access),
            self.github_account,
            self.clone_dir,
            self.asana_token,
            self.asana_user,
            self.asana_enabled,
            self.limit_wait,
            self.limit_switch,
            to_json_or(&self.reviewers),
            to_json_or(&self.summarizers),
            self.merge_approval,
            self.require_pr_approval,
            self.assistant_host,
            self.assistant_config_id,
            self.threads_config_id,
            self.telemetry,
            self.telemetry_titles,
            self.tint,
            to_json_or(&self.approval_rules),
            self.default_output_style,
        ])?;
        Ok(())
    }
}

/// Every profile, oldest first (those made in the same millisecond in the order they were added).
pub fn list(conn: &Connection) -> Result<Vec<ProfileRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {} FROM profiles ORDER BY created_at, rowid",
        COLUMNS.join(", ")
    ))?;
    let rows = statement
        .query_map([], ProfileRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<ProfileRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {} FROM profiles WHERE id = ?1",
        COLUMNS.join(", ")
    ))?;
    Ok(statement.query_row([id], ProfileRow::from_row).optional()?)
}

/// Adds the profile. As the TypeScript's, its name is no other profile's former name any more.
pub fn insert(conn: &Connection, profile: &ProfileRow) -> Result<()> {
    profile.write(conn, &insert_sql("profiles", COLUMNS))?;
    conn.execute(
        "DELETE FROM profile_former_names WHERE name = ?1",
        [&profile.name],
    )?;
    Ok(())
}

/// Writes every column of the profile.
pub fn update(conn: &Connection, profile: &ProfileRow) -> Result<()> {
    profile.write(conn, &update_sql("profiles", COLUMNS))?;
    conn.execute(
        "DELETE FROM profile_former_names WHERE name = ?1",
        [&profile.name],
    )?;
    Ok(())
}

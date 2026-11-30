//! `profiles`: one person's board on a host (`ProfileRepo`, packages/contracts/src/profile.ts).

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::json::Reviewer;
use super::{insert_sql, update_sql};
use crate::Result;
use crate::columns::{Unread, bit, to_json, to_json_or};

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
    /// The JSON columns that didn't read, kept as stored when the row is written back (`columns::Unread`).
    #[serde(skip)]
    pub unread: Unread,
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
            unread: Unread::default(),
        }
    }

    pub fn from_row(row: &Row) -> rusqlite::Result<Self> {
        let mut unread = Unread::default();
        Ok(ProfileRow {
            id: row.get("id")?,
            name: row.get("name")?,
            default_model: row.get("default_model")?,
            created_at: row.get("created_at")?,
            claude_config_ids: unread.json(row, "claude_config_ids")?,
            agent_access: unread.json(row, "agent_access")?,
            github_account: row.get("github_account")?,
            clone_dir: row.get("clone_dir")?,
            asana_token: row.get("asana_token")?,
            asana_user: row.get("asana_user")?,
            asana_enabled: bit(row, "asana_enabled")?,
            limit_wait: bit(row, "limit_wait")?,
            limit_switch: bit(row, "limit_switch")?,
            reviewers: unread.json_or(row, "reviewers")?,
            summarizers: unread.json_or(row, "summarizers")?,
            merge_approval: bit(row, "merge_approval")?,
            require_pr_approval: bit(row, "require_pr_approval")?,
            assistant_host: row.get("assistant_host")?,
            assistant_config_id: row.get("assistant_config_id")?,
            threads_config_id: row.get("threads_config_id")?,
            telemetry: bit(row, "telemetry")?,
            telemetry_titles: bit(row, "telemetry_titles")?,
            tint: row.get("tint")?,
            approval_rules: unread.json_or(row, "approval_rules")?,
            default_output_style: row.get("default_output_style")?,
            unread,
        })
    }

    fn write(&self, conn: &Connection, sql: &str) -> Result<()> {
        conn.prepare_cached(sql)?.execute(params![
            self.id,
            self.name,
            self.default_model,
            self.created_at,
            self.unread
                .keep("claude_config_ids", Some(to_json(&self.claude_config_ids))),
            self.unread
                .keep("agent_access", Some(to_json(&self.agent_access))),
            self.github_account,
            self.clone_dir,
            self.asana_token,
            self.asana_user,
            self.asana_enabled,
            self.limit_wait,
            self.limit_switch,
            self.unread.keep("reviewers", to_json_or(&self.reviewers)),
            self.unread
                .keep("summarizers", to_json_or(&self.summarizers)),
            self.merge_approval,
            self.require_pr_approval,
            self.assistant_host,
            self.assistant_config_id,
            self.threads_config_id,
            self.telemetry,
            self.telemetry_titles,
            self.tint,
            self.unread
                .keep("approval_rules", to_json_or(&self.approval_rules)),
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
    save(conn, profile, true)
}

/// Writes every column of the profile, as `ProfileRepo.update` writes those a patch gives; with `name_given` (the
/// patch named it), its name is no other profile's former name any more.
pub fn save(conn: &Connection, profile: &ProfileRow, name_given: bool) -> Result<()> {
    profile.write(conn, &update_sql("profiles", COLUMNS))?;
    if name_given {
        conn.execute(
            "DELETE FROM profile_former_names WHERE name = ?1",
            [&profile.name],
        )?;
    }
    Ok(())
}

/// Notes that the profile was called `from` (HE-46): settings sync tells a rename from a removal by it.
pub fn renamed(conn: &Connection, id: &str, from: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO profile_former_names (name, profile_id) VALUES (?1, ?2)
         ON CONFLICT (name) DO UPDATE SET profile_id = excluded.profile_id",
        [from, id],
    )?;
    Ok(())
}

/// The profile that was called `name` before, if it is still here (`ProfileRepo.formerly`).
pub fn formerly(conn: &Connection, name: &str) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached("SELECT profile_id FROM profile_former_names WHERE name = ?1")?
        .query_row([name], |r| r.get(0))
        .optional()?)
}

/// How many things of its the profile holds on this host (`ProfileRepo.holds`): projects, tasks, automations, pens,
/// documents and their images, and docs site connections, all of which deleting it deletes. Settings sync removes a
/// profile only while it holds none.
pub fn holds(conn: &Connection, id: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT
           (SELECT COUNT(*) FROM projects WHERE profile_id = ?1) + (SELECT COUNT(*) FROM tasks WHERE profile_id = ?1)
           + (SELECT COUNT(*) FROM automations WHERE profile_id = ?1) + (SELECT COUNT(*) FROM pens WHERE profile_id = ?1)
           + (SELECT COUNT(*) FROM docs WHERE profile_id = ?1) + (SELECT COUNT(*) FROM doc_images WHERE profile_id = ?1)
           + (SELECT COUNT(*) FROM docs_site_connections WHERE profile_id = ?1)",
        [id],
        |r| r.get(0),
    )?)
}

/// How many of the profile's tasks have an agent running.
pub fn running(conn: &Connection, id: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM tasks WHERE profile_id = ?1 AND running = 1",
        [id],
        |r| r.get(0),
    )?)
}

/// What deleting a profile took with it: its projects, and its tasks in no project (scratch, group, assistant, pens
/// and pen threads), review threads aside.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Deleted {
    pub projects: Vec<String>,
    pub tasks: Vec<String>,
}

fn ids(conn: &Connection, sql: &str, id: &str) -> Result<Vec<String>> {
    let mut statement = conn.prepare_cached(sql)?;
    let rows = statement
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Deletes the profile and what hangs off it, by hand and in the old `delete_profile`'s order: review threads, its
/// other tasks, its projects, the row (`ProfileRepo.delete`).
pub fn delete(conn: &Connection, id: &str) -> Result<Deleted> {
    let projects = ids(conn, "SELECT id FROM projects WHERE profile_id = ?1", id)?;
    let tasks = ids(
        conn,
        "SELECT id FROM tasks WHERE profile_id = ?1 AND project_id IS NULL AND kind = 'task'",
        id,
    )?;
    conn.execute(
        "DELETE FROM tasks WHERE profile_id = ?1 AND kind = 'review'",
        [id],
    )?;
    conn.execute("DELETE FROM tasks WHERE profile_id = ?1", [id])?;
    conn.execute("DELETE FROM projects WHERE profile_id = ?1", [id])?;
    conn.execute("DELETE FROM profiles WHERE id = ?1", [id])?;
    Ok(Deleted { projects, tasks })
}

/// Every folder a project or task on this host points at: what keeps a data-folder folder from being removed.
pub fn used_paths(conn: &Connection) -> Result<Vec<String>> {
    let mut statement = conn.prepare_cached(
        "SELECT repo_path AS p FROM projects UNION SELECT scratch_path FROM projects UNION SELECT worktrees_root FROM projects
         UNION SELECT worktree_path FROM tasks WHERE worktree_path IS NOT NULL UNION SELECT work_dir FROM tasks WHERE work_dir IS NOT NULL",
    )?;
    let rows = statement
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// How many tasks in the profile's projects have a worktree or a recorded start: what deleting it has to remove from
/// their repositories first (`Worktrees.deleteProfile`).
pub fn worktrees(conn: &Connection, id: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM tasks t JOIN projects p ON t.project_id = p.id
         WHERE p.profile_id = ?1 AND (t.worktree_path IS NOT NULL OR t.start_from IS NOT NULL)",
        [id],
        |r| r.get(0),
    )?)
}

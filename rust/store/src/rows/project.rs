//! `projects`: a repository's board in a profile (`ProjectRepo`, packages/contracts/src/project.ts).

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::json::{PermissionMode, Reviewer, WatchPullRequests};
use super::{insert_sql, update_sql};
use crate::Result;
use crate::columns::{Unread, bit, nullable_bit, to_json, to_json_or};

/// A `projects` row: every column. It serializes as its columns by name, as [`super::task::TaskRow`] does.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ProjectRow {
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub key: String,
    pub repo_path: String,
    pub scratch_path: String,
    pub worktrees_root: String,
    pub base_branch: Option<String>,
    pub setup_script: String,
    pub teardown_script: String,
    pub use_worktrees: bool,
    pub permission_mode: Option<PermissionMode>,
    pub model: Option<String>,
    /// The number its next task gets.
    pub next_number: i64,
    pub created_at: String,
    pub auto_review: bool,
    pub review_rounds: i64,
    /// Null: the profile's configs.
    pub claude_config_ids: Option<Vec<String>>,
    pub start_prompt: Option<String>,
    pub review_prompt: Option<String>,
    pub merge_prompt: Option<String>,
    pub reviewers: Option<Vec<Reviewer>>,
    pub group_name: Option<String>,
    pub status_script: String,
    /// A script per status (`StatusScripts`), keys as stored.
    pub status_scripts: serde_json::Map<String, serde_json::Value>,
    pub former_keys: Vec<String>,
    /// What the repository was when last seen, to recognise it after a move.
    pub repo_root: Option<String>,
    pub archived_at: Option<String>,
    pub github_account: Option<String>,
    pub done_when_merged: bool,
    pub watch_pull_requests: WatchPullRequests,
    pub setup_task_id: Option<String>,
    pub pr_preview_url: Option<String>,
    pub copy_files: String,
    pub link_folders: String,
    pub auto_summary: bool,
    pub summarizers: Option<Vec<Reviewer>>,
    pub pull_requests: bool,
    /// Null follows the profile.
    pub merge_approval: Option<bool>,
    pub require_pr_approval: Option<bool>,
    pub use_workflows: bool,
    pub is_git: bool,
    pub has_commits: bool,
    pub output_style: Option<String>,
    /// The JSON columns that didn't read, kept as stored when the row is written back (`columns::Unread`).
    #[serde(skip)]
    pub unread: Unread,
}

/// The columns in table order.
pub const COLUMNS: &[&str] = &[
    "id",
    "profile_id",
    "name",
    "key",
    "repo_path",
    "scratch_path",
    "worktrees_root",
    "base_branch",
    "setup_script",
    "teardown_script",
    "use_worktrees",
    "permission_mode",
    "model",
    "next_number",
    "created_at",
    "auto_review",
    "review_rounds",
    "claude_config_ids",
    "start_prompt",
    "review_prompt",
    "merge_prompt",
    "reviewers",
    "group_name",
    "status_script",
    "status_scripts",
    "former_keys",
    "repo_root",
    "archived_at",
    "github_account",
    "done_when_merged",
    "watch_pull_requests",
    "setup_task_id",
    "pr_preview_url",
    "copy_files",
    "link_folders",
    "auto_summary",
    "summarizers",
    "pull_requests",
    "merge_approval",
    "require_pr_approval",
    "use_workflows",
    "is_git",
    "has_commits",
    "output_style",
];

impl ProjectRow {
    /// A new project with the table's defaults.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: impl Into<String>,
        profile_id: impl Into<String>,
        name: impl Into<String>,
        key: impl Into<String>,
        repo_path: impl Into<String>,
        scratch_path: impl Into<String>,
        worktrees_root: impl Into<String>,
        created_at: impl Into<String>,
    ) -> Self {
        ProjectRow {
            id: id.into(),
            profile_id: profile_id.into(),
            name: name.into(),
            key: key.into(),
            repo_path: repo_path.into(),
            scratch_path: scratch_path.into(),
            worktrees_root: worktrees_root.into(),
            base_branch: None,
            setup_script: String::new(),
            teardown_script: String::new(),
            use_worktrees: true,
            permission_mode: None,
            model: None,
            next_number: 1,
            created_at: created_at.into(),
            auto_review: true,
            review_rounds: 2,
            claude_config_ids: None,
            start_prompt: None,
            review_prompt: None,
            merge_prompt: None,
            reviewers: None,
            group_name: None,
            status_script: String::new(),
            status_scripts: serde_json::Map::new(),
            former_keys: Vec::new(),
            repo_root: None,
            archived_at: None,
            github_account: None,
            done_when_merged: true,
            watch_pull_requests: WatchPullRequests::Off,
            setup_task_id: None,
            pr_preview_url: None,
            copy_files: String::new(),
            link_folders: String::new(),
            auto_summary: true,
            summarizers: None,
            pull_requests: true,
            merge_approval: None,
            require_pr_approval: None,
            use_workflows: false,
            is_git: false,
            has_commits: false,
            output_style: None,
            unread: Unread::default(),
        }
    }

    pub fn from_row(row: &Row) -> rusqlite::Result<Self> {
        let mut unread = Unread::default();
        Ok(ProjectRow {
            id: row.get("id")?,
            profile_id: row.get("profile_id")?,
            name: row.get("name")?,
            key: row.get("key")?,
            repo_path: row.get("repo_path")?,
            scratch_path: row.get("scratch_path")?,
            worktrees_root: row.get("worktrees_root")?,
            base_branch: row.get("base_branch")?,
            setup_script: row.get("setup_script")?,
            teardown_script: row.get("teardown_script")?,
            use_worktrees: bit(row, "use_worktrees")?,
            permission_mode: row.get("permission_mode")?,
            model: row.get("model")?,
            next_number: row.get("next_number")?,
            created_at: row.get("created_at")?,
            auto_review: bit(row, "auto_review")?,
            review_rounds: row.get("review_rounds")?,
            claude_config_ids: unread.json_or(row, "claude_config_ids")?,
            start_prompt: row.get("start_prompt")?,
            review_prompt: row.get("review_prompt")?,
            merge_prompt: row.get("merge_prompt")?,
            reviewers: unread.json_or(row, "reviewers")?,
            group_name: row.get("group_name")?,
            status_script: row.get("status_script")?,
            status_scripts: unread.json(row, "status_scripts")?,
            former_keys: unread.json(row, "former_keys")?,
            repo_root: row.get("repo_root")?,
            archived_at: row.get("archived_at")?,
            github_account: row.get("github_account")?,
            done_when_merged: bit(row, "done_when_merged")?,
            watch_pull_requests: row.get("watch_pull_requests")?,
            setup_task_id: row.get("setup_task_id")?,
            pr_preview_url: row.get("pr_preview_url")?,
            copy_files: row.get("copy_files")?,
            link_folders: row.get("link_folders")?,
            auto_summary: bit(row, "auto_summary")?,
            summarizers: unread.json_or(row, "summarizers")?,
            pull_requests: bit(row, "pull_requests")?,
            merge_approval: nullable_bit(row, "merge_approval")?,
            require_pr_approval: nullable_bit(row, "require_pr_approval")?,
            use_workflows: bit(row, "use_workflows")?,
            is_git: bit(row, "is_git")?,
            has_commits: bit(row, "has_commits")?,
            output_style: row.get("output_style")?,
            unread,
        })
    }

    fn write(&self, conn: &Connection, sql: &str) -> Result<()> {
        conn.prepare_cached(sql)?.execute(params![
            self.id,
            self.profile_id,
            self.name,
            self.key,
            self.repo_path,
            self.scratch_path,
            self.worktrees_root,
            self.base_branch,
            self.setup_script,
            self.teardown_script,
            self.use_worktrees,
            self.permission_mode,
            self.model,
            self.next_number,
            self.created_at,
            self.auto_review,
            self.review_rounds,
            self.unread
                .keep("claude_config_ids", to_json_or(&self.claude_config_ids)),
            self.start_prompt,
            self.review_prompt,
            self.merge_prompt,
            self.unread.keep("reviewers", to_json_or(&self.reviewers)),
            self.group_name,
            self.status_script,
            self.unread
                .keep("status_scripts", Some(to_json(&self.status_scripts))),
            self.unread
                .keep("former_keys", Some(to_json(&self.former_keys))),
            self.repo_root,
            self.archived_at,
            self.github_account,
            self.done_when_merged,
            self.watch_pull_requests,
            self.setup_task_id,
            self.pr_preview_url,
            self.copy_files,
            self.link_folders,
            self.auto_summary,
            self.unread
                .keep("summarizers", to_json_or(&self.summarizers)),
            self.pull_requests,
            self.merge_approval,
            self.require_pr_approval,
            self.use_workflows,
            self.is_git,
            self.has_commits,
            self.output_style,
        ])?;
        Ok(())
    }
}

/// A profile's projects, archived ones too, by name whatever its case.
pub fn list(conn: &Connection, profile_id: &str) -> Result<Vec<ProjectRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {} FROM projects WHERE profile_id = ?1 ORDER BY name COLLATE NOCASE, rowid",
        COLUMNS.join(", ")
    ))?;
    let rows = statement
        .query_map([profile_id], ProjectRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// A profile's projects, archived ones too, oldest first (how `TaskRefs` looks a key up).
pub fn by_age(conn: &Connection, profile_id: &str) -> Result<Vec<ProjectRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {} FROM projects WHERE profile_id = ?1 ORDER BY created_at",
        COLUMNS.join(", ")
    ))?;
    let rows = statement
        .query_map([profile_id], ProjectRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Every project's key, by id.
pub fn keys(conn: &Connection) -> Result<std::collections::HashMap<String, String>> {
    let mut statement = conn.prepare_cached("SELECT id, key FROM projects")?;
    let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Takes the project's next task number (`TaskRepo.nextNumber`): numbers are kept on the project so none is reused.
pub fn take_number(conn: &Connection, id: &str) -> Result<i64> {
    Ok(conn
        .prepare_cached(
            "UPDATE projects SET next_number = next_number + 1 WHERE id = ?1 RETURNING next_number - 1 AS n",
        )?
        .query_row([id], |r| r.get(0))?)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<ProjectRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {} FROM projects WHERE id = ?1",
        COLUMNS.join(", ")
    ))?;
    Ok(statement.query_row([id], ProjectRow::from_row).optional()?)
}

pub fn insert(conn: &Connection, project: &ProjectRow) -> Result<()> {
    project.write(conn, &insert_sql("projects", COLUMNS))
}

/// Writes every column of the project.
pub fn update(conn: &Connection, project: &ProjectRow) -> Result<()> {
    project.write(conn, &update_sql("projects", COLUMNS))
}

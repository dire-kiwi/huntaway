//! The agent tools' rows (`AgentToolsRepo`): `agent_skills`, `agent_mcp_servers` (`project_id` null for the host's
//! global ones), `agent_tool_switches`, `project_agent_tools`, `skill_sources`, and a thread's own tools in
//! `thread_tools`. Single statements and small groups over a caller's connection (or `Tx`), the TypeScript's SQL word
//! for word so that rows come back in the same order. JSON columns read leniently: a value that doesn't read is the
//! column's fallback.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Map, Value};

use crate::Result;

/// A row of `agent_skills`.
#[derive(Debug, Clone, PartialEq)]
pub struct SkillRow {
    pub id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub content: String,
    pub enabled: bool,
    pub source_id: Option<String>,
    /// Its folder in its source's clone ("" for the root).
    pub source_path: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// A row of `agent_mcp_servers`. `config` is the column's JSON (an object; `{}` when it doesn't read as one).
#[derive(Debug, Clone, PartialEq)]
pub struct ServerRow {
    pub id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub config: Value,
    pub enabled: bool,
    pub auto_allow: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// A row of `skill_sources`.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceRow {
    pub id: String,
    pub url: String,
    pub git_ref: Option<String>,
    pub subdir: Option<String>,
    pub name: String,
    pub commit_sha: Option<String>,
    pub synced_at: Option<String>,
    pub error: Option<String>,
    pub notes: Vec<String>,
    pub created_at: String,
}

/// A row of `project_agent_tools`: `seen` as its JSON object (`{}` when it doesn't read as one).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OverridesRow {
    pub disabled_skills: Vec<String>,
    pub disabled_mcp_servers: Vec<String>,
    pub seen: Map<String, Value>,
}

/// A row of `thread_tools`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThreadToolsRow {
    pub skills: Vec<String>,
    pub disabled_mcp_servers: Vec<String>,
}

/// Skills or servers: the two tables kept alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolTable {
    Skills,
    Servers,
}

impl ToolTable {
    pub fn name(self) -> &'static str {
        match self {
            ToolTable::Skills => "agent_skills",
            ToolTable::Servers => "agent_mcp_servers",
        }
    }
}

/// A JSON column of strings, `[]` when it isn't one.
fn strings(text: Option<String>) -> Vec<String> {
    text.and_then(|t| crate::json_text::from_str::<Vec<String>>(&t).ok())
        .unwrap_or_default()
}

/// A JSON column holding an object, `{}` when it isn't one.
fn object(text: Option<String>) -> Map<String, Value> {
    match text.and_then(|t| crate::json_text::from_str::<Value>(&t).ok()) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

fn bit(row: &Row<'_>, i: &str) -> rusqlite::Result<bool> {
    Ok(row.get::<_, i64>(i)? != 0)
}

fn skill_of(row: &Row<'_>) -> rusqlite::Result<SkillRow> {
    Ok(SkillRow {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        name: row.get("name")?,
        content: row.get("content")?,
        enabled: bit(row, "enabled")?,
        source_id: row.get("source_id")?,
        source_path: row.get("source_path")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn server_of(row: &Row<'_>) -> rusqlite::Result<ServerRow> {
    Ok(ServerRow {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        name: row.get("name")?,
        config: Value::Object(object(row.get("config")?)),
        enabled: bit(row, "enabled")?,
        auto_allow: bit(row, "auto_allow")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn source_of(row: &Row<'_>) -> rusqlite::Result<SourceRow> {
    Ok(SourceRow {
        id: row.get("id")?,
        url: row.get("url")?,
        git_ref: row.get("git_ref")?,
        subdir: row.get("subdir")?,
        name: row.get("name")?,
        commit_sha: row.get("commit_sha")?,
        synced_at: row.get("synced_at")?,
        error: row.get("error")?,
        notes: strings(row.get("notes")?),
        created_at: row.get("created_at")?,
    })
}

/// A scope's own skills (`None`: the host's global ones), by name.
pub fn skills(conn: &Connection, owner: Option<&str>) -> Result<Vec<SkillRow>> {
    let mut st =
        conn.prepare_cached("SELECT * FROM agent_skills WHERE project_id IS ?1 ORDER BY name")?;
    let rows = st.query_map(params![owner], skill_of)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn skill(conn: &Connection, owner: Option<&str>, id: &str) -> Result<Option<SkillRow>> {
    Ok(conn
        .prepare_cached("SELECT * FROM agent_skills WHERE project_id IS ?1 AND id = ?2")?
        .query_row(params![owner, id], skill_of)
        .optional()?)
}

pub fn skills_of_source(conn: &Connection, source: &str) -> Result<Vec<SkillRow>> {
    let mut st =
        conn.prepare_cached("SELECT * FROM agent_skills WHERE source_id = ?1 ORDER BY name")?;
    let rows = st.query_map(params![source], skill_of)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn servers(conn: &Connection, owner: Option<&str>) -> Result<Vec<ServerRow>> {
    let mut st = conn
        .prepare_cached("SELECT * FROM agent_mcp_servers WHERE project_id IS ?1 ORDER BY name")?;
    let rows = st.query_map(params![owner], server_of)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn server(conn: &Connection, owner: Option<&str>, id: &str) -> Result<Option<ServerRow>> {
    Ok(conn
        .prepare_cached("SELECT * FROM agent_mcp_servers WHERE project_id IS ?1 AND id = ?2")?
        .query_row(params![owner, id], server_of)
        .optional()?)
}

/// Whether a skill or server other than `except` has `name` in the scope.
pub fn name_taken(
    conn: &Connection,
    table: ToolTable,
    owner: Option<&str>,
    name: &str,
    except: Option<&str>,
) -> Result<bool> {
    let sql = format!(
        "SELECT id FROM {} WHERE project_id IS ?1 AND name = ?2",
        table.name()
    );
    let mut st = conn.prepare_cached(&sql)?;
    let ids = st.query_map(params![owner, name], |r| r.get::<_, String>(0))?;
    for id in ids {
        if Some(id?.as_str()) != except {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A skill of the user's (not a source's).
pub fn insert_skill(
    conn: &Connection,
    id: &str,
    owner: Option<&str>,
    name: &str,
    content: &str,
    enabled: bool,
    at: &str,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO agent_skills (id, project_id, name, content, enabled, created_at, updated_at)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![id, owner, name, content, enabled as i64, at, at])?;
    Ok(())
}

pub fn update_skill(
    conn: &Connection,
    id: &str,
    name: &str,
    content: &str,
    enabled: bool,
    at: &str,
) -> Result<()> {
    conn.prepare_cached(
        "UPDATE agent_skills SET name = ?2, content = ?3, enabled = ?4, updated_at = ?5 WHERE id = ?1",
    )?
    .execute(params![id, name, content, enabled as i64, at])?;
    Ok(())
}

/// A server; `config` is its JSON text.
#[allow(clippy::too_many_arguments)]
pub fn insert_server(
    conn: &Connection,
    id: &str,
    owner: Option<&str>,
    name: &str,
    config: &str,
    enabled: bool,
    auto_allow: bool,
    at: &str,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO agent_mcp_servers (id, project_id, name, config, enabled, auto_allow, created_at, updated_at)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?
    .execute(params![
        id,
        owner,
        name,
        config,
        enabled as i64,
        auto_allow as i64,
        at,
        at
    ])?;
    Ok(())
}

pub fn update_server(
    conn: &Connection,
    id: &str,
    name: &str,
    config: &str,
    enabled: bool,
    auto_allow: bool,
    at: &str,
) -> Result<()> {
    conn.prepare_cached(
        "UPDATE agent_mcp_servers SET name = ?2, config = ?3, enabled = ?4, auto_allow = ?5, updated_at = ?6
          WHERE id = ?1",
    )?
    .execute(params![
        id,
        name,
        config,
        enabled as i64,
        auto_allow as i64,
        at
    ])?;
    Ok(())
}

/// Deletes one: whether it was there. Its switches go with it (triggers).
pub fn remove(conn: &Connection, table: ToolTable, owner: Option<&str>, id: &str) -> Result<bool> {
    let sql = format!(
        "DELETE FROM {} WHERE project_id IS ?1 AND id = ?2 RETURNING id",
        table.name()
    );
    let mut st = conn.prepare_cached(&sql)?;
    let mut rows = st.query(params![owner, id])?;
    let mut any = false;
    while rows.next()?.is_some() {
        any = true;
    }
    Ok(any)
}

/// A scope's switches (`"profile"` or `"project"`), by item id, in the database's order.
pub fn switches(conn: &Connection, scope: &str, scope_id: &str) -> Result<Vec<(String, bool)>> {
    let mut st = conn.prepare_cached(
        "SELECT scope_id, item_id, enabled FROM agent_tool_switches WHERE scope = ?1 AND scope_id = ?2",
    )?;
    let rows = st.query_map(params![scope, scope_id], |r| {
        Ok((r.get::<_, String>(1)?, r.get::<_, i64>(2)? != 0))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Item ids and whether each is on, in the database's order.
pub type SwitchList = Vec<(String, bool)>;

/// Every profile (in their order) with its switches.
pub fn profile_switches(conn: &Connection) -> Result<Vec<(String, SwitchList)>> {
    let mut out: Vec<(String, SwitchList)> = Vec::new();
    {
        let mut st = conn.prepare_cached("SELECT id FROM profiles ORDER BY created_at, rowid")?;
        for id in st.query_map([], |r| r.get::<_, String>(0))? {
            out.push((id?, Vec::new()));
        }
    }
    let mut st = conn.prepare_cached(
        "SELECT scope_id, item_id, enabled FROM agent_tool_switches WHERE scope = 'profile'",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)? != 0,
        ))
    })?;
    for row in rows {
        let (scope, item, on) = row?;
        if let Some((_, of)) = out.iter_mut().find(|(id, _)| *id == scope) {
            match of.iter_mut().find(|(i, _)| *i == item) {
                Some(slot) => slot.1 = on,
                None => of.push((item, on)),
            }
        }
    }
    Ok(out)
}

/// Sets a switch, or (None) clears it.
pub fn set_switch(
    conn: &Connection,
    scope: &str,
    scope_id: &str,
    item: &str,
    enabled: Option<bool>,
) -> Result<()> {
    match enabled {
        None => conn
            .prepare_cached(
                "DELETE FROM agent_tool_switches WHERE scope = ?1 AND scope_id = ?2 AND item_id = ?3",
            )?
            .execute(params![scope, scope_id, item])?,
        Some(on) => conn
            .prepare_cached(
                "INSERT INTO agent_tool_switches (scope, scope_id, item_id, enabled) VALUES (?1, ?2, ?3, ?4)
                  ON CONFLICT(scope, scope_id, item_id) DO UPDATE SET enabled = excluded.enabled",
            )?
            .execute(params![scope, scope_id, item, on as i64])?,
    };
    Ok(())
}

/// A project's overrides, if it has a row.
pub fn overrides(conn: &Connection, project: &str) -> Result<Option<OverridesRow>> {
    Ok(conn
        .prepare_cached(
            "SELECT disabled_skills, disabled_mcp_servers, seen FROM project_agent_tools WHERE project_id = ?1",
        )?
        .query_row(params![project], |r| {
            Ok(OverridesRow {
                disabled_skills: strings(r.get(0)?),
                disabled_mcp_servers: strings(r.get(1)?),
                seen: object(r.get(2)?),
            })
        })
        .optional()?)
}

/// Saves a project's overrides, each column its JSON text.
pub fn save_overrides(
    conn: &Connection,
    project: &str,
    disabled_skills: &str,
    disabled_mcp_servers: &str,
    seen: &str,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO project_agent_tools (project_id, disabled_skills, disabled_mcp_servers, seen)
          VALUES (?1, ?2, ?3, ?4)
          ON CONFLICT(project_id) DO UPDATE SET disabled_skills = excluded.disabled_skills,
            disabled_mcp_servers = excluded.disabled_mcp_servers, seen = excluded.seen",
    )?
    .execute(params![
        project,
        disabled_skills,
        disabled_mcp_servers,
        seen
    ])?;
    Ok(())
}

/// The projects with overrides saved.
pub fn projects_with_overrides(conn: &Connection) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached("SELECT project_id AS id FROM project_agent_tools")?;
    let rows = st.query_map([], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// A thread's own tools (none when it has no row).
pub fn thread_tools(conn: &Connection, thread: &str) -> Result<ThreadToolsRow> {
    Ok(conn
        .prepare_cached("SELECT skills, disabled_mcp_servers FROM thread_tools WHERE task_id = ?1")?
        .query_row(params![thread], |r| {
            Ok(ThreadToolsRow {
                skills: strings(r.get(0)?),
                disabled_mcp_servers: strings(r.get(1)?),
            })
        })
        .optional()?
        .unwrap_or_default())
}

pub fn profile_exists(conn: &Connection, id: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT id FROM profiles WHERE id = ?1")?
        .exists(params![id])?)
}

/// A project's profile, if the project is there.
pub fn project_profile(conn: &Connection, id: &str) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached("SELECT profile_id AS id FROM projects WHERE id = ?1")?
        .query_row(params![id], |r| r.get::<_, String>(0))
        .optional()?)
}

pub fn sources(conn: &Connection) -> Result<Vec<SourceRow>> {
    let mut st = conn.prepare_cached("SELECT * FROM skill_sources ORDER BY name, created_at")?;
    let rows = st.query_map([], source_of)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn source(conn: &Connection, id: &str) -> Result<Option<SourceRow>> {
    Ok(conn
        .prepare_cached("SELECT * FROM skill_sources WHERE id = ?1")?
        .query_row(params![id], source_of)
        .optional()?)
}

/// A source just cloned (`synced_at` the time it was added, no notes yet).
#[allow(clippy::too_many_arguments)]
pub fn insert_source(
    conn: &Connection,
    id: &str,
    url: &str,
    git_ref: Option<&str>,
    subdir: Option<&str>,
    name: &str,
    commit: &str,
    at: &str,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO skill_sources (id, url, git_ref, subdir, name, commit_sha, synced_at, notes, created_at)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '[]', ?8)",
    )?
    .execute(params![id, url, git_ref, subdir, name, commit, at, at])?;
    Ok(())
}

/// A source updated: its commit, notes (JSON text) and time, and no error.
pub fn source_synced(
    conn: &Connection,
    id: &str,
    commit: &str,
    notes: &str,
    at: &str,
) -> Result<()> {
    conn.prepare_cached(
        "UPDATE skill_sources SET commit_sha = ?2, synced_at = ?3, error = NULL, notes = ?4 WHERE id = ?1",
    )?
    .execute(params![id, commit, at, notes])?;
    Ok(())
}

pub fn source_notes(conn: &Connection, id: &str, notes: &str) -> Result<()> {
    conn.prepare_cached("UPDATE skill_sources SET notes = ?2 WHERE id = ?1")?
        .execute(params![id, notes])?;
    Ok(())
}

pub fn source_failed(conn: &Connection, id: &str, error: &str) -> Result<()> {
    conn.prepare_cached("UPDATE skill_sources SET error = ?2 WHERE id = ?1")?
        .execute(params![id, error])?;
    Ok(())
}

/// Deletes a source and (cascade) its skills.
pub fn remove_source(conn: &Connection, id: &str) -> Result<()> {
    conn.prepare_cached("DELETE FROM skill_sources WHERE id = ?1")?
        .execute(params![id])?;
    Ok(())
}

/// A source's skill that went (`applySource`'s first step).
pub fn delete_skill(conn: &Connection, id: &str) -> Result<()> {
    conn.prepare_cached("DELETE FROM agent_skills WHERE id = ?1")?
        .execute(params![id])?;
    Ok(())
}

/// A skill's name only (the first step of a rename).
pub fn rename_skill(conn: &Connection, id: &str, name: &str) -> Result<()> {
    conn.prepare_cached("UPDATE agent_skills SET name = ?2 WHERE id = ?1")?
        .execute(params![id, name])?;
    Ok(())
}

/// A source's skill brought up to its clone.
pub fn update_found(
    conn: &Connection,
    id: &str,
    name: &str,
    content: &str,
    path: &str,
    at: &str,
) -> Result<()> {
    conn.prepare_cached(
        "UPDATE agent_skills SET name = ?2, content = ?3, source_path = ?4, updated_at = ?5 WHERE id = ?1",
    )?
    .execute(params![id, name, content, path, at])?;
    Ok(())
}

/// A source's new skill (on, as the TypeScript inserts it; switched off everywhere until switched on).
#[allow(clippy::too_many_arguments)]
pub fn insert_found(
    conn: &Connection,
    source: &str,
    id: &str,
    name: &str,
    content: &str,
    path: &str,
    at: &str,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO agent_skills (id, project_id, name, content, enabled, source_id, source_path, created_at, updated_at)
          VALUES (?1, NULL, ?2, ?3, 1, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![id, name, content, source, path, at, at])?;
    Ok(())
}

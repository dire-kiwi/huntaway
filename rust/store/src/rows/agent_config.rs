//! `agent_configs`: an agent CLI and the config folder its runs use (`AgentConfigRepo`,
//! packages/contracts/src/profile.ts's `AgentConfig`).

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::json::Agent;
use super::{insert_sql, update_sql};
use crate::Result;
use crate::columns::{bit, to_json};

/// An `agent_configs` row: every column. The keys are secrets: no wire type has them, only whether they are set.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentConfigRow {
    pub id: String,
    pub name: String,
    /// `''` for the agent's default folder.
    pub config_dir: String,
    pub created_at: String,
    pub agent: Agent,
    pub show_usage: bool,
    pub restart_window: bool,
    pub api_url: Option<String>,
    pub api_key: Option<String>,
    pub management_key: Option<String>,
    /// An ACP agent's command line.
    pub command: Option<String>,
}

/// The columns in table order.
pub const COLUMNS: &[&str] = &[
    "id",
    "name",
    "config_dir",
    "created_at",
    "agent",
    "show_usage",
    "restart_window",
    "api_url",
    "api_key",
    "management_key",
    "command",
];

impl AgentConfigRow {
    /// A new config with the table's defaults: Claude Code's.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        config_dir: impl Into<String>,
        created_at: impl Into<String>,
    ) -> Self {
        AgentConfigRow {
            id: id.into(),
            name: name.into(),
            config_dir: config_dir.into(),
            created_at: created_at.into(),
            agent: Agent::Claude,
            show_usage: false,
            restart_window: false,
            api_url: None,
            api_key: None,
            management_key: None,
            command: None,
        }
    }

    pub fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(AgentConfigRow {
            id: row.get("id")?,
            name: row.get("name")?,
            config_dir: row.get("config_dir")?,
            created_at: row.get("created_at")?,
            agent: row.get("agent")?,
            show_usage: bit(row, "show_usage")?,
            restart_window: bit(row, "restart_window")?,
            api_url: row.get("api_url")?,
            api_key: row.get("api_key")?,
            management_key: row.get("management_key")?,
            command: row.get("command")?,
        })
    }
}

/// Every config, by name whatever its case, then age (`AgentConfigRepo.list`).
pub fn list(conn: &Connection) -> Result<Vec<AgentConfigRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {} FROM agent_configs ORDER BY name COLLATE NOCASE, created_at",
        COLUMNS.join(", ")
    ))?;
    let rows = statement
        .query_map([], AgentConfigRow::from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<AgentConfigRow>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {} FROM agent_configs WHERE id = ?1",
        COLUMNS.join(", ")
    ))?;
    Ok(statement
        .query_row([id], AgentConfigRow::from_row)
        .optional()?)
}

pub fn insert(conn: &Connection, c: &AgentConfigRow) -> Result<()> {
    write(conn, c, &insert_sql("agent_configs", COLUMNS))
}

/// Writes every column of the config, as `AgentConfigRepo.update` writes those a patch gives.
pub fn update(conn: &Connection, c: &AgentConfigRow) -> Result<()> {
    write(conn, c, &update_sql("agent_configs", COLUMNS))
}

fn count(conn: &Connection, sql: &str, id: &str) -> Result<i64> {
    Ok(conn.query_row(sql, [id], |r| r.get(0))?)
}

/// How many threads have a conversation in the config.
pub fn sessions(conn: &Connection, id: &str) -> Result<i64> {
    count(
        conn,
        "SELECT COUNT(*) FROM tasks WHERE claude_config_id = ?1 AND session_id IS NOT NULL",
        id,
    )
}

/// How many threads run an agent with the config.
pub fn running(conn: &Connection, id: &str) -> Result<i64> {
    count(
        conn,
        "SELECT COUNT(*) FROM tasks WHERE claude_config_id = ?1 AND running = 1",
        id,
    )
}

/// The oldest Claude Code config on `dir`, if any (`AgentConfigRepo.byDir`, the old `config_for_dir`).
pub fn by_dir(conn: &Connection, dir: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT id FROM agent_configs WHERE config_dir = ?1 AND agent = 'claude' ORDER BY created_at LIMIT 1",
            [dir.trim()],
            |r| r.get(0),
        )
        .optional()?)
}

/// Deletes the config and takes it off every profile and project (`AgentConfigRepo.delete`): a profile's assistant
/// or threads pick goes back to its default, and a project's own list left empty goes back to its profile's.
pub fn delete(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM agent_configs WHERE id = ?1", [id])?;
    let lists = |sql: &str| -> Result<Vec<(String, String)>> {
        let mut statement = conn.prepare(sql)?;
        let rows = statement
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    };
    // A list that doesn't read is the column's fallback, none (`JsonColumn(…, [])`).
    let parse = |text: &str| crate::json_text::from_str::<Vec<String>>(text).unwrap_or_default();
    for (profile, text) in lists("SELECT id, claude_config_ids FROM profiles")? {
        let list = parse(&text);
        if list.iter().any(|x| x == id) {
            let rest: Vec<&String> = list.iter().filter(|x| *x != id).collect();
            conn.execute(
                "UPDATE profiles SET claude_config_ids = ?1 WHERE id = ?2",
                [to_json(&rest), profile],
            )?;
        }
    }
    conn.execute(
        "UPDATE profiles SET assistant_config_id = NULL WHERE assistant_config_id = ?1",
        [id],
    )?;
    conn.execute(
        "UPDATE profiles SET threads_config_id = NULL WHERE threads_config_id = ?1",
        [id],
    )?;
    for (project, text) in
        lists("SELECT id, claude_config_ids FROM projects WHERE claude_config_ids IS NOT NULL")?
    {
        let list = parse(&text);
        if !list.iter().any(|x| x == id) {
            continue;
        }
        let rest: Vec<&String> = list.iter().filter(|x| *x != id).collect();
        let value = (!rest.is_empty()).then(|| to_json(&rest));
        conn.execute(
            "UPDATE projects SET claude_config_ids = ?1 WHERE id = ?2",
            rusqlite::params![value, project],
        )?;
    }
    Ok(())
}

fn write(conn: &Connection, c: &AgentConfigRow, sql: &str) -> Result<()> {
    conn.prepare_cached(sql)?.execute(params![
        c.id,
        c.name,
        c.config_dir,
        c.created_at,
        c.agent,
        c.show_usage,
        c.restart_window,
        c.api_url,
        c.api_key,
        c.management_key,
        c.command,
    ])?;
    Ok(())
}

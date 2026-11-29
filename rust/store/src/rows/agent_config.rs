//! `agent_configs`: an agent CLI and the config folder its runs use (`AgentConfigRepo`,
//! packages/contracts/src/profile.ts's `AgentConfig`).

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::insert_sql;
use super::json::Agent;
use crate::Result;
use crate::columns::bit;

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
    conn.prepare_cached(&insert_sql("agent_configs", COLUMNS))?
        .execute(params![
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

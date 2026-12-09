//! `settings(key, value)`: one text value per key, "unset" always being "no row" (`SettingsRepo`); the host's typed
//! settings over it (`HostSettings`); and secrets by name (`platform/Secrets.ts`), which live in the same table.
//!
//! Keys the TypeScript server uses: the host settings below, `experiment_<id>` (`"true"` while on), `settings_sync`,
//! `settings_sync_since`, `desktop_tools`, `spaces_tools`, `speech_model`, `telemetry_url`, `telemetry_database`,
//! `telemetry_user`, `telemetry_password`, `telemetry_logs`, `telemetry_agents`, `telemetry_inflight`,
//! `telemetry_dropped`, `telemetry_since`; and the secret `vapid_key`.

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension};

use super::json::{HostEffort, HostRole, PermissionMode, TerminalTool};
use crate::Result;
use crate::columns::{parse_json, to_json};

/// Every row, by key.
pub fn all(conn: &Connection) -> Result<BTreeMap<String, String>> {
    let mut statement = conn.prepare_cached("SELECT key, value FROM settings")?;
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

pub fn get(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached("SELECT value FROM settings WHERE key = ?1")?
        .query_row([key], |r| r.get(0))
        .optional()?)
}

/// Stores a value, trimmed; None or blank deletes the row.
pub fn set(conn: &Connection, key: &str, value: Option<&str>) -> Result<()> {
    let text = value.map(str::trim).unwrap_or("");
    if text.is_empty() {
        conn.prepare_cached("DELETE FROM settings WHERE key = ?1")?
            .execute([key])?;
    } else {
        conn.prepare_cached(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )?
        .execute([key, text])?;
    }
    Ok(())
}

/// The secret `name`, if it has been made (`Secrets.get`).
pub fn secret(conn: &Connection, name: &str) -> Result<Option<String>> {
    get(conn, name)
}

/// The secret `name`; the first time, `make`'s value, kept. If two make it at once, the first written wins
/// (`Secrets.getOrMake`).
pub fn secret_or_make(
    conn: &Connection,
    name: &str,
    make: impl FnOnce() -> String,
) -> Result<String> {
    if let Some(found) = secret(conn, name)? {
        return Ok(found);
    }
    let value = make();
    conn.prepare_cached(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO NOTHING",
    )?
    .execute([name, &value])?;
    Ok(secret(conn, name)?.unwrap_or(value))
}

/// The ids of the experiments this build knows (`EXPERIMENTS` in packages/contracts/src/experiments.ts), in order.
pub const EXPERIMENTS: &[&str] = &[
    "fold_turns",
    "draft_cards",
    "check_ins",
    "a2ui",
    "code_mode",
    "claude_chrome",
    "learning",
];

/// The key an experiment is switched on under.
pub fn experiment_key(id: &str) -> String {
    format!("experiment_{id}")
}

/// The host's agent defaults and switches, as `HostSettings.get` reads them: leniently, a stored value an older build or
/// a hand edit left reads as unset.
#[derive(Debug, Clone, PartialEq)]
pub struct HostSettings {
    pub default_model: Option<String>,
    pub default_effort: Option<HostEffort>,
    pub default_permission_mode: Option<PermissionMode>,
    /// A linked host's id (a `links` row).
    pub scratch_host: Option<String>,
    pub terminal_tools: Vec<TerminalTool>,
    pub public_url: Option<String>,
    /// `"true"` in its row.
    pub release_prereleases: bool,
    pub socks_proxy: Option<String>,
    /// On unless its row says `"false"`.
    pub settings_sync: bool,
    /// The experiments switched on, of [`EXPERIMENTS`].
    pub experiments: Vec<String>,
    /// `host_role`; none is `projects`.
    pub role: HostRole,
}

/// What a host with no settings rows has.
impl Default for HostSettings {
    fn default() -> Self {
        HostSettings {
            default_model: None,
            default_effort: None,
            default_permission_mode: None,
            scratch_host: None,
            terminal_tools: Vec::new(),
            public_url: None,
            release_prereleases: false,
            socks_proxy: None,
            settings_sync: true,
            experiments: Vec::new(),
            role: HostRole::Projects,
        }
    }
}

pub fn host_settings(conn: &Connection) -> Result<HostSettings> {
    let rows = all(conn)?;
    let text = |key: &str| rows.get(key).cloned();
    Ok(HostSettings {
        default_model: text("default_model"),
        default_effort: text("default_effort")
            .as_deref()
            .and_then(HostEffort::parse),
        default_permission_mode: text("default_permission_mode")
            .as_deref()
            .and_then(PermissionMode::parse),
        scratch_host: text("scratch_host"),
        terminal_tools: text("terminal_tools")
            .and_then(|t| parse_json("terminal_tools", &t))
            .unwrap_or_default(),
        public_url: text("public_url"),
        release_prereleases: text("release_prereleases").as_deref() == Some("true"),
        socks_proxy: text("socks_proxy"),
        settings_sync: text("settings_sync").as_deref() != Some("false"),
        experiments: EXPERIMENTS
            .iter()
            .filter(|id| text(&experiment_key(id)).as_deref() == Some("true"))
            .map(|id| id.to_string())
            .collect(),
        role: text("host_role")
            .as_deref()
            .and_then(HostRole::parse)
            .unwrap_or(HostRole::Projects),
    })
}

/// Writes every host setting as `HostSettings.update` stores it (after its checks, which are the server's): empty and
/// default values delete their rows.
pub fn set_host_settings(conn: &Connection, s: &HostSettings) -> Result<()> {
    set(conn, "default_model", s.default_model.as_deref())?;
    set(conn, "default_effort", s.default_effort.map(|e| e.as_str()))?;
    set(
        conn,
        "default_permission_mode",
        s.default_permission_mode.map(|e| e.as_str()),
    )?;
    set(conn, "scratch_host", s.scratch_host.as_deref())?;
    set(conn, "public_url", s.public_url.as_deref())?;
    set(conn, "socks_proxy", s.socks_proxy.as_deref())?;
    let tools = if s.terminal_tools.is_empty() {
        None
    } else {
        Some(to_json(&s.terminal_tools))
    };
    set(conn, "terminal_tools", tools.as_deref())?;
    set(
        conn,
        "release_prereleases",
        s.release_prereleases.then_some("true"),
    )?;
    set(conn, "settings_sync", (!s.settings_sync).then_some("false"))?;
    set(
        conn,
        "host_role",
        (s.role == HostRole::Access).then_some("access"),
    )?;
    for id in EXPERIMENTS {
        set(
            conn,
            &experiment_key(id),
            s.experiments.iter().any(|e| e == id).then_some("true"),
        )?;
    }
    Ok(())
}

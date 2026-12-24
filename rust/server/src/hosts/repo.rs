//! The hosts this one is linked to, as they are kept.

use std::collections::HashSet;

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::contract::types::HostMode;
use crate::error::Res;
use crate::platform::row::{self, Rows};
use crate::platform::time;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub target: String,
    pub ssh_port: u16,
    pub remote_port: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Link {
    pub id: String,
    pub name: String,
    /// How it is reached: `outbound` and `ssh` are dialled from here, `inbound` dials in with the hub token, `reverse`
    /// links this host itself, and `hub` is one this host dialled in to.
    pub mode: HostMode,
    pub url: Option<String>,
    pub token: Option<String>,
    pub ssh: Option<Target>,
    pub uplink: bool,
    pub mesh: bool,
    pub last_seen: Option<String>,
    pub created_at: String,
}
impl Link {
    /// Whether this host connects to it, rather than the other way.
    pub fn dials(&self) -> bool {
        matches!(self.mode, HostMode::Outbound | HostMode::Ssh)
    }
}

pub fn list(c: &Connection) -> Res<Vec<Link>> {
    c.rows("SELECT * FROM links ORDER BY created_at, id", [])
}
pub fn get(c: &Connection, id: &str) -> Res<Option<Link>> {
    c.row("SELECT * FROM links WHERE id = ?", [id])
}

/// Keeps a link. One that came by itself doesn't change how the user set it up.
pub fn upsert(c: &Connection, link: &Link) -> Res<()> {
    let now = time::now();
    match link.mode {
        HostMode::Inbound | HostMode::Hub => c.run(
            "INSERT INTO links (id, name, mode, url, uplink, mesh, created_at) VALUES (?, ?, ?, ?, 0, ?, ?)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name",
            params![link.id, link.name, link.mode.as_str(), link.url, link.mode == HostMode::Hub, now],
        )?,
        HostMode::Reverse => c.run(
            "INSERT INTO links (id, name, mode, uplink, created_at) VALUES (?, ?, 'reverse', 0, ?)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, mode = CASE WHEN links.mode = 'inbound' THEN 'reverse' ELSE links.mode END",
            params![link.id, link.name, now],
        )?,
        _ => c.run(
            "INSERT INTO links (id, name, mode, url, token, ssh, uplink, created_at) VALUES (?, ?, ?, ?, ?, ?, 0, ?)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, mode = excluded.mode, url = excluded.url, token = excluded.token, ssh = excluded.ssh",
            params![link.id, link.name, link.mode.as_str(), link.url, link.token, link.ssh.as_ref().and_then(row::json), now],
        )?,
    };
    Ok(())
}

/// The hosts that some profile's assistant is on.
pub fn assistant_hosts(c: &Connection) -> Res<HashSet<String>> {
    Ok(c.list("SELECT DISTINCT assistant_host FROM profiles WHERE assistant_host IS NOT NULL", [])?.into_iter().collect())
}

/// Forgets a link: whether a profile's assistant was there, which now is here.
pub fn delete(c: &Connection, id: &str) -> Res<bool> {
    c.run("DELETE FROM links WHERE id = ?", [id])?;
    Ok(c.run("UPDATE profiles SET assistant_host = NULL WHERE assistant_host = ?", [id])? > 0)
}

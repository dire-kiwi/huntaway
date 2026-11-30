//! `links`: all a hub keeps of another host, how to reach it (apps/server/src/hosts/LinkRepo.ts). `id` is that host's
//! `host_id`. Single statements.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::text_enum;
use crate::Result;
use crate::columns::bit;

text_enum! {
    /// How a link is made: the hub dials its URL, the host dials in, or the hub reaches it over SSH; or (HE-46) the host
    /// links this one itself and lets it reach it back (`reverse`), or this host dials in to it (`hub`, from `--hub`).
    LinkMode {
        Outbound = "outbound",
        Inbound = "inbound",
        Ssh = "ssh",
        Reverse = "reverse",
        Hub = "hub",
    }
}

/// An SSH link's target: `user@host`, its SSH port and the port the host's server listens on there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshTarget {
    pub target: String,
    pub ssh_port: i64,
    pub remote_port: i64,
}

/// A `links` row. `token` is that host's board token (outbound; ssh: the last its forced command gave), never sent out.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkRow {
    pub id: String,
    pub name: String,
    pub mode: LinkMode,
    pub url: Option<String>,
    pub token: Option<String>,
    /// A JSON column read leniently: one that doesn't read is none, as `JsonColumn(…, null)`.
    pub ssh: Option<SshTarget>,
    /// Its agents may use this board's tools, up the link.
    pub uplink: bool,
    /// It may reach this board back, and the hosts this one reaches (HE-46).
    pub mesh: bool,
    pub last_seen: Option<String>,
    pub created_at: String,
}

impl LinkRow {
    /// Whether this host dials it itself: by URL, or over SSH.
    pub fn dials(&self) -> bool {
        matches!(self.mode, LinkMode::Outbound | LinkMode::Ssh)
    }

    fn from_row(row: &Row) -> rusqlite::Result<LinkRow> {
        let ssh: Option<String> = row.get("ssh")?;
        Ok(LinkRow {
            id: row.get("id")?,
            name: row.get("name")?,
            mode: row.get("mode")?,
            url: row.get("url")?,
            token: row.get("token")?,
            ssh: ssh.and_then(|s| crate::json_text::from_str(&s).ok()),
            uplink: bit(row, "uplink")?,
            mesh: bit(row, "mesh")?,
            last_seen: row.get("last_seen")?,
            created_at: row.get("created_at")?,
        })
    }
}

const COLUMNS: &str = "id, name, mode, url, token, ssh, uplink, mesh, last_seen, created_at";

/// Every link, oldest first.
pub fn list(c: &Connection) -> Result<Vec<LinkRow>> {
    let mut s = c.prepare(&format!(
        "SELECT {COLUMNS} FROM links ORDER BY created_at, id"
    ))?;
    let rows = s.query_map([], LinkRow::from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(c: &Connection, id: &str) -> Result<Option<LinkRow>> {
    Ok(c.query_row(
        &format!("SELECT {COLUMNS} FROM links WHERE id = ?1"),
        [id],
        LinkRow::from_row,
    )
    .optional()?)
}

/// A link to add, or a new way to reach an existing one (`upsert`).
#[derive(Debug, Clone)]
pub struct NewLink<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub mode: LinkMode,
    pub url: Option<&'a str>,
    pub token: Option<&'a str>,
    pub ssh: Option<&'a SshTarget>,
    pub now: &'a str,
}

/// Adds a link, or changes how an existing one is reached. One this host doesn't dial itself (`inbound`, `reverse`,
/// `hub`) keeps an existing row's mode, URL and token: a host the hub dials may dial in too. A `reverse` one takes the
/// place of an `inbound` one: that host has shown it holds this host's token. A host that dials in for the first time
/// starts with its Mesh switch off (HE-46).
pub fn upsert(c: &Connection, link: &NewLink<'_>) -> Result<()> {
    match link.mode {
        LinkMode::Inbound | LinkMode::Hub => c.execute(
            "INSERT INTO links (id, name, mode, url, token, ssh, uplink, mesh, created_at)
             VALUES (?1, ?2, ?3, ?4, NULL, NULL, 0, ?5, ?6)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name",
            params![
                link.id,
                link.name,
                link.mode,
                link.url,
                if link.mode == LinkMode::Inbound { 0 } else { 1 },
                link.now
            ],
        )?,
        LinkMode::Reverse => c.execute(
            "INSERT INTO links (id, name, mode, url, token, ssh, uplink, created_at)
             VALUES (?1, ?2, 'reverse', NULL, NULL, NULL, 0, ?3)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name,
               mode = CASE WHEN links.mode = 'inbound' THEN 'reverse' ELSE links.mode END",
            params![link.id, link.name, link.now],
        )?,
        LinkMode::Outbound | LinkMode::Ssh => c.execute(
            "INSERT INTO links (id, name, mode, url, token, ssh, uplink, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, mode = excluded.mode, url = excluded.url,
               token = excluded.token, ssh = excluded.ssh",
            params![
                link.id,
                link.name,
                link.mode,
                link.url,
                link.token,
                link.ssh.map(|s| serde_json::to_string(s).expect("an SSH target encodes")),
                link.now
            ],
        )?,
    };
    Ok(())
}

pub fn rename(c: &Connection, id: &str, name: &str) -> Result<()> {
    c.execute(
        "UPDATE links SET name = ?2 WHERE id = ?1",
        params![id, name],
    )?;
    Ok(())
}

pub fn set_uplink(c: &Connection, id: &str, uplink: bool) -> Result<()> {
    c.execute(
        "UPDATE links SET uplink = ?2 WHERE id = ?1",
        params![id, uplink as i64],
    )?;
    Ok(())
}

pub fn set_mesh(c: &Connection, id: &str, mesh: bool) -> Result<()> {
    c.execute(
        "UPDATE links SET mesh = ?2 WHERE id = ?1",
        params![id, mesh as i64],
    )?;
    Ok(())
}

pub fn set_token(c: &Connection, id: &str, token: &str) -> Result<()> {
    c.execute(
        "UPDATE links SET token = ?2 WHERE id = ?1",
        params![id, token],
    )?;
    Ok(())
}

pub fn set_last_seen(c: &Connection, id: &str, at: &str) -> Result<()> {
    c.execute(
        "UPDATE links SET last_seen = ?2 WHERE id = ?1",
        params![id, at],
    )?;
    Ok(())
}

/// The links some profile's assistant runs on (`profiles.assistant_host`).
pub fn assistant_hosts(c: &Connection) -> Result<Vec<String>> {
    let mut s = c.prepare(
        "SELECT DISTINCT assistant_host AS id FROM profiles WHERE assistant_host IS NOT NULL",
    )?;
    let rows = s.query_map([], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Deletes a link, and the profiles' assistant host where it was this one: how many profiles had it.
pub fn delete(c: &Connection, id: &str) -> Result<i64> {
    c.execute("DELETE FROM links WHERE id = ?1", [id])?;
    let cleared: i64 = c.query_row(
        "SELECT COUNT(*) FROM profiles WHERE assistant_host = ?1",
        [id],
        |r| r.get(0),
    )?;
    c.execute(
        "UPDATE profiles SET assistant_host = NULL WHERE assistant_host = ?1",
        [id],
    )?;
    Ok(cleared)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let mut c = crate::open_memory().unwrap();
        crate::migrations::run_migrations(
            &mut c,
            crate::migrations::MIGRATIONS,
            crate::migrations::MigrateOptions::default(),
        )
        .unwrap();
        c
    }

    fn link<'a>(id: &'a str, mode: LinkMode, url: Option<&'a str>) -> NewLink<'a> {
        NewLink {
            id,
            name: id,
            mode,
            url,
            token: url.map(|_| "tok"),
            ssh: None,
            now: "2026-11-30T00:00:00.000Z",
        }
    }

    #[test]
    fn a_dial_in_keeps_how_a_dialled_link_is_reached_and_starts_without_mesh() {
        let c = db();
        upsert(&c, &link("a", LinkMode::Inbound, None)).unwrap();
        let a = get(&c, "a").unwrap().unwrap();
        assert_eq!(
            (a.mode, a.mesh, a.uplink),
            (LinkMode::Inbound, false, false)
        );
        // One it dials replaces how it's reached, and keeps the switch.
        upsert(&c, &link("a", LinkMode::Outbound, Some("http://x"))).unwrap();
        let a = get(&c, "a").unwrap().unwrap();
        assert_eq!(
            (a.mode, a.url.as_deref(), a.token.as_deref()),
            (LinkMode::Outbound, Some("http://x"), Some("tok"))
        );
        // A dial-in of that id later changes only its name.
        upsert(&c, &link("a", LinkMode::Inbound, None)).unwrap();
        assert_eq!(get(&c, "a").unwrap().unwrap().mode, LinkMode::Outbound);
        // A reverse one takes an inbound one's place, never a dialled one's.
        upsert(&c, &link("b", LinkMode::Inbound, None)).unwrap();
        upsert(&c, &link("b", LinkMode::Reverse, None)).unwrap();
        upsert(&c, &link("a", LinkMode::Reverse, None)).unwrap();
        assert_eq!(get(&c, "b").unwrap().unwrap().mode, LinkMode::Reverse);
        assert_eq!(get(&c, "a").unwrap().unwrap().mode, LinkMode::Outbound);
        // A new outbound link has the switch on (the column's default), a hub link too.
        upsert(&c, &link("h", LinkMode::Hub, Some("http://h"))).unwrap();
        assert!(get(&c, "h").unwrap().unwrap().mesh);
        assert_eq!(list(&c).unwrap().len(), 3);
    }
}

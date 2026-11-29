//! `device_tokens`: a paired device, and its token as a SHA-256 hash only (apps/server/src/hosts/DeviceRepo.ts; HE-91;
//! docs/plan/inventory/05-hosts-update.md, 3.1). Single statements.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::Result;

/// A device as the board keeps it: what it shows, and its token's hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRow {
    pub id: String,
    pub name: String,
    pub token_hash: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

impl DeviceRow {
    fn from_row(row: &Row) -> rusqlite::Result<DeviceRow> {
        Ok(DeviceRow {
            id: row.get("id")?,
            name: row.get("name")?,
            token_hash: row.get("token_hash")?,
            created_at: row.get("created_at")?,
            last_used_at: row.get("last_used_at")?,
        })
    }
}

const COLUMNS: &str = "id, name, token_hash, created_at, last_used_at";

/// Every device, oldest first.
pub fn list(c: &Connection) -> Result<Vec<DeviceRow>> {
    let mut s = c.prepare(&format!(
        "SELECT {COLUMNS} FROM device_tokens ORDER BY created_at, id"
    ))?;
    let rows = s.query_map([], DeviceRow::from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(c: &Connection, id: &str) -> Result<Option<DeviceRow>> {
    Ok(c.query_row(
        &format!("SELECT {COLUMNS} FROM device_tokens WHERE id = ?1"),
        [id],
        DeviceRow::from_row,
    )
    .optional()?)
}

pub fn insert(c: &Connection, d: &DeviceRow) -> Result<()> {
    c.execute(
        "INSERT INTO device_tokens (id, name, token_hash, created_at, last_used_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![d.id, d.name, d.token_hash, d.created_at, d.last_used_at],
    )?;
    Ok(())
}

pub fn touch(c: &Connection, id: &str, at: &str) -> Result<()> {
    c.execute(
        "UPDATE device_tokens SET last_used_at = ?2 WHERE id = ?1",
        params![id, at],
    )?;
    Ok(())
}

/// Whether there was one to delete.
pub fn delete(c: &Connection, id: &str) -> Result<bool> {
    Ok(c.execute("DELETE FROM device_tokens WHERE id = ?1", [id])? > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_is_kept_touched_and_deleted() {
        let mut c = crate::open_memory().unwrap();
        crate::migrations::run_migrations(
            &mut c,
            crate::migrations::MIGRATIONS,
            crate::migrations::MigrateOptions::default(),
        )
        .unwrap();
        let d = DeviceRow {
            id: "d1".into(),
            name: "Pixel 8".into(),
            token_hash: "ab".into(),
            created_at: "2026-11-30T00:00:00.000Z".into(),
            last_used_at: None,
        };
        insert(&c, &d).unwrap();
        touch(&c, "d1", "2026-11-30T00:01:00.000Z").unwrap();
        assert_eq!(
            get(&c, "d1").unwrap().unwrap().last_used_at.as_deref(),
            Some("2026-11-30T00:01:00.000Z")
        );
        assert_eq!(list(&c).unwrap().len(), 1);
        assert!(delete(&c, "d1").unwrap());
        assert!(!delete(&c, "d1").unwrap());
    }
}

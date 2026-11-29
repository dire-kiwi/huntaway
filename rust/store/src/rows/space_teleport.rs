//! `space_teleports` (apps/server/src/spaces/TeleportRepo.ts, HE-49): the teleports that landed in a Space, kept so
//! "Remove sign-ins" can wipe them (`WipeImport`) and the host's page can list them. Spaces have no table of their own;
//! this one does, because an `import_id` the server chose must survive a restart for the wipe to find it.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::Result;

/// A `space_teleports` row, with the wire's `TeleportImport` fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceTeleportRow {
    pub import_id: String,
    pub space_id: String,
    /// `chrome` or `firefox` (spacesd's provider id).
    pub app: String,
    pub label: String,
    pub site_count: i64,
    pub expires_at: Option<String>,
    pub created_at: String,
}

const SELECT: &str = "SELECT import_id, space_id, app, label, site_count, expires_at, created_at FROM space_teleports";

impl SpaceTeleportRow {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(SpaceTeleportRow {
            import_id: row.get("import_id")?,
            space_id: row.get("space_id")?,
            app: row.get("app")?,
            label: row.get("label")?,
            site_count: row.get("site_count")?,
            expires_at: row.get("expires_at")?,
            created_at: row.get("created_at")?,
        })
    }
}

/// Records a teleport that committed into a Space.
pub fn add(conn: &Connection, r: &SpaceTeleportRow) -> Result<()> {
    conn.execute(
        "INSERT INTO space_teleports (import_id, space_id, app, label, site_count, expires_at, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            r.import_id,
            r.space_id,
            r.app,
            r.label,
            r.site_count,
            r.expires_at,
            r.created_at
        ],
    )?;
    Ok(())
}

/// A Space's teleports, newest first.
pub fn for_space(conn: &Connection, space_id: &str) -> Result<Vec<SpaceTeleportRow>> {
    let mut stmt = conn.prepare(&format!(
        "{SELECT} WHERE space_id = ?1 ORDER BY created_at DESC"
    ))?;
    let rows = stmt
        .query_map(params![space_id], SpaceTeleportRow::from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// One by its import id.
pub fn get(conn: &Connection, import_id: &str) -> Result<Option<SpaceTeleportRow>> {
    Ok(conn
        .query_row(
            &format!("{SELECT} WHERE import_id = ?1"),
            params![import_id],
            SpaceTeleportRow::from_row,
        )
        .optional()?)
}

/// Forgets a teleport (it was wiped).
pub fn remove(conn: &Connection, import_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM space_teleports WHERE import_id = ?1",
        params![import_id],
    )?;
    Ok(())
}

/// Forgets every teleport of a Space (its container is gone).
pub fn remove_space(conn: &Connection, space_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM space_teleports WHERE space_id = ?1",
        params![space_id],
    )?;
    Ok(())
}

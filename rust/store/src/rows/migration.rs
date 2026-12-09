//! `migrations(name, applied_at)`: the migration runner's record ([`crate::migrations`]).

use rusqlite::Connection;

use crate::Result;

/// A `migrations` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationRow {
    /// The migration's file name without `.ts`.
    pub name: String,
    /// When it ran, as rows store times.
    pub applied_at: String,
}

/// Every migration recorded, by name.
pub fn list(conn: &Connection) -> Result<Vec<MigrationRow>> {
    let mut statement =
        conn.prepare_cached("SELECT name, applied_at FROM migrations ORDER BY name")?;
    let rows = statement
        .query_map([], |row| {
            Ok(MigrationRow {
                name: row.get(0)?,
                applied_at: row.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

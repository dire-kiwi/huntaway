//! `setting_versions`: settings sync's entry for each synced field, with what this host's own tables held when it was
//! last compared (`seen`) (apps/server/src/hosts/SettingsSyncRepo.ts). The JSON columns are text here, written
//! canonically (sorted keys) by `huntaway-hosts::settings_sync`, which reads them. Single statements.

use rusqlite::{Connection, Row, params};

use crate::Result;

/// A `setting_versions` row as stored: `value`, `vv` and `lost` are JSON text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingVersionRow {
    pub name: String,
    pub value: String,
    pub vv: String,
    pub changed_at: String,
    pub changed_by: String,
    pub lost: String,
    /// The canonical JSON of what this host's tables had when last compared; null when the field's profile isn't here.
    pub seen: Option<String>,
    pub since: String,
}

impl SettingVersionRow {
    fn from_row(row: &Row) -> rusqlite::Result<SettingVersionRow> {
        Ok(SettingVersionRow {
            name: row.get("name")?,
            value: row.get("value")?,
            vv: row.get("vv")?,
            changed_at: row.get("changed_at")?,
            changed_by: row.get("changed_by")?,
            lost: row.get("lost")?,
            seen: row.get("seen")?,
            since: row.get("since")?,
        })
    }
}

/// Every entry, by name.
pub fn all(conn: &Connection) -> Result<Vec<SettingVersionRow>> {
    let mut s = conn.prepare_cached(
        "SELECT name, value, vv, changed_at, changed_by, lost, seen, since FROM setting_versions ORDER BY name",
    )?;
    let rows = s.query_map([], SettingVersionRow::from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Writes an entry, as it is.
pub fn put(conn: &Connection, r: &SettingVersionRow) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO setting_versions (name, value, vv, changed_at, changed_by, lost, seen, since)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (name) DO UPDATE SET value = excluded.value, vv = excluded.vv, changed_at = excluded.changed_at,
           changed_by = excluded.changed_by, lost = excluded.lost, seen = excluded.seen, since = excluded.since",
    )?
    .execute(params![
        r.name,
        r.value,
        r.vv,
        r.changed_at,
        r.changed_by,
        r.lost,
        r.seen,
        r.since
    ])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_and_reads_back_by_name() {
        let mut c = crate::open_memory().unwrap();
        crate::migrations::run_migrations(
            &mut c,
            crate::migrations::MIGRATIONS,
            crate::migrations::MigrateOptions::default(),
        )
        .unwrap();
        let mut row = SettingVersionRow {
            name: "global/default_model".into(),
            value: "\"opus\"".into(),
            vv: "{\"a\":1}".into(),
            changed_at: "".into(),
            changed_by: "a".into(),
            lost: "[]".into(),
            seen: Some("\"opus\"".into()),
            since: "2026-11-30T00:00:00.000Z".into(),
        };
        put(&c, &row).unwrap();
        row.vv = "{\"a\":2}".into();
        row.seen = None;
        put(&c, &row).unwrap();
        assert_eq!(all(&c).unwrap(), vec![row]);
    }
}

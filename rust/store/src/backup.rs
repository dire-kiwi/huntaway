//! The backup before migrating (docs/plan/04-database.md, Migrations), as apps/server/src/platform/Backup.ts makes it:
//! `VACUUM INTO <data dir>/backups/board-<from>-to-<to>-<time>Z.db` (0600, in a folder made 0700), keeping the newest
//! [`KEEP`]. `<from>` is the newest migration recorded, `<to>` the last this build runs; both with anything but
//! `[A-Za-z0-9.-]` made `_`. `<time>` is UTC to the second, `2026-11-29T09-28-45`.

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rusqlite::Connection;

use crate::migrations::StartupStep;
use crate::{Error, Result};

/// How many backups are kept.
pub const KEEP: usize = 2;

/// A name as it goes in a backup's file name.
pub fn file_name_part(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// The backup's path for migrating from `from` to `to` at `now`.
pub fn backup_path(backups: &Path, from: &str, to: &str, now: DateTime<Utc>) -> PathBuf {
    let stamp = now.format("%Y-%m-%dT%H-%M-%S");
    backups.join(format!(
        "board-{}-to-{}-{stamp}Z.db",
        file_name_part(from),
        file_name_part(to)
    ))
}

/// Backs the database up before migrating it from `from` to `to`. Fails with the TypeScript's StartupError reason if
/// the copy can't be made, unless `skip` (`--skip-db-backup`), which logs a warning and goes on.
pub fn before_migrate(
    conn: &Connection,
    backups: &Path,
    from: &str,
    to: &str,
    skip: bool,
    progress: &mut dyn FnMut(StartupStep),
) -> Result<()> {
    let target = backup_path(backups, from, to, Utc::now());
    match copy(conn, backups, &target, progress) {
        Ok(()) => {
            tracing::info!("backed the database up to {}", target.display());
            Ok(())
        }
        Err(e) if skip => {
            tracing::warn!(
                "couldn't back the database up before migrating, going on (--skip-db-backup): {e}"
            );
            Ok(())
        }
        Err(e) => Err(Error::Startup(format!(
            "couldn't back the database up to {} before migrating it ({e}); start with --skip-db-backup to go on without one",
            backups.display()
        ))),
    }
}

fn copy(
    conn: &Connection,
    backups: &Path,
    target: &Path,
    progress: &mut dyn FnMut(StartupStep),
) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(backups)?;
    let size: f64 = conn.query_row(
        "SELECT (page_count - freelist_count) * page_size AS n FROM pragma_page_count, pragma_freelist_count, pragma_page_size",
        [],
        |row| row.get(0),
    )?;
    progress(StartupStep {
        step: "backup".into(),
        done: Some(0.0),
        total: Some(size),
        file: Some(target.to_string_lossy().into_owned()),
    });
    let target_text = target
        .to_str()
        .ok_or_else(|| Error::Startup(format!("{} isn't UTF-8", target.display())))?;
    conn.execute("VACUUM INTO ?1", [target_text])?;
    std::fs::set_permissions(target, std::fs::Permissions::from_mode(0o600))?;
    prune(backups)
}

/// Removes all but the newest [`KEEP`] backups (`board-*.db`), the newest by the time their names end in.
pub fn prune(backups: &Path) -> Result<()> {
    let mut names: Vec<String> = std::fs::read_dir(backups)?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|n| n.starts_with("board-") && n.ends_with(".db"))
        .collect();
    names.sort();
    // The last 24 characters: `-2026-11-29T09-28-45Z.db`. Stable, as the TypeScript's `toSorted`.
    names.sort_by(|a, b| tail(a, 24).cmp(tail(b, 24)));
    let old = names.len().saturating_sub(KEEP);
    for name in &names[..old] {
        std::fs::remove_file(backups.join(name))?;
    }
    Ok(())
}

fn tail(s: &str, n: usize) -> &str {
    let count = s.chars().count();
    if count <= n {
        return s;
    }
    let (at, _) = s.char_indices().nth(count - n).unwrap_or((0, ' '));
    &s[at..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn names_its_file_as_the_typescript_does() {
        let now = Utc.with_ymd_and_hms(2026, 11, 29, 9, 28, 45).unwrap();
        let path = backup_path(Path::new("/d/backups"), "2026-11-12-initial", "a b:c", now);
        assert_eq!(
            path,
            Path::new("/d/backups/board-2026-11-12-initial-to-a_b_c-2026-11-29T09-28-45Z.db")
        );
    }

    #[test]
    fn keeps_the_newest_two() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "board-a-to-b-2026-01-01T00-00-00Z.db",
            "board-zzz-to-zzzz-2026-01-03T00-00-00Z.db",
            "board-c-to-d-2026-01-02T00-00-00Z.db",
            "board-0-to-1-2026-01-04T00-00-00Z.db",
            "other.db",
        ] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        prune(dir.path()).unwrap();
        let mut left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "board-0-to-1-2026-01-04T00-00-00Z.db",
                "board-zzz-to-zzzz-2026-01-03T00-00-00Z.db",
                "other.db"
            ]
        );
    }
}

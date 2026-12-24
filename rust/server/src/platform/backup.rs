//! A copy of the database before a new version changes it: the last two are kept.

use std::os::unix::fs::PermissionsExt;

use rusqlite::Connection;

use super::config::Config;
use super::data_dir::{DataDir, private_dir};
use super::migrations::Progress;
use super::time;
use crate::{info, warn};

const KEEP: usize = 2;

pub fn before_migrate(c: &Connection, from: &str, to: &str, config: &Config, dir: &DataDir, progress: Progress<'_>) -> Result<(), String> {
    let name = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || ".-".contains(c) { c } else { '_' }).collect::<String>();
    let stamp = time::now()[..19].replace(':', "-");
    let target = dir.backups().join(format!("board-{}-to-{}-{stamp}Z.db", name(from), name(to)));
    let make = || -> Result<(), Box<dyn std::error::Error>> {
        private_dir(&dir.backups())?;
        let size: i64 =
            c.query_row("SELECT (page_count - freelist_count) * page_size FROM pragma_page_count, pragma_freelist_count, pragma_page_size", [], |r| r.get(0))?;
        progress(serde_json::json!({"step": "backup", "done": 0, "total": size, "file": target}));
        c.execute("VACUUM INTO ?", [target.to_string_lossy()])?;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))?;
        prune(dir)?;
        Ok(())
    };
    match make() {
        Ok(()) => info!("backup", "backed the database up to {}", target.display()),
        Err(e) if config.skip_db_backup => {
            warn!("backup", "couldn't back the database up before migrating, going on (--skip-db-backup): {e}");
        }
        Err(e) => {
            return Err(format!(
                "couldn't back the database up to {} before migrating it ({e}); start with --skip-db-backup to go on without one",
                dir.backups().display()
            ));
        }
    }
    Ok(())
}

fn prune(dir: &DataDir) -> std::io::Result<()> {
    let mut names: Vec<String> = std::fs::read_dir(dir.backups())?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("board-") && n.ends_with(".db"))
        .collect();
    // By their time, which is how each name ends.
    names.sort_by_key(|n| n.chars().rev().take(24).collect::<Vec<_>>().into_iter().rev().collect::<String>());
    for name in names.iter().take(names.len().saturating_sub(KEEP)) {
        std::fs::remove_file(dir.backups().join(name))?;
    }
    Ok(())
}

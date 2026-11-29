//! Two servers never act as one host (apps/server/src/platform/ImportGuard.ts; docs/plan/11-migration.md, The guard),
//! read before anything else is built. A folder with no `import.json` starts as usual. A rehearsal's (`rehearsal:
//! true`) is the TypeScript's read-only server's alone (the Rust host has none yet, R9.4), so it is refused here,
//! naming it. A switch's refuses while any process has the old folder's database open. An `import.json` that can't be
//! read refuses too.

use std::path::Path;

use huntaway_store::datadir::DataDir;
use huntaway_store::datadir::files::{IMPORT_FILE, ImportRecord, import_record};

use crate::StartupError;

/// Checks the folder, and gives its `import.json` if it has one.
pub fn check(data: &DataDir) -> Result<Option<ImportRecord>, StartupError> {
    let record = import_record(data).map_err(|e| {
        StartupError(format!(
            "can't read {}: {e}",
            data.file(IMPORT_FILE).display()
        ))
    })?;
    let Some(record) = record else {
        return Ok(None);
    };
    if record.rehearsal {
        return Err(StartupError(format!(
            "this folder is a read-only rehearsal of {}, which only the TypeScript server serves (apps/server/bin/huntaway serve): the Rust server has no read-only mode yet",
            record.from
        )));
    }
    let database = Path::new(&record.from).join(&record.database);
    if database.exists() {
        let holders = proc_holders(&database, std::process::id());
        if !holders.is_empty() {
            let list: Vec<String> = holders.iter().map(u32::to_string).collect();
            return Err(StartupError(format!(
                "this board was imported from {}, and the old board's database {} is open (process {}): stop the old server for good, or, to go back to it, stop this one and start only the old one. Two servers must never act as one host.",
                record.from,
                database.display(),
                list.join(", ")
            )));
        }
    }
    Ok(Some(record))
}

/// The processes other than `me` that have a descriptor linking to `target` (`/proc/<pid>/fd/*`, `procHolders`); none
/// without /proc.
pub fn proc_holders(target: &Path, me: u32) -> Vec<u32> {
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return vec![];
    };
    let mut found = vec![];
    for entry in procs.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == me {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        if fds
            .flatten()
            .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|l| l == target))
        {
            found.push(pid);
        }
    }
    found.sort_unstable();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_store::datadir::files::write_import_record;

    fn record(from: &Path, rehearsal: bool) -> ImportRecord {
        ImportRecord {
            from: from.display().to_string(),
            at: "2026-11-29T00:00:00.000Z".into(),
            old_host_id: None,
            rehearsal,
            database: "board.db".into(),
        }
    }

    #[test]
    fn a_rehearsal_is_refused_and_an_open_old_database_too() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::open(&dir.path().join("new")).unwrap();
        assert_eq!(check(&data).unwrap(), None);
        let old = dir.path().join("old");
        std::fs::create_dir_all(&old).unwrap();
        let old = std::fs::canonicalize(old).unwrap();
        write_import_record(&data, &record(&old, true)).unwrap();
        assert!(check(&data).unwrap_err().0.contains("read-only rehearsal"));
        write_import_record(&data, &record(&old, false)).unwrap();
        // The old database there but nobody has it open: a switch starts.
        std::fs::write(old.join("board.db"), "").unwrap();
        assert!(check(&data).unwrap().is_some());
        // A process holding it open (this test's child, which says so once it has) refuses the start.
        let mut child = std::process::Command::new("sh")
            .arg("-c")
            .arg("exec 3<\"$1\"; echo open; read -r _")
            .arg("sh")
            .arg(old.join("board.db"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(child.stdout.take().unwrap()),
            &mut said,
        )
        .unwrap();
        assert_eq!(said, "open\n");
        assert!(proc_holders(&old.join("board.db"), std::process::id()).contains(&child.id()));
        assert!(check(&data).unwrap_err().0.contains("is open (process"));
        drop(child.stdin.take());
        child.wait().unwrap();
        std::fs::write(data.file(IMPORT_FILE), "not json").unwrap();
        assert!(check(&data).unwrap_err().0.starts_with("can't read"));
    }
}

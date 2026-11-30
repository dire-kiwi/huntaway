//! The schema this crate's migrations make is the TypeScript server's: tests/fixtures/ts-schema.sql is a board.db the
//! TypeScript server migrated, normalized by tests/fixtures/normalize.sql (rust/store/scripts/dump-ts-schema.sh makes
//! both fixtures). And a TypeScript-made board (tests/fixtures/ts-demo.db) opens here with nothing to migrate.

use std::path::{Path, PathBuf};

use huntaway_store::{MIGRATIONS, MigrateOptions, run_migrations};
use rusqlite::Connection;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// normalize.sql's output for `conn`, as the sqlite3 shell prints it: each row, then a newline.
fn normalized(conn: &Connection) -> String {
    let script = std::fs::read_to_string(fixture("normalize.sql")).unwrap();
    let mut out = String::new();
    for statement in script.split(";\n").map(str::trim).filter(|s| !s.is_empty()) {
        let mut statement = conn.prepare(statement).unwrap();
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap();
        for row in rows {
            out.push_str(&row.unwrap());
            out.push('\n');
        }
    }
    out
}

/// The first lines that differ, if any.
fn diff(expected: &str, actual: &str) -> Option<String> {
    if expected == actual {
        return None;
    }
    let mut lines = Vec::new();
    for (i, (e, a)) in expected.lines().zip(actual.lines()).enumerate() {
        if e != a {
            lines.push(format!("line {}:\n  ts:   {e}\n  rust: {a}", i + 1));
        }
        if lines.len() > 10 {
            break;
        }
    }
    if lines.is_empty() {
        lines.push(format!(
            "{} lines (ts) and {} (rust)",
            expected.lines().count(),
            actual.lines().count()
        ));
    }
    Some(lines.join("\n"))
}

#[test]
fn a_fresh_database_migrated_here_is_the_typescript_servers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    let mut conn = huntaway_store::open(&path).unwrap();
    let backups = dir.path().join("backups");
    let applied = run_migrations(
        &mut conn,
        MIGRATIONS,
        MigrateOptions {
            backups: Some(&backups),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(applied.len(), MIGRATIONS.len());
    // A fresh database has no backup: nothing was recorded before.
    assert!(!backups.exists());
    let expected = std::fs::read_to_string(fixture("ts-schema.sql")).unwrap();
    if let Some(diff) = diff(&expected, &normalized(&conn)) {
        panic!(
            "the schema differs from the TypeScript server's (tests/fixtures/ts-schema.sql):\n{diff}"
        );
    }
}

#[test]
fn every_typescript_migration_is_here_by_name() {
    let expected: Vec<String> = std::fs::read_to_string(fixture("ts-schema.sql"))
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix("-- migration ").map(str::to_owned))
        .collect();
    let ours: Vec<&str> = MIGRATIONS.iter().map(|m| m.name).collect();
    assert_eq!(expected, ours);
    // And the TypeScript's migrations folder, when the crate is built in a checkout.
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/server/migrations");
    if let Ok(entries) = std::fs::read_dir(&folder) {
        let mut names: Vec<String> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter_map(|n| n.strip_suffix(".ts").map(str::to_owned))
            .collect();
        names.sort();
        assert_eq!(
            names, ours,
            "apps/server/migrations has migrations this crate lacks: port them"
        );
    }
}

/// A copy of the TypeScript server's demo board in a folder of its own.
fn demo_copy(dir: &Path) -> PathBuf {
    let path = dir.join("board.db");
    std::fs::copy(fixture("ts-demo.db"), &path).unwrap();
    path
}

#[test]
fn a_typescript_board_opens_with_nothing_to_migrate() {
    let dir = tempfile::tempdir().unwrap();
    let path = demo_copy(dir.path());
    let before = std::fs::read(&path).unwrap();
    let mut conn = huntaway_store::open(&path).unwrap();
    let pending = huntaway_store::migrations::pending(&conn, MIGRATIONS).unwrap();
    assert!(pending.is_empty(), "{pending:?}");
    let backups = dir.path().join("backups");
    let mut steps = Vec::new();
    let mut progress = |s| steps.push(s);
    let applied = run_migrations(
        &mut conn,
        MIGRATIONS,
        MigrateOptions {
            backups: Some(&backups),
            skip_db_backup: false,
            progress: Some(&mut progress),
        },
    )
    .unwrap();
    assert_eq!(
        applied,
        MIGRATIONS.iter().map(|m| m.name).collect::<Vec<_>>()
    );
    assert!(steps.is_empty(), "{steps:?}");
    assert!(!backups.exists(), "no backup when nothing is migrated");
    // Its schema is the fresh one's.
    let expected = std::fs::read_to_string(fixture("ts-schema.sql")).unwrap();
    if let Some(diff) = diff(&expected, &normalized(&conn)) {
        panic!("the demo board's schema differs from ts-schema.sql:\n{diff}");
    }
    drop(conn);
    // Nothing was written: the file is as it was (its WAL, checkpointed on close, had nothing in it).
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn a_typescript_board_missing_a_migration_is_backed_up_and_migrated() {
    let dir = tempfile::tempdir().unwrap();
    let path = demo_copy(dir.path());
    let mut conn = huntaway_store::open(&path).unwrap();
    // As if made by a build before the last migration.
    conn.execute_batch(
        "DROP TABLE learning_guide_comments; DROP TABLE learning_guide_pages;
         ALTER TABLE learning_subjects DROP COLUMN guide_comment_seq; ALTER TABLE learning_subjects DROP COLUMN guide_at;
         DELETE FROM migrations WHERE name = '2026-12-03-learning-guide';",
    )
    .unwrap();
    let backups = dir.path().join("backups");
    let mut steps = Vec::new();
    let mut progress = |s| steps.push(s);
    run_migrations(
        &mut conn,
        MIGRATIONS,
        MigrateOptions {
            backups: Some(&backups),
            skip_db_backup: false,
            progress: Some(&mut progress),
        },
    )
    .unwrap();
    let made: Vec<String> = std::fs::read_dir(&backups)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(made.len(), 1);
    assert!(
        made[0].starts_with("board-2026-12-02-learning-prepared-to-2026-12-03-learning-guide-")
            && made[0].ends_with("Z.db"),
        "{made:?}"
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(backups.join(&made[0]))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(
        steps.iter().map(|s| s.step.as_str()).collect::<Vec<_>>(),
        ["backup", "migrate"]
    );
    // The backup is the database before: without the last migration.
    let backup = Connection::open(backups.join(&made[0])).unwrap();
    let n: i64 = backup
        .query_row("SELECT count(*) FROM migrations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n as usize, MIGRATIONS.len() - 1);
    // ALTER TABLE ... DROP COLUMN then ADD COLUMN leaves learning_subjects' text as the TypeScript's own migration does.
    let expected = std::fs::read_to_string(fixture("ts-schema.sql")).unwrap();
    if let Some(diff) = diff(&expected, &normalized(&conn)) {
        panic!("{diff}");
    }
}

#[test]
fn the_connection_has_the_typescript_servers_settings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    let conn = huntaway_store::open(&path).unwrap();
    let pragma = |name: &str| -> String {
        conn.query_row(&format!("SELECT * FROM pragma_{name}"), [], |r| {
            r.get::<_, rusqlite::types::Value>(0)
        })
        .map(|v| format!("{v:?}"))
        .unwrap()
    };
    assert_eq!(pragma("journal_mode"), "Text(\"wal\")");
    assert_eq!(pragma("foreign_keys"), "Integer(1)");
    assert_eq!(pragma("synchronous"), "Integer(1)");
    assert_eq!(pragma("journal_size_limit"), "Integer(33554432)");
    assert_eq!(pragma("busy_timeout"), "Integer(5000)");
    // Double-quoted strings are names, never text, as in node:sqlite.
    assert!(
        conn.execute_batch("CREATE TABLE t (x TEXT); INSERT INTO t VALUES (\"text\")")
            .is_err()
    );
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

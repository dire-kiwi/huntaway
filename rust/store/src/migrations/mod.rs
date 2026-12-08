//! The schema's migrations and the runner (docs/plan/04-database.md, Migrations), as apps/server/migrations/*.ts and
//! apps/server/src/platform/Migrations.ts have them.
//!
//! A migration is named for its TypeScript file (`2026-11-12-initial`), and the name is what `migrations(name,
//! applied_at)` records. The runner makes that table if it isn't there, runs each migration whose name isn't recorded,
//! in name order, each in its own `BEGIN IMMEDIATE` transaction with its record, and leaves names it doesn't know (a
//! newer build's) alone. A migration's `after` must be recorded already or come before it in this build. Before running
//! any on a database that has migrations recorded, it backs the database up ([`crate::backup`]).

mod initial;
mod statements;

use rusqlite::{Connection, Transaction, TransactionBehavior};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::Path;

use crate::{Error, Result};
use statements::*;

/// One migration: the file `apps/server/migrations/<name>.ts`. Once on `main` a migration is never edited, renamed or
/// deleted, here as there.
pub struct Migration {
    /// The TypeScript file's name without `.ts`.
    pub name: &'static str,
    /// Migrations this one must run after, by name.
    pub after: &'static [&'static str],
    /// `false` runs it with `PRAGMA foreign_keys = OFF`, for a table rebuild (then `foreign_key_check` must be clean).
    pub foreign_keys: bool,
    run: fn(&Transaction) -> rusqlite::Result<()>,
}

impl Migration {
    /// Runs its statements in `tx` (without recording it).
    pub fn run(&self, tx: &Transaction) -> rusqlite::Result<()> {
        (self.run)(tx)
    }
}

impl std::fmt::Debug for Migration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Migration")
            .field("name", &self.name)
            .field("after", &self.after)
            .field("foreign_keys", &self.foreign_keys)
            .finish()
    }
}

fn each(tx: &Transaction, statements: &[&str]) -> rusqlite::Result<()> {
    for statement in statements {
        tx.execute_batch(statement)?;
    }
    Ok(())
}

macro_rules! plain {
    ($name:literal, $statements:ident) => {
        Migration {
            name: $name,
            after: &[],
            foreign_keys: true,
            run: |tx| each(tx, $statements),
        }
    };
}

/// This build's migrations, sorted by name.
pub static MIGRATIONS: &[Migration] = &[
    Migration {
        name: "2026-11-12-initial",
        after: &[],
        foreign_keys: true,
        run: initial::run,
    },
    plain!(
        "2026-11-13-permission-request-runs",
        M_2026_11_13_PERMISSION_REQUEST_RUNS
    ),
    plain!("2026-11-15-message-hops", M_2026_11_15_MESSAGE_HOPS),
    plain!("2026-11-16-link-mesh", M_2026_11_16_LINK_MESH),
    plain!(
        "2026-11-16-profile-former-names",
        M_2026_11_16_PROFILE_FORMER_NAMES
    ),
    plain!("2026-11-16-sign-ins", M_2026_11_16_SIGN_INS),
    plain!("2026-11-16-space-teleports", M_2026_11_16_SPACE_TELEPORTS),
    plain!("2026-11-19-model-fallback", M_2026_11_19_MODEL_FALLBACK),
    plain!("2026-11-20-review-unread", M_2026_11_20_REVIEW_UNREAD),
    plain!("2026-11-21-acp-command", M_2026_11_21_ACP_COMMAND),
    plain!("2026-11-24-output-style", M_2026_11_24_OUTPUT_STYLE),
    plain!("2026-11-26-code-mode", M_2026_11_26_CODE_MODE),
    plain!(
        "2026-11-26-default-output-style",
        M_2026_11_26_DEFAULT_OUTPUT_STYLE
    ),
    plain!("2026-11-27-task-sets", M_2026_11_27_TASK_SETS),
    plain!("2026-11-28-run-grants", M_2026_11_28_RUN_GRANTS),
    plain!("2026-11-29-learning", M_2026_11_29_LEARNING),
    plain!("2026-11-30-learning-summary", M_2026_11_30_LEARNING_SUMMARY),
    // HE-135: `learning_subjects` made again, so `project_id` may be null.
    Migration {
        name: "2026-12-01-learning-without-project",
        after: &["2026-11-30-learning-summary"],
        foreign_keys: false,
        run: |tx| each(tx, M_2026_12_01_LEARNING_WITHOUT_PROJECT),
    },
    // Only where the column isn't there: a database that ran it under its earlier name has it already.
    Migration {
        name: "2026-12-02-learning-build-model",
        after: &["2026-12-01-learning-without-project"],
        foreign_keys: true,
        run: |tx| {
            if column_names(tx, "learning_subjects")?
                .iter()
                .any(|c| c == "build_model")
            {
                return Ok(());
            }
            each(tx, M_2026_12_02_LEARNING_BUILD_MODEL)
        },
    },
    plain!(
        "2026-12-02-learning-prepared",
        M_2026_12_02_LEARNING_PREPARED
    ),
    Migration {
        name: "2026-12-03-learning-guide",
        after: &["2026-12-01-learning-without-project"],
        foreign_keys: true,
        run: |tx| each(tx, M_2026_12_03_LEARNING_GUIDE),
    },
    Migration {
        name: "2026-12-04-learning-projects",
        after: &["2026-12-01-learning-without-project"],
        foreign_keys: true,
        run: |tx| each(tx, M_2026_12_04_LEARNING_PROJECTS),
    },
    plain!("2026-12-07-project-images", M_2026_12_07_PROJECT_IMAGES),
];

fn column_names(conn: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut statement = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    statement.query_map([table], |row| row.get(0))?.collect()
}

/// A step of the start, as the TypeScript's `StartupStep` (`HUNTAWAY_PROGRESS {…}` lines): `migrate` with `done` of
/// `total` before each migration, `backup` with the copy's file and its expected size before backing up.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StartupStep {
    pub step: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// How [`run_migrations`] runs.
#[derive(Default)]
pub struct MigrateOptions<'a> {
    /// Where the backup before migrating goes (the data folder's `backups`). None makes none (a database in memory).
    pub backups: Option<&'a Path>,
    /// `--skip-db-backup`: go on, with a warning, when the backup can't be made.
    pub skip_db_backup: bool,
    /// Told each step (the TypeScript's `StartupProgress`).
    pub progress: Option<&'a mut dyn FnMut(StartupStep)>,
}

/// Every migration recorded as applied, this build's and any newer build's, by name. Empty when there's no `migrations`
/// table.
pub fn applied(conn: &Connection) -> Result<Vec<String>> {
    let exists: bool = conn.query_row(
        "SELECT count(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = 'migrations'",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(Vec::new());
    }
    let mut statement = conn.prepare("SELECT name FROM migrations ORDER BY name")?;
    let names = statement
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(names)
}

/// The names of `all` not recorded in `conn`, in order, checked for their `after` (the TypeScript's StartupError if one
/// isn't met).
pub fn pending<'m>(conn: &Connection, all: &'m [Migration]) -> Result<Vec<&'m Migration>> {
    let applied: BTreeSet<String> = applied(conn)?.into_iter().collect();
    check_pending(&applied, all)
}

fn check_pending<'m>(
    applied: &BTreeSet<String>,
    all: &'m [Migration],
) -> Result<Vec<&'m Migration>> {
    let pending: Vec<&Migration> = all.iter().filter(|m| !applied.contains(m.name)).collect();
    let mut known = applied.clone();
    for m in &pending {
        let missing: Vec<&str> = m
            .after
            .iter()
            .copied()
            .filter(|name| !known.contains(*name))
            .collect();
        if !missing.is_empty() {
            return Err(Error::Startup(format!(
                "migration {} must come after {}, which this build doesn't have",
                m.name,
                missing.join(", ")
            )));
        }
        known.insert(m.name.to_owned());
    }
    Ok(pending)
}

/// Brings the database up to this build's schema (`Migrations.run`), and returns every migration then recorded, by name.
/// `all` is [`MIGRATIONS`] but in tests.
pub fn run_migrations(
    conn: &mut Connection,
    all: &[Migration],
    options: MigrateOptions,
) -> Result<Vec<String>> {
    let MigrateOptions {
        backups,
        skip_db_backup,
        mut progress,
    } = options;
    let mut report = |step: StartupStep| {
        if let Some(progress) = progress.as_mut() {
            progress(step);
        }
    };
    conn.execute_batch("CREATE TABLE IF NOT EXISTS migrations (name TEXT PRIMARY KEY, applied_at TEXT NOT NULL) STRICT")?;
    let recorded: BTreeSet<String> = applied(conn)?.into_iter().collect();
    let pending = check_pending(&recorded, all)?;
    if let (Some(last), Some(from)) = (pending.last(), recorded.last())
        && let Some(backups) = backups
    {
        crate::backup::before_migrate(conn, backups, from, last.name, skip_db_backup, &mut report)?;
    }
    let total = pending.len();
    for (done, m) in pending.into_iter().enumerate() {
        report(StartupStep {
            step: "migrate".into(),
            done: Some(done as f64),
            total: Some(total as f64),
            file: None,
        });
        if !m.foreign_keys {
            conn.execute_batch("PRAGMA foreign_keys = OFF")?;
        }
        let ran = apply(conn, m);
        if !m.foreign_keys {
            // Back on even when it failed (the TypeScript's dies then, with its connection).
            conn.execute_batch("PRAGMA foreign_keys = ON")?;
        }
        ran?;
        if !m.foreign_keys {
            let broken: i64 =
                conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                    row.get(0)
                })?;
            if broken > 0 {
                return Err(Error::Startup(format!(
                    "migration {} left {broken} rows pointing at nothing",
                    m.name
                )));
            }
        }
        tracing::info!("applied migration {}", m.name);
    }
    applied(conn)
}

/// One migration and its record, in a `BEGIN IMMEDIATE` transaction; nothing if another process recorded it meanwhile.
fn apply(conn: &mut Connection, m: &Migration) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let already: i64 = tx.query_row(
        "SELECT count(*) AS n FROM migrations WHERE name = ?1",
        [m.name],
        |row| row.get(0),
    )?;
    if already == 0 {
        m.run(&tx)?;
        tx.execute(
            "INSERT INTO migrations (name, applied_at) VALUES (?1, ?2)",
            (m.name, crate::columns::now_timestamp()),
        )?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_sorted_and_unique() {
        for pair in MIGRATIONS.windows(2) {
            assert!(
                pair[0].name < pair[1].name,
                "{} before {}",
                pair[0].name,
                pair[1].name
            );
        }
    }

    #[test]
    fn a_migration_after_one_this_build_lacks_is_refused() {
        static ALL: &[Migration] = &[Migration {
            name: "2027-01-01-b",
            after: &["2027-01-01-a"],
            foreign_keys: true,
            run: |_| Ok(()),
        }];
        let mut conn = crate::open_memory().unwrap();
        let err = run_migrations(&mut conn, ALL, MigrateOptions::default()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "migration 2027-01-01-b must come after 2027-01-01-a, which this build doesn't have"
        );
    }

    #[test]
    fn names_from_a_newer_build_are_left_alone() {
        let mut conn = crate::open_memory().unwrap();
        run_migrations(&mut conn, MIGRATIONS, MigrateOptions::default()).unwrap();
        conn.execute(
            "INSERT INTO migrations VALUES ('2099-01-01-newer', 'x')",
            [],
        )
        .unwrap();
        let names = run_migrations(&mut conn, MIGRATIONS, MigrateOptions::default()).unwrap();
        assert_eq!(names.len(), MIGRATIONS.len() + 1);
        assert_eq!(names.last().unwrap(), "2099-01-01-newer");
    }

    #[test]
    fn a_failing_migration_leaves_no_record_and_no_change() {
        static ALL: &[Migration] = &[
            Migration {
                name: "2027-01-01-a",
                after: &[],
                foreign_keys: true,
                run: |tx| tx.execute_batch("CREATE TABLE a (x)"),
            },
            Migration {
                name: "2027-01-02-b",
                after: &[],
                foreign_keys: true,
                run: |tx| tx.execute_batch("CREATE TABLE b (x); SELECT * FROM nowhere"),
            },
        ];
        let mut conn = crate::open_memory().unwrap();
        assert!(run_migrations(&mut conn, ALL, MigrateOptions::default()).is_err());
        assert_eq!(applied(&conn).unwrap(), vec!["2027-01-01-a"]);
        let b: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'b'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(b, 0);
    }

    #[test]
    fn learning_build_model_skips_a_column_that_is_there() {
        let mut conn = crate::open_memory().unwrap();
        let upto = MIGRATIONS
            .iter()
            .position(|m| m.name == "2026-12-02-learning-build-model")
            .unwrap();
        run_migrations(&mut conn, &MIGRATIONS[..upto], MigrateOptions::default()).unwrap();
        conn.execute_batch("ALTER TABLE learning_subjects ADD COLUMN build_model TEXT")
            .unwrap();
        run_migrations(&mut conn, MIGRATIONS, MigrateOptions::default()).unwrap();
        let n = column_names(&conn, "learning_subjects")
            .unwrap()
            .iter()
            .filter(|c| *c == "build_model")
            .count();
        assert_eq!(n, 1);
    }
}

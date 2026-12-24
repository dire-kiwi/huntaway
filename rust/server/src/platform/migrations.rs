//! The database's schema, from the migrations of `apps/server/migrations` as `contract.mjs` wrote them down: both servers
//! keep the same record of what was applied, so a board can go from one to the other.

use std::collections::HashSet;

use rusqlite::Connection;
use serde::Deserialize;

use super::config::Config;
use super::data_dir::DataDir;
use super::{backup, time};
use crate::info;

#[derive(Deserialize)]
pub struct Migration {
    pub name: String,
    after: Vec<String>,
    foreign_keys: bool,
    statements: Vec<String>,
}

pub fn all() -> Vec<Migration> {
    serde_json::from_str(include_str!("migrations.json")).expect("migrations.json")
}

/// The steps of a start, told to whoever started the server.
pub type Progress<'a> = &'a dyn Fn(serde_json::Value);

pub fn run(c: &Connection, all: &[Migration], config: &Config, dir: &DataDir, progress: Progress<'_>) -> Result<(), String> {
    let said = |e: rusqlite::Error| e.to_string();
    c.execute_batch("CREATE TABLE IF NOT EXISTS migrations (name TEXT PRIMARY KEY, applied_at TEXT NOT NULL) STRICT").map_err(said)?;
    let applied: Vec<String> = {
        let mut statement = c.prepare("SELECT name FROM migrations ORDER BY name").map_err(said)?;
        let rows = statement.query_map([], |r| r.get(0)).map_err(said)?;
        rows.collect::<Result<_, _>>().map_err(said)?
    };
    let mut known: HashSet<&str> = applied.iter().map(String::as_str).collect();
    let pending: Vec<&Migration> = all.iter().filter(|m| !known.contains(m.name.as_str())).collect();
    for m in &pending {
        let missing: Vec<&str> = m.after.iter().map(String::as_str).filter(|n| !known.contains(n)).collect();
        if !missing.is_empty() {
            return Err(format!("migration {} must come after {}, which this build doesn't have", m.name, missing.join(", ")));
        }
        known.insert(&m.name);
    }
    if let (Some(from), Some(to)) = (applied.last(), pending.last()) {
        backup::before_migrate(c, from, &to.name, config, dir, progress)?;
    }
    for (done, m) in pending.iter().enumerate() {
        progress(serde_json::json!({"step": "migrate", "done": done, "total": pending.len()}));
        apply(c, m).map_err(|e| format!("migration {} failed: {e}", m.name))?;
        info!("migrations", "applied migration {}", m.name);
    }
    Ok(())
}

fn apply(c: &Connection, m: &Migration) -> Result<(), String> {
    let said = |e: rusqlite::Error| e.to_string();
    if !m.foreign_keys {
        c.pragma_update(None, "foreign_keys", "OFF").map_err(said)?;
    }
    let work = || -> rusqlite::Result<()> {
        c.execute_batch("BEGIN IMMEDIATE")?;
        for statement in &m.statements {
            if !has_column(c, statement)? {
                c.execute_batch(statement)?;
            }
        }
        c.execute("INSERT INTO migrations (name, applied_at) VALUES (?, ?)", [&m.name, &time::now()])?;
        c.execute_batch("COMMIT")
    };
    let done = work();
    if done.is_err() && !c.is_autocommit() {
        let _ = c.execute_batch("ROLLBACK");
    }
    if !m.foreign_keys {
        c.pragma_update(None, "foreign_keys", "ON").map_err(said)?;
        let broken = c.prepare("PRAGMA foreign_key_check").and_then(|mut s| s.query([]).and_then(|mut r| Ok(r.next()?.is_some()))).map_err(said)?;
        if done.is_ok() && broken {
            return Err("it left rows pointing at nothing".into());
        }
    }
    done.map_err(said)
}

/// Whether a statement adds a column that is there: a migration that was renamed before it was merged ran under its old name.
fn has_column(c: &Connection, statement: &str) -> rusqlite::Result<bool> {
    let words: Vec<&str> = statement.split_whitespace().take(6).collect();
    let ["ALTER", "TABLE", table, "ADD", "COLUMN", column] = words[..] else { return Ok(false) };
    c.query_row("SELECT count(*) FROM pragma_table_info(?) WHERE name = ?", [table, column], |r| r.get::<_, i64>(0)).map(|n| n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_migration_applies_once() {
        let c = Connection::open_in_memory().unwrap();
        let (config, dir) = (Config::default(), DataDir { root: "/nowhere".into() });
        run(&c, &all(), &config, &dir, &|_| {}).unwrap();
        let count = || c.query_row("SELECT count(*) FROM migrations", [], |r| r.get::<_, usize>(0)).unwrap();
        assert_eq!(count(), all().len());
        run(&c, &all(), &config, &dir, &|_| {}).unwrap();
        c.query_row("SELECT count(build_model) FROM learning_subjects", [], |r| r.get::<_, i64>(0)).unwrap();
    }
}

//! The boards huntaway-rs makes are the TS server's: a fresh data folder (`serve` on an empty folder), the demo board
//! (`serve --demo`) and the test board (`scripts/test-server.sh --seed`, `huntaway-rs seed`). Each is made here and
//! compared with what the TS server made: `fixtures/ts-{fresh,demo,seed}-rows.json`, every row of every table of its
//! `board.db` and every file of its folder, ids, times, commits and the folder's path replaced by placeholders in
//! order of appearance (so the same rows in the same order, with the same ids in the same places, compare equal).
//!
//! Left out on both sides, as this server doesn't make them yet: `setting_versions` and the `settings_sync_since`
//! setting (settings sync, huntaway-hosts), `plugins/` (the docs plugin's database), and the files a running server
//! keeps (its identity, log and pid, the test script's).
//!
//! The fixtures are recorded from TS test servers (`scripts/test-server.sh --no-agents`, `--demo --no-agents`, and
//! `--seed --no-agents` with `HUNTAWAY_TEST_CLAUDE_CONFIG=/nonexistent/claude-config`) with
//! `HUNTAWAY_RECORD=<data dir> HUNTAWAY_RECORD_AS=<fresh|demo|seed> cargo test -p huntaway-server --test seed record`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use huntaway_platform::DataDir;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_server::seed::Seeder;
use regex::Regex;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value, json};

/// Tables and files neither side's comparison counts (see the top of this file).
const LEFT_OUT_TABLES: &[&str] = &["setting_versions"];
const LEFT_OUT_SETTINGS: &[&str] = &["settings_sync_since"];
const LEFT_OUT_FILES: &[&str] = &[
    "auth_token",
    "host_id",
    "hub_token",
    "env",
    "launch",
    "server.log",
    "server.prev.log",
    "server.pid",
    "seed.env",
    ".huntaway-test-server",
    "tmp",
    "plugins",
    "board.db",
    "board.db-wal",
    "board.db-shm",
    "backups",
];

fn sql_value(v: rusqlite::types::ValueRef<'_>) -> Value {
    use rusqlite::types::ValueRef;
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => json!(n),
        ValueRef::Real(f) => json!(f),
        ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
        ValueRef::Blob(b) => json!(format!("<{} bytes>", b.len())),
    }
}

/// Every table's rows, in rowid order (a table without rowids in its key's), and the schema.
fn tables(conn: &Connection, schema: bool) -> Map<String, Value> {
    let mut out = Map::new();
    let names: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let schema_rows: Vec<Value> = conn
        .prepare("SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name")
        .unwrap()
        .query_map([], |r| {
            Ok(json!([
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?
            ]))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    if schema {
        out.insert("sqlite_schema".into(), Value::Array(schema_rows));
    }
    for name in names {
        if LEFT_OUT_TABLES.contains(&name.as_str()) {
            continue;
        }
        let mut statement = conn
            .prepare(&format!("SELECT * FROM \"{name}\" ORDER BY rowid"))
            .or_else(|_| conn.prepare(&format!("SELECT * FROM \"{name}\"")))
            .unwrap();
        let columns: Vec<String> = statement.column_names().map(|c| c.to_string()).collect();
        let rows: Vec<Value> = statement
            .query_map([], |r| {
                let mut row = Map::new();
                for (i, c) in columns.iter().enumerate() {
                    row.insert(c.clone(), sql_value(r.get_ref(i)?));
                }
                Ok(Value::Object(row))
            })
            .unwrap()
            .map(Result::unwrap)
            .filter(|row| {
                name != "settings"
                    || !row["key"]
                        .as_str()
                        .is_some_and(|k| LEFT_OUT_SETTINGS.contains(&k))
            })
            .collect();
        if !rows.is_empty() {
            out.insert(name, Value::Array(rows));
        }
    }
    out
}

/// Every file and folder under `dir` (but those left out), with each file's text.
fn files(root: &Path, dir: &Path, out: &mut Map<String, Value>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if dir == root && LEFT_OUT_FILES.contains(&rel.as_str()) {
            continue;
        }
        if path.is_dir() {
            out.insert(format!("{rel}/"), Value::Null);
            // A repository's insides are git's, not ours.
            if !rel.ends_with(".git") {
                files(root, &path, out);
            }
        } else {
            let text = std::fs::read(&path).unwrap();
            out.insert(rel, json!(String::from_utf8_lossy(&text)));
        }
    }
}

/// The folder's rows and files, as raw JSON.
fn dump(dir: &Path, schema: bool) -> Value {
    let conn = Connection::open_with_flags(
        dir.join("board.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();
    let mut listing = Map::new();
    files(dir, dir, &mut listing);
    json!({ "tables": tables(&conn, schema), "files": listing })
}

/// Placeholders for what differs between two boards made the same way: the folder's path, then ids, commits and
/// times, each numbered in order of appearance.
struct Normalizer {
    root: String,
    patterns: Vec<(&'static str, Regex)>,
    seen: HashMap<String, String>,
    counts: HashMap<&'static str, usize>,
}

impl Normalizer {
    fn new(root: &Path) -> Normalizer {
        let root = std::fs::canonicalize(root).unwrap();
        Normalizer {
            root: root.to_string_lossy().into_owned(),
            patterns: vec![
                (
                    "id",
                    Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
                        .unwrap(),
                ),
                ("commit", Regex::new(r"\b[0-9a-f]{40}\b").unwrap()),
                (
                    "time",
                    Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z").unwrap(),
                ),
            ],
            seen: HashMap::new(),
            counts: HashMap::new(),
        }
    }

    fn text(&mut self, s: &str) -> String {
        let mut text = s.replace(&self.root, "<data>");
        for i in 0..self.patterns.len() {
            let (kind, re) = (&self.patterns[i].0, self.patterns[i].1.clone());
            let kind = *kind;
            text = re
                .replace_all(&text, |m: &regex::Captures<'_>| {
                    let found = m[0].to_owned();
                    if kind == "time" {
                        // Times are compared by being times: the demo's "a week ago" separately.
                        return "<time>".to_owned();
                    }
                    if let Some(p) = self.seen.get(&found) {
                        return p.clone();
                    }
                    let n = self.counts.entry(kind).or_default();
                    *n += 1;
                    let p = format!("<{kind} {n}>");
                    self.seen.insert(found, p.clone());
                    p
                })
                .into_owned();
        }
        text
    }

    fn value(&mut self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.text(s)),
            Value::Array(items) => Value::Array(items.iter().map(|i| self.value(i)).collect()),
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(k, v)| (self.text(k), self.value(v)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
}

/// With `schema`, `sqlite_schema` too (the fresh folder's; the others' is the same).
fn normalized(dir: &Path, schema: bool) -> Value {
    Normalizer::new(dir).value(&dump(dir, schema))
}

/// The first difference between two values, as a path and both sides.
fn first_difference(a: &Value, b: &Value, at: &str) -> Option<String> {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let keys: Vec<&String> = x
                .keys()
                .chain(y.keys().filter(|k| !x.contains_key(*k)))
                .collect();
            keys.into_iter().find_map(|k| match (x.get(k), y.get(k)) {
                (Some(p), Some(q)) => first_difference(p, q, &format!("{at}.{k}")),
                (p, q) => Some(format!("{at}.{k}: Rust {p:?}, TS {q:?}")),
            })
        }
        (Value::Array(x), Value::Array(y)) => {
            let found = x
                .iter()
                .zip(y)
                .enumerate()
                .find_map(|(i, (p, q))| first_difference(p, q, &format!("{at}[{i}]")));
            found.or_else(|| {
                (x.len() != y.len())
                    .then(|| format!("{at}: Rust has {} items, TS {}", x.len(), y.len()))
            })
        }
        _ => (a != b).then(|| format!("{at}: Rust {a}, TS {b}")),
    }
}

fn assert_same(rust: &Value, fixture: &str) {
    let ts: Value = serde_json::from_str(fixture).unwrap();
    if let Some(d) = first_difference(rust, &ts, "") {
        panic!("not the TS server's board: {d}");
    }
}

fn open(dir: &Path) -> (Arc<Db>, DataDir) {
    let data = DataDir::open(dir).unwrap();
    let (db, _) = Db::open(&data, Arc::new(Events::new()), false, &mut |_| {}).unwrap();
    (Arc::new(db), data)
}

fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
}

#[test]
fn a_fresh_folder_is_the_ts_servers() {
    let dir = tempfile::tempdir().unwrap();
    let (db, data) = open(dir.path());
    Seeder::new(db, data, dir.path().into())
        .profile_folders()
        .unwrap();
    assert_same(
        &normalized(dir.path(), true),
        include_str!("fixtures/ts-fresh-rows.json"),
    );
}

#[tokio::test]
async fn the_demo_board_is_the_ts_servers() {
    let dir = tempfile::tempdir().unwrap();
    let (db, data) = open(dir.path());
    let events = db.events().clone();
    let seeder = Seeder::new(db.clone(), data, dir.path().into());
    seeder.demo().await.unwrap();
    // As the TS server's demo: its events, numbered.
    assert_eq!(events.seq(), 19);
    let rows = normalized(dir.path(), false);
    assert_same(&rows, include_str!("fixtures/ts-demo-rows.json"));
    // Its "Shipped last week" was done a week before it was made (less the moment between).
    let (created, done): (String, String) = db
        .read(|c| {
            c.query_row(
                "SELECT created_at, done_at FROM tasks WHERE title = 'Shipped last week'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .unwrap();
    let at = |t: &str| chrono::DateTime::parse_from_rfc3339(t).unwrap();
    let before = (at(&created) - at(&done)).num_seconds();
    assert!(
        (7 * 86_400 - 60..=7 * 86_400).contains(&before),
        "done {before} s before it was made"
    );
    // A second start seeds nothing.
    seeder.demo().await.unwrap();
    assert_eq!(events.seq(), 19);
}

#[tokio::test]
async fn the_test_board_is_the_ts_servers() {
    let dir = tempfile::tempdir().unwrap();
    let (db, data) = open(dir.path());
    // As scripts/test-server.sh makes its repository.
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "# Test repo\n").unwrap();
    git(&repo, &["add", "README.md"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "Initial commit",
        ],
    );
    let events = db.events().clone();
    Seeder::new(db, data, dir.path().into())
        .test_board("/nonexistent/claude-config", "haiku", &repo)
        .await
        .unwrap();
    assert_eq!(events.seq(), 3);
    assert_same(
        &normalized(dir.path(), false),
        include_str!("fixtures/ts-seed-rows.json"),
    );
}

/// Records a fixture from a TS server's data folder: `HUNTAWAY_RECORD=<data dir> HUNTAWAY_RECORD_AS=<name>`.
#[test]
#[ignore = "records a fixture from a TS test server's folder"]
fn record() {
    let dir =
        std::env::var("HUNTAWAY_RECORD").expect("HUNTAWAY_RECORD=<a TS test server's data dir>");
    let name = std::env::var("HUNTAWAY_RECORD_AS").expect("HUNTAWAY_RECORD_AS=fresh|demo|seed");
    let value = normalized(Path::new(&dir), name == "fresh");
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/ts-{name}-rows.json"));
    std::fs::write(&file, serde_json::to_string_pretty(&value).unwrap() + "\n").unwrap();
}

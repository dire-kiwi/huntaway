//! The typed rows read what the TypeScript server wrote, and write back the same bytes; and what they write reads back
//! the same.

use std::path::{Path, PathBuf};

use huntaway_store::rows::json::*;
use huntaway_store::rows::{pen, profile, project, settings, task};
use huntaway_store::{MIGRATIONS, MigrateOptions, run_migrations};
use rusqlite::Connection;
use rusqlite::types::Value;
use serde_json::json;

fn demo(dir: &Path) -> Connection {
    let path: PathBuf = dir.join("board.db");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ts-demo.db"),
        &path,
    )
    .unwrap();
    huntaway_store::open(&path).unwrap()
}

fn fresh() -> Connection {
    let mut conn = huntaway_store::open_memory().unwrap();
    run_migrations(&mut conn, MIGRATIONS, MigrateOptions::default()).unwrap();
    conn
}

/// Every row of `table` as SQLite has it, by rowid.
fn raw(conn: &Connection, table: &str) -> Vec<Vec<Value>> {
    let mut statement = conn
        .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
        .unwrap();
    let n = statement.column_count();
    statement
        .query_map([], |row| {
            (0..n)
                .map(|i| row.get::<_, Value>(i))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn the_typescript_demo_board_reads_and_writes_back_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let conn = demo(dir.path());
    let before: Vec<_> = ["profiles", "projects", "tasks", "pens", "settings"]
        .map(|t| raw(&conn, t))
        .into();

    let profiles = profile::list(&conn).unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].name, "Default");
    assert_eq!(profiles[0].claude_config_ids.len(), 1);
    let projects = project::list(&conn, &profiles[0].id).unwrap();
    assert_eq!(projects.len(), 1);
    let tasks = task::all(&conn).unwrap();
    assert_eq!(tasks.len(), 12);
    let on_board = task::of_project(&conn, &projects[0].id, TaskKind::Task).unwrap();
    assert!(!on_board.is_empty());
    assert!(on_board.iter().all(|t| {
        task::key(t, Some(&projects[0].key)).starts_with(&format!("{}-", projects[0].key))
    }));
    // What the demo has in its JSON columns reads as typed values, not as the fallback.
    assert!(tasks.iter().any(|t| !t.labels.is_empty()));
    assert!(
        tasks
            .iter()
            .any(|t| t.todos.as_ref().is_some_and(|l| !l.is_empty()))
    );
    assert!(tasks.iter().any(|t| t.task_type == Some(TaskType::Scratch)));
    let statuses: std::collections::BTreeSet<_> = tasks.iter().map(|t| t.status.as_str()).collect();
    assert!(statuses.len() >= 5, "{statuses:?}");
    assert_eq!(
        settings::host_settings(&conn).unwrap(),
        settings::HostSettings::default()
    );

    for p in &profiles {
        profile::update(&conn, p).unwrap();
    }
    for p in &projects {
        project::update(&conn, p).unwrap();
        for pen in pen::of_profile(&conn, &p.profile_id).unwrap() {
            pen::update(&conn, &pen).unwrap();
        }
    }
    for t in &tasks {
        task::update(&conn, t).unwrap();
    }
    settings::set_host_settings(&conn, &settings::host_settings(&conn).unwrap()).unwrap();
    let after: Vec<_> = ["profiles", "projects", "tasks", "pens", "settings"]
        .map(|t| raw(&conn, t))
        .into();
    for (i, table) in ["profiles", "projects", "tasks", "pens", "settings"]
        .iter()
        .enumerate()
    {
        assert_eq!(before[i].len(), after[i].len(), "{table}");
        for (r, (b, a)) in before[i].iter().zip(&after[i]).enumerate() {
            for (c, (bv, av)) in b.iter().zip(a).enumerate() {
                assert_eq!(
                    bv, av,
                    "{table} row {r} column {c} changed when written back"
                );
            }
        }
    }
}

#[test]
fn rows_written_here_read_back_the_same() {
    let conn = fresh();
    let mut p = profile::ProfileRow::new("p1", "Me", "2026-11-29T09:28:45.974Z");
    p.reviewers = Some(vec![Reviewer {
        claude_config_id: None,
        model: Some("opus".into()),
        effort: None,
        name: None,
        skills: Some(vec![]),
        prompt: None,
        extra: Extra::new(),
    }]);
    p.approval_rules = Some(json!({"allow": ["Read"]}));
    profile::insert(&conn, &p).unwrap();
    assert_eq!(profile::get(&conn, "p1").unwrap().unwrap(), p);

    let mut pr = project::ProjectRow::new(
        "j1",
        "p1",
        "Test",
        "TES",
        "/r",
        "/s",
        "/w",
        "2026-11-29T09:28:45.974Z",
    );
    pr.status_scripts.insert("done".into(), json!("echo done"));
    pr.merge_approval = Some(false);
    pr.permission_mode = Some(PermissionMode::Plan);
    project::insert(&conn, &pr).unwrap();
    assert_eq!(project::get(&conn, "j1").unwrap().unwrap(), pr);

    let t = huntaway_store::sample::full_task("p1", "j1");
    task::insert(
        &conn,
        &task::TaskRow::new("t0", "p1", "Before", "2026-11-29T09:28:45.974Z"),
    )
    .unwrap();
    task::insert(&conn, &t).unwrap();
    assert_eq!(task::get(&conn, "t1").unwrap().unwrap(), t);
    assert_eq!(task::key(&t, Some("TES")), "TES-7");

    let mut pen = pen::PenRow {
        id: "n1".into(),
        profile_id: "p1".into(),
        name: "Launch".into(),
        position: 0.0,
        active: true,
        color: PenColor::Teal,
        thread_id: None,
        created_at: "2026-11-29T09:28:45.974Z".into(),
        updated_at: "2026-11-29T09:28:45.974Z".into(),
        task_count: 0,
    };
    pen::insert(&conn, &pen).unwrap();
    conn.execute("UPDATE tasks SET pen_id = 'n1' WHERE id = 't1'", [])
        .unwrap();
    pen.task_count = 1;
    assert_eq!(pen::get(&conn, "n1").unwrap().unwrap(), pen);

    task::enqueue(
        &conn,
        "t1",
        "first",
        task::MessageSource::User,
        None,
        0,
        "2026-11-29T09:28:45.974Z",
    )
    .unwrap();
    task::enqueue(
        &conn,
        "t1",
        "",
        task::MessageSource::Automation,
        Some("a1"),
        0,
        "2026-11-29T09:28:45.974Z",
    )
    .unwrap();
    task::enqueue(
        &conn,
        "t1",
        "second",
        task::MessageSource::Agent,
        None,
        2,
        "2026-11-29T09:28:45.974Z",
    )
    .unwrap();
    let queue = task::queued(&conn, "t1").unwrap();
    assert_eq!(
        task::queued_message(&queue).as_deref(),
        Some("first\n\nsecond")
    );
    task::add_steer(
        &conn,
        "t1",
        "u1",
        "r1",
        "steer",
        task::MessageSource::User,
        None,
        0,
        "x",
    )
    .unwrap();
    task::add_steer(
        &conn,
        "t1",
        "u2",
        "r1",
        "more",
        task::MessageSource::Agent,
        None,
        1,
        "x",
    )
    .unwrap();
    let steers = task::steers(&conn, "t1").unwrap();
    assert_eq!(
        steers
            .iter()
            .map(|s| (s.id.as_str(), s.seq))
            .collect::<Vec<_>>(),
        [("u1", 1), ("u2", 2)]
    );

    let s = settings::HostSettings {
        default_effort: Some(HostEffort::High),
        terminal_tools: vec![TerminalTool {
            id: "lg".into(),
            name: "lazygit".into(),
            command: "lazygit".into(),
            extra: Extra::new(),
        }],
        settings_sync: false,
        experiments: vec!["learning".into()],
        role: HostRole::Access,
        ..Default::default()
    };
    settings::set_host_settings(&conn, &s).unwrap();
    assert_eq!(settings::host_settings(&conn).unwrap(), s);
    let stored = settings::all(&conn).unwrap();
    assert_eq!(
        stored.get("settings_sync").map(String::as_str),
        Some("false")
    );
    assert_eq!(
        stored.get("experiment_learning").map(String::as_str),
        Some("true")
    );
    assert_eq!(stored.get("host_role").map(String::as_str), Some("access"));
    assert_eq!(
        stored.get("terminal_tools").map(String::as_str),
        Some(r#"[{"id":"lg","name":"lazygit","command":"lazygit"}]"#)
    );
    assert!(!stored.contains_key("default_model"));

    assert_eq!(
        settings::secret_or_make(&conn, "vapid_key", || "one".into()).unwrap(),
        "one"
    );
    assert_eq!(
        settings::secret_or_make(&conn, "vapid_key", || "two".into()).unwrap(),
        "one"
    );
}

#[test]
fn json_that_does_not_read_is_the_columns_fallback() {
    let conn = fresh();
    profile::insert(&conn, &profile::ProfileRow::new("p1", "Me", "x")).unwrap();
    task::insert(&conn, &task::TaskRow::new("t1", "p1", "T", "x")).unwrap();
    conn.execute(
        "UPDATE tasks SET todos = '[{\"text\":\"a\",\"status\":\"later\"}]', review = 'nope', labels = 'x', restack = 'odd' WHERE id = 't1'",
        [],
    )
    .unwrap();
    let t = task::get(&conn, "t1").unwrap().unwrap();
    assert!(t.todos.is_none());
    assert!(t.review.is_none());
    assert!(t.labels.is_empty());
    assert!(t.restack.is_none());

    // Written back whole, a column that didn't read keeps its text while its value is still the fallback; one given a
    // value is written.
    let mut t = t;
    t.title = "Renamed".into();
    t.todos = Some(vec![]);
    task::update(&conn, &t).unwrap();
    let columns = |sql: &str| -> (Option<String>, Option<String>, Option<String>) {
        conn.query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
    };
    let (todos, labels, review) =
        columns("SELECT todos, labels, review FROM tasks WHERE id = 't1'");
    assert_eq!(todos.unwrap(), "[]");
    assert_eq!(labels.unwrap(), "x");
    assert_eq!(review.unwrap(), "nope");
    // Given a value later, it's written.
    let mut t = task::get(&conn, "t1").unwrap().unwrap();
    t.labels = vec![DocumentLabel::Plan];
    task::update(&conn, &t).unwrap();
    let (_, labels, _) = columns("SELECT todos, labels, review FROM tasks WHERE id = 't1'");
    assert_eq!(labels.unwrap(), r#"["plan"]"#);

    // What the TypeScript host writes of a string cut in an emoji (JSON.stringify's lone surrogate) reads.
    conn.execute(
        r#"UPDATE tasks SET todos = '[{"text":"a \ud83d","status":"pending"}]' WHERE id = 't1'"#,
        [],
    )
    .unwrap();
    let t = task::get(&conn, "t1").unwrap().unwrap();
    assert_eq!(t.todos.unwrap()[0].text, "a \u{fffd}");
    assert_eq!(t.unread.keep("todos", None), None);
}

#[test]
fn projects_and_profiles_keep_json_that_does_not_read() {
    let conn = fresh();
    let mut p = profile::ProfileRow::new("p1", "Me", "x");
    profile::insert(&conn, &p).unwrap();
    let pr = project::ProjectRow::new("pr1", "p1", "Proj", "PR", "/r", "/s", "/w", "x");
    project::insert(&conn, &pr).unwrap();
    conn.execute(
        "UPDATE profiles SET reviewers = '{oops' WHERE id = 'p1'",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE projects SET former_keys = 'nope' WHERE id = 'pr1'",
        [],
    )
    .unwrap();
    p = profile::get(&conn, "p1").unwrap().unwrap();
    assert!(p.reviewers.is_none());
    p.name = "Renamed".into();
    profile::update(&conn, &p).unwrap();
    let mut pr = project::get(&conn, "pr1").unwrap().unwrap();
    assert!(pr.former_keys.is_empty());
    pr.name = "Renamed".into();
    project::update(&conn, &pr).unwrap();
    let text = |sql: &str| -> String { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(
        text("SELECT reviewers FROM profiles WHERE id = 'p1'"),
        "{oops"
    );
    assert_eq!(
        text("SELECT former_keys FROM projects WHERE id = 'pr1'"),
        "nope"
    );
}

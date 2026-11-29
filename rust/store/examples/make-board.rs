//! `cargo run -p huntaway-store --example make-board -- <data dir>`: makes the data folder's board.db with this crate
//! alone (its migrations, and a profile, a project, two tasks with every JSON column set, a pen and host settings), and
//! the identity files if they aren't there. scripts/check-ts-reads-rust.sh then has the TypeScript server read it.

use huntaway_store::datadir::DataDir;
use huntaway_store::datadir::identity::Identity;
use huntaway_store::rows::json::*;
use huntaway_store::rows::{pen, profile, project, settings, task};
use huntaway_store::{MIGRATIONS, MigrateOptions, run_migrations};

fn main() -> huntaway_store::Result<()> {
    let root = std::env::args()
        .nth(1)
        .expect("usage: make-board <data dir>");
    let data = DataDir::open(std::path::Path::new(&root))?;
    Identity::load(&data, None)?;
    let mut conn = huntaway_store::open(&data.database())?;
    let backups = data.backups();
    run_migrations(
        &mut conn,
        MIGRATIONS,
        MigrateOptions {
            backups: Some(&backups),
            ..Default::default()
        },
    )?;
    let now = "2026-11-29T09:28:45.974Z";

    let mut p = profile::ProfileRow::new("p1", "Rust", now);
    p.reviewers = Some(vec![Reviewer {
        claude_config_id: None,
        model: Some("opus".into()),
        effort: Some("high".into()),
        name: None,
        skills: Some(vec!["review".into()]),
        prompt: None,
        extra: Extra::new(),
    }]);
    profile::insert(&conn, &p)?;

    let repo = data.root.join("rust-repo");
    std::fs::create_dir_all(&repo)?;
    let dir = |name: &str| {
        data.project_dir("j1")
            .join(name)
            .to_string_lossy()
            .into_owned()
    };
    let mut pr = project::ProjectRow::new(
        "j1",
        "p1",
        "Rust",
        "RST",
        repo.to_string_lossy(),
        dir("scratch"),
        dir("worktrees"),
        now,
    );
    pr.next_number = 8;
    pr.use_worktrees = false;
    pr.status_scripts.insert("done".into(), "echo done".into());
    pr.permission_mode = Some(PermissionMode::AcceptEdits);
    project::insert(&conn, &pr)?;

    let mut t0 = task::TaskRow::new("t0", "p1", "Before", now);
    t0.project_id = Some("j1".into());
    t0.number = 1;
    task::insert(&conn, &t0)?;
    task::insert(&conn, &huntaway_store::sample::full_task("p1", "j1"))?;
    task::enqueue(
        &conn,
        "t1",
        "first",
        task::MessageSource::User,
        None,
        0,
        now,
    )?;
    task::enqueue(
        &conn,
        "t1",
        "second",
        task::MessageSource::Agent,
        None,
        1,
        now,
    )?;
    task::add_steer(
        &conn,
        "t1",
        "u1",
        "r1",
        "steer",
        task::MessageSource::Routine,
        Some("a1"),
        0,
        now,
    )?;

    pen::insert(
        &conn,
        &pen::PenRow {
            id: "n1".into(),
            profile_id: "p1".into(),
            name: "Launch".into(),
            position: 0.0,
            active: true,
            color: PenColor::Teal,
            thread_id: None,
            created_at: now.into(),
            updated_at: now.into(),
            task_count: 0,
        },
    )?;
    conn.execute("UPDATE tasks SET pen_id = 'n1' WHERE id = 't1'", [])?;

    settings::set_host_settings(
        &conn,
        &settings::HostSettings {
            default_model: Some("sonnet".into()),
            default_effort: Some(HostEffort::High),
            terminal_tools: vec![TerminalTool {
                id: "lg".into(),
                name: "lazygit".into(),
                command: "lazygit".into(),
                extra: Extra::new(),
            }],
            experiments: vec!["learning".into()],
            ..Default::default()
        },
    )?;
    println!("{}", data.database().display());
    Ok(())
}

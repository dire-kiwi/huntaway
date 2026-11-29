//! `docs/TaskDocuments.test.ts`' cases (the HE-122 one, that a run's turns don't keep the files, is the runs area's:
//! nothing there calls `follow` or `turn_ended`).

use std::sync::atomic::{AtomicI64, Ordering};

use huntaway_platform::events::Events;
use huntaway_store::rows::json::DocumentLabel as Stored;
use huntaway_store::rows::{profile, project, task};
use huntaway_threads::NoTaskEvents;

use super::*;

struct Board {
    db: Arc<Db>,
    docs: TaskDocuments,
    _dir: tempfile::TempDir,
    n: AtomicI64,
    now: Arc<AtomicI64>,
}

impl Board {
    fn new() -> Board {
        let db = Arc::new(Db::memory(Arc::new(Events::new())));
        let dir = tempfile::tempdir().unwrap();
        let threads = Arc::new(Threads::new(db.clone(), "boot", Arc::new(NoTaskEvents)));
        let now = Arc::new(AtomicI64::new(Utc::now().timestamp_millis()));
        let clock = now.clone();
        let docs =
            TaskDocuments::new(db.clone(), threads, dir.path()).with_clock(Arc::new(move || {
                DateTime::from_timestamp_millis(clock.load(Ordering::SeqCst)).unwrap()
            }));
        db.tx(|tx| -> huntaway_store::Result<()> {
            profile::insert(
                tx,
                &profile::ProfileRow::new("p", "p", "2026-01-01T00:00:00.000Z"),
            )?;
            project::insert(
                tx,
                &project::ProjectRow::new(
                    "web",
                    "p",
                    "Web",
                    "WEB",
                    "/tmp/web",
                    "/tmp/web/scratch",
                    "/tmp/web/worktrees",
                    "2026-01-01T00:00:00.000Z",
                ),
            )
        })
        .unwrap();
        Board {
            db,
            docs,
            _dir: dir,
            n: AtomicI64::new(0),
            now,
        }
    }

    fn task(&self, labels: &[Stored]) -> String {
        let n = self.n.fetch_add(1, Ordering::SeqCst) + 1;
        let id = format!("task-{n}");
        let mut row = task::TaskRow::new(&id, "p", "A task", "2026-01-01T00:00:00.000Z");
        row.project_id = Some("web".into());
        row.number = n;
        row.labels = labels.to_vec();
        self.db
            .tx(|tx| -> huntaway_store::Result<()> { task::insert(tx, &row) })
            .unwrap();
        id
    }

    fn file(&self, task: &str, label: DocumentLabel) -> PathBuf {
        self.docs.folder(task).join(document_file(label))
    }

    fn labelled(&self, task: &str) -> Vec<(String, i64, String, bool)> {
        self.db
            .read(|c| -> rusqlite::Result<_> {
                let mut st = c.prepare(
                    "SELECT label, version, content, open FROM documents WHERE task_id = ?1 ORDER BY label, version",
                )?;
                let rows = st.query_map([task], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)? == 1))
                })?;
                rows.collect()
            })
            .unwrap()
    }

    fn versions(&self, task: &str) -> Vec<(i64, String, bool)> {
        self.labelled(task)
            .into_iter()
            .map(|(_, v, c, o)| (v, c, o))
            .collect()
    }

    fn document_at(&self, task: &str) -> Option<String> {
        self.db
            .read(|c| task::get(c, task))
            .unwrap()
            .unwrap()
            .document_at
    }
}

fn set_mtime(file: &Path, secs: i64) {
    let t = UNIX_EPOCH + std::time::Duration::from_secs(secs as u64);
    let f = std::fs::File::options().write(true).open(file).unwrap();
    f.set_times(std::fs::FileTimes::new().set_modified(t).set_accessed(t))
        .unwrap();
}

/// Writes the document with a modification time of its own, as the next edit would have.
fn write(file: &Path, text: &str, secs: i64) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
    set_mtime(file, 1_000_000 + secs);
}

fn v(version: i64, content: &str, open: bool) -> (i64, String, bool) {
    (version, content.into(), open)
}

#[test]
fn a_version_follows_the_file_during_a_turn() {
    let b = Board::new();
    let d = &b.docs;
    let task = b.task(&[Stored::Diagram]);
    let file = b.file(&task, DocumentLabel::Diagram);
    assert!(file.ends_with("diagram.mmd"));
    d.follow(&task);
    d.turn_ended(&task);
    assert!(b.versions(&task).is_empty());
    write(&file, "flowchart LR\n  a", 1);
    d.follow(&task);
    write(&file, "flowchart LR\n  a --> b", 2);
    d.follow(&task);
    assert_eq!(b.versions(&task), [v(1, "flowchart LR\n  a --> b", true)]);
    assert!(b.document_at(&task).is_some());
    d.turn_ended(&task);
    assert_eq!(b.versions(&task), [v(1, "flowchart LR\n  a --> b", false)]);
    d.turn_ended(&task);
    write(&file, "flowchart LR\n  a --> c", 3);
    d.turn_ended(&task);
    assert_eq!(
        b.versions(&task),
        [
            v(1, "flowchart LR\n  a --> b", false),
            v(2, "flowchart LR\n  a --> c", false)
        ]
    );
    let code = b.task(&[]);
    write(&d.folder(&code).join("plan.html"), "<h1>Plan</h1>", 1);
    d.turn_ended(&code);
    assert!(b.versions(&code).is_empty());
}

#[test]
fn a_task_keeps_a_document_for_each_label() {
    let b = Board::new();
    let d = &b.docs;
    let task = b.task(&[Stored::Diagram, Stored::Plan]);
    let t = d.task(&task).unwrap().unwrap();
    assert_eq!(labels_of(&t), [DocumentLabel::Plan, DocumentLabel::Diagram]);
    let plan = b.file(&task, DocumentLabel::Plan);
    write(&plan, "<h1>Plan</h1>", 1);
    write(&b.file(&task, DocumentLabel::Diagram), "flowchart LR", 1);
    d.follow(&task);
    let l = |label: &str, v: i64, c: &str, o: bool| (label.to_owned(), v, c.to_owned(), o);
    assert_eq!(
        b.labelled(&task),
        [
            l("diagram", 1, "flowchart LR", true),
            l("plan", 1, "<h1>Plan</h1>", true)
        ]
    );
    d.turn_ended(&task);
    write(&plan, "<h1>Plan 2</h1>", 2);
    d.follow(&task);
    b.db.tx(|tx| -> rusqlite::Result<usize> {
        tx.execute(
            "UPDATE tasks SET labels = '[\"diagram\"]' WHERE id = ?1",
            [&task],
        )
    })
    .unwrap();
    write(&plan, "<h1>Plan 3</h1>", 3);
    d.turn_ended(&task);
    assert_eq!(
        b.labelled(&task),
        [
            l("diagram", 1, "flowchart LR", false),
            l("plan", 1, "<h1>Plan</h1>", false),
            l("plan", 2, "<h1>Plan 2</h1>", false)
        ]
    );
}

#[test]
fn a_file_over_5_mb_isnt_kept_and_the_turns_end_says_so() {
    let b = Board::new();
    let d = &b.docs;
    let task = b.task(&[Stored::Artifact]);
    write(
        &b.file(&task, DocumentLabel::Artifact),
        &"x".repeat(MAX_SIZE as usize + 1),
        1,
    );
    d.follow(&task);
    d.turn_ended(&task);
    assert!(b.versions(&task).is_empty());
    let notices: Vec<String> =
        b.db.read(|c| -> rusqlite::Result<_> {
            let mut st = c.prepare(
                "SELECT data FROM thread_items WHERE task_id = ?1 AND type = 'notice' ORDER BY pos",
            )?;
            let rows = st.query_map([&task], |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<String>>>()
        })
        .unwrap()
        .into_iter()
        .map(|d| {
            serde_json::from_str::<serde_json::Value>(&d).unwrap()["text"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        notices,
        ["artifact.html is over 5 MB, so this version isn't kept"]
    );
}

#[test]
fn tasks_document_a_version_and_the_list_of_versions() {
    let b = Board::new();
    let d = &b.docs;
    let task = b.task(&[Stored::Plan, Stored::Diagram]);
    let plan = b.file(&task, DocumentLabel::Plan);
    assert_eq!(
        d.get(&task, None, None).unwrap(),
        TaskDocument {
            label: TaskDocumentLabel::Plan,
            file: Some(plan.display().to_string()),
            versions: vec![],
            version: None,
            content: None,
            items: None
        }
    );
    write(&plan, "<h1>One</h1>", 1);
    d.turn_ended(&task);
    write(&plan, "<h1>Two</h1>", 2);
    d.follow(&task);
    let latest = d.get(&task, None, None).unwrap();
    assert_eq!(latest.version, Some(2));
    assert_eq!(latest.content.as_deref(), Some("<h1>Two</h1>"));
    assert_eq!(
        latest
            .versions
            .iter()
            .map(|v| (v.version, v.open, v.size))
            .collect::<Vec<_>>(),
        [(1, false, 12), (2, true, 12)]
    );
    assert_eq!(
        d.get(&task, Some(DocumentLabel::Plan), Some(1))
            .unwrap()
            .content
            .as_deref(),
        Some("<h1>One</h1>")
    );
    let diagram = d.get(&task, Some(DocumentLabel::Diagram), None).unwrap();
    assert_eq!(
        (diagram.label, diagram.version),
        (TaskDocumentLabel::Diagram, None)
    );
    assert!(matches!(
        d.get(&task, Some(DocumentLabel::Plan), Some(3)),
        Err(DocumentError::VersionNotFound { .. })
    ));
    assert!(matches!(
        d.get("nope", None, None),
        Err(DocumentError::TaskNotFound(_))
    ));
}

#[test]
fn a_daily_document_keeps_one_version_a_day() {
    let b = Board::new();
    let d = &b.docs;
    let task = b.task(&[]);
    let file = d.folder(&task).join("brief.html");
    let day = DateTime::parse_from_rfc3339("2026-11-12T12:00:00Z")
        .unwrap()
        .timestamp();
    b.now.store(day * 1000, Ordering::SeqCst);
    let write_at = |text: &str, secs: i64| {
        write(&file, text, 0);
        set_mtime(&file, day + secs);
    };
    let options = KeepOptions {
        end_of_turn: true,
        daily: true,
    };
    write_at("<p>one</p>", 0);
    assert!(d.keep_file(&task, "brief", &file, options));
    write_at("<p>two</p>", 60);
    assert!(d.keep_file(&task, "brief", &file, options));
    assert_eq!(b.versions(&task), [v(1, "<p>two</p>", false)]);
    b.now.fetch_add(86_400_000, Ordering::SeqCst);
    assert!(!d.keep_file(&task, "brief", &file, options));
    write_at("<p>two</p>", 86_400 + 60);
    assert!(d.keep_file(&task, "brief", &file, options));
    assert_eq!(
        b.versions(&task),
        [v(1, "<p>two</p>", false), v(2, "<p>two</p>", false)]
    );
}

#[test]
fn a_deleted_tasks_folder_goes_and_a_sweep_takes_those_whose_task_is_gone() {
    let b = Board::new();
    let d = &b.docs;
    let one = b.task(&[Stored::Plan]);
    let two = b.task(&[Stored::Plan]);
    write(&b.file(&one, DocumentLabel::Plan), "<h1>One</h1>", 1);
    write(&b.file(&two, DocumentLabel::Plan), "<h1>Two</h1>", 1);
    d.removed(&one);
    assert_eq!(
        [d.folder(&one).exists(), d.folder(&two).exists()],
        [false, true]
    );
    write(&d.folder("gone").join("plan.html"), "<h1>Gone</h1>", 1);
    d.sweep();
    assert_eq!(
        [d.folder("gone").exists(), d.folder(&two).exists()],
        [false, true]
    );
}

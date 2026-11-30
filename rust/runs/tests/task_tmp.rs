//! TaskTmp.test.ts' cases (removing the tasks' temp folders): the task's own changes (`changed`) are called as the
//! reactor calls them; the processes a removal stops are leftovers.rs'.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_runs::launch::tmp_folder;
use huntaway_runs::task_tmp::{LOCK, REMOVING, TaskTmp};

const AT: &str = "2026-11-12T00:00:00.000Z";

struct Fixture {
    db: Arc<Db>,
    data: PathBuf,
    _dir: tempfile::TempDir,
}

fn fixture() -> (Fixture, TaskTmp) {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let db = Arc::new(Db::memory(Arc::new(Events::new())));
    let tmp = TaskTmp::new(
        db.clone(),
        dir.path(),
        Some(&dir.path().join("root")),
        &data,
    );
    (
        Fixture {
            db,
            data,
            _dir: dir,
        },
        tmp,
    )
}

impl Fixture {
    /// A task in progress (a profile "p" made once).
    fn new_task(&self) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.db
            .tx(|tx| {
                tx.execute(
                    "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ?1)",
                    [AT],
                )?;
                tx.execute(
                    "INSERT INTO tasks (id, profile_id, title, status, last_activity_at, created_at, updated_at)
                     VALUES (?1, 'p', 'A task', 'in_progress', ?2, ?2, ?2)",
                    [id.as_str(), AT],
                )?;
                Ok::<_, rusqlite::Error>(())
            })
            .unwrap();
        id
    }

    fn set(&self, id: &str, status: Option<&str>, running: Option<bool>) {
        self.db
            .tx(|tx| {
                if let Some(s) = status {
                    tx.execute("UPDATE tasks SET status = ?1 WHERE id = ?2", [s, id])?;
                }
                if let Some(r) = running {
                    tx.execute(
                        "UPDATE tasks SET running = ?1 WHERE id = ?2",
                        rusqlite::params![i64::from(r), id],
                    )?;
                }
                Ok::<_, rusqlite::Error>(())
            })
            .unwrap();
    }
}

fn entries(dir: &str) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

fn exists(p: &str) -> bool {
    Path::new(p).exists()
}

#[tokio::test]
async fn the_folder_goes_once_the_task_is_done_and_idle() {
    let (f, tmp) = fixture();
    let tmp = Arc::new(tmp);
    let t = f.new_task();
    let d = tmp.ensure(&t).unwrap();
    std::fs::create_dir_all(format!("{d}/ia-test-1/repo")).unwrap();
    std::fs::write(format!("{d}/ia-test-1/repo/x"), "x").unwrap();
    // Not while the agent still runs, though the task is done.
    f.set(&t, Some("done"), Some(true));
    tmp.changed(&t, true, None, true);
    tmp.idle().await;
    assert!(exists(&d));
    assert_eq!(tmp.sweep().await, 0);
    // Its run ending takes it.
    f.set(&t, None, Some(false));
    tmp.changed(&t, true, None, true);
    tmp.idle().await;
    assert_eq!(entries(&tmp.root), Vec::<String>::new());
    // It's set up again if the agent runs again; a change while it's open leaves it.
    f.set(&t, Some("in_progress"), None);
    assert_eq!(tmp.ensure(&t), Some(d.clone()));
    tmp.changed(&t, true, None, false);
    tmp.idle().await;
    assert!(exists(&d));
}

#[tokio::test]
async fn a_review_threads_run_ending_takes_its_tasks_folder() {
    let (f, tmp) = fixture();
    let tmp = Arc::new(tmp);
    let t = f.new_task();
    let r = uuid::Uuid::new_v4().to_string();
    f.db.tx(|tx| {
        tx.execute(
            "INSERT INTO tasks (id, profile_id, kind, parent_id, title, status, running, last_activity_at, created_at, updated_at)
             VALUES (?1, 'p', 'review', ?2, 'Review', 'in_progress', 1, ?3, ?3, ?3)",
            [r.as_str(), t.as_str(), AT],
        )?;
        Ok::<_, rusqlite::Error>(())
    })
    .unwrap();
    // A review thread uses its task's folder.
    let d = tmp.ensure(&t).unwrap();
    assert_eq!(d, tmp.dir(&t));
    f.set(&t, Some("done"), None);
    // Its reviewer still works in it.
    assert_eq!(tmp.sweep().await, 0);
    f.set(&r, None, Some(false));
    tmp.changed(&r, false, Some(&t), false);
    tmp.idle().await;
    assert!(!exists(&d));
}

#[tokio::test]
async fn a_sweep_takes_done_and_deleted_tasks_folders() {
    let (f, tmp) = fixture();
    let (open, done) = (f.new_task(), f.new_task());
    let (open_dir, done_dir) = (tmp.ensure(&open).unwrap(), tmp.ensure(&done).unwrap());
    // Done while the server was down, so nothing saw it change.
    f.set(&done, Some("done"), None);
    let deleted = format!(
        "{}/{}",
        tmp.root,
        tmp_folder(&uuid::Uuid::new_v4().to_string())
    );
    std::fs::create_dir_all(&deleted).unwrap();
    let unfinished = format!("{}/{REMOVING}x-1", tmp.root);
    std::fs::create_dir_all(format!("{unfinished}/y")).unwrap();
    assert_eq!(tmp.sweep().await, 2);
    assert_eq!(
        [
            exists(&open_dir),
            exists(&done_dir),
            exists(&deleted),
            exists(&unfinished)
        ],
        [true, false, false, false]
    );
}

#[tokio::test]
async fn only_folders_named_like_tasks_are_swept() {
    let (f, tmp) = fixture();
    tmp.ensure(&f.new_task()).unwrap();
    let elsewhere = f.data.join("elsewhere");
    std::fs::create_dir_all(elsewhere.join("docs")).unwrap();
    std::fs::write(elsewhere.join("docs/important.txt"), "x").unwrap();
    std::fs::create_dir(format!("{}/notes", tmp.root)).unwrap();
    std::os::unix::fs::symlink(
        &elsewhere,
        format!(
            "{}/{}",
            tmp.root,
            tmp_folder(&uuid::Uuid::new_v4().to_string())
        ),
    )
    .unwrap();
    assert_eq!(tmp.sweep().await, 0);
    assert!(Path::new(&format!("{}/notes", tmp.root)).is_dir());
    assert!(elsewhere.join("docs/important.txt").exists());
}

#[tokio::test]
async fn nothing_is_removed_through_a_root_that_isnt_ours_alone() {
    let (f, tmp) = fixture();
    let t = f.new_task();
    f.set(&t, Some("done"), None);
    // Someone left a link where the root goes, to a folder with a done task's name in it.
    let elsewhere = f.data.join("elsewhere");
    for d in [
        tmp_folder(&t),
        tmp_folder(&uuid::Uuid::new_v4().to_string()),
        format!("{REMOVING}x"),
        "docs".to_owned(),
    ] {
        std::fs::create_dir_all(elsewhere.join(&d)).unwrap();
        std::fs::write(elsewhere.join(&d).join("important.txt"), "x").unwrap();
    }
    let count = || std::fs::read_dir(&elsewhere).unwrap().count();
    std::os::unix::fs::symlink(&elsewhere, &tmp.root).unwrap();
    assert_eq!(tmp.sweep().await, 0);
    assert!(!tmp.remove(&tmp_folder(&t)).await);
    assert_eq!(count(), 4);
    assert_eq!(tmp.ensure(&f.new_task()), None);
    // Nor through a root others can write to.
    std::fs::remove_file(&tmp.root).unwrap();
    std::fs::rename(&elsewhere, &tmp.root).unwrap();
    std::fs::set_permissions(&tmp.root, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(tmp.sweep().await, 0);
    assert_eq!(entries(&tmp.root).len(), 4);
    assert_eq!(tmp.ensure(&f.new_task()), None);
    // Once it's ours alone, the done task's folder goes, and the one of a task that isn't there.
    std::fs::set_permissions(&tmp.root, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(tmp.sweep().await, 2);
    assert!(exists(&format!("{}/docs/important.txt", tmp.root)));
}

#[tokio::test]
async fn a_run_starting_as_the_folder_goes_keeps_its_own() {
    // Once the removal has found the task idle, a run starts: it's registered, then sets up its folder (as a launch
    // does, under `LOCK`) and writes in it. It waits for the removal's lock, so it gets a new folder rather than one
    // about to go.
    let (f, tmp) = fixture();
    let t = f.new_task();
    let (started_tx, started_rx) = std::sync::mpsc::channel::<String>();
    let start = std::sync::Mutex::new(Some((f.db.clone(), t.clone(), tmp.dir(&t), started_tx)));
    let tmp = tmp.on_removable(Arc::new(move || {
        let Some((db, id, dir, started)) = start.lock().unwrap().take() else {
            return;
        };
        std::thread::spawn(move || {
            db.tx(|tx| {
                tx.execute("UPDATE tasks SET running = 1 WHERE id = ?1", [&id])?;
                Ok::<_, rusqlite::Error>(())
            })
            .unwrap();
            let held = LOCK.lock().unwrap();
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(format!("{dir}/work"), "x").unwrap();
            drop(held);
            started.send(dir).unwrap();
        });
    }));
    tmp.ensure(&t).unwrap();
    f.set(&t, Some("done"), None);
    assert_eq!(tmp.sweep().await, 1);
    let d = tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    assert_eq!(d, tmp.dir(&t));
    assert!(exists(&format!("{d}/work")));
    // And with it running, the folder stays.
    assert_eq!(tmp.sweep().await, 0);
    assert!(exists(&format!("{d}/work")));
}

#[tokio::test]
async fn deleting_a_task_takes_its_folder() {
    let (f, tmp) = fixture();
    let tmp = Arc::new(tmp);
    let (kept, gone) = (f.new_task(), f.new_task());
    let (kept_dir, gone_dir) = (tmp.ensure(&kept).unwrap(), tmp.ensure(&gone).unwrap());
    std::fs::write(format!("{gone_dir}/x"), "x").unwrap();
    f.db.tx(|tx| {
        tx.execute("DELETE FROM tasks WHERE id = ?1", [&gone])?;
        Ok::<_, rusqlite::Error>(())
    })
    .unwrap();
    tmp.deleted(&gone);
    tmp.idle().await;
    assert!(exists(&kept_dir) && !exists(&gone_dir));
    assert_eq!(entries(&tmp.root).len(), 1);
}

#[tokio::test]
async fn folders_without_write_permission_are_removed_too() {
    let (f, tmp) = fixture();
    let t = f.new_task();
    let d = tmp.ensure(&t).unwrap();
    std::fs::create_dir_all(format!("{d}/mod/pkg")).unwrap();
    std::fs::write(format!("{d}/mod/pkg/f"), "x").unwrap();
    for p in ["mod/pkg", "mod"] {
        std::fs::set_permissions(format!("{d}/{p}"), std::fs::Permissions::from_mode(0o555))
            .unwrap();
    }
    f.set(&t, Some("done"), None);
    assert_eq!(tmp.sweep().await, 1);
    assert_eq!(entries(&tmp.root), Vec::<String>::new());
}

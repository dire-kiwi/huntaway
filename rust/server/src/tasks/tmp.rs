//! Each task's own temp folder (docs/plan/05-tasks.md): made for its runs, and removed with what still runs from it once
//! the task is done.

use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use rusqlite::Connection;

use super::leftovers::{self, Scope};
use crate::app::{App, Inner};
use crate::contract::types::{Status, Task, TaskKind};
use crate::error::Res;
use crate::platform::config::Config;
use crate::platform::text::uuid;
use crate::{info, warn};

const SWEEP: Duration = Duration::from_secs(600);
const REMOVING: &str = ".removing-";
const NAME: usize = 12;
const DISK: &str = "/var/tmp";

/// Making a folder and taking one away don't cross.
static ONE: Mutex<()> = Mutex::new(());

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3))
}
/// Whether files in a folder are held in memory, by the text of `/proc/self/mounts`.
fn in_memory(mounts: &str, dir: &str) -> bool {
    let (mut at, mut kind) = ("", "");
    for line in mounts.lines() {
        let mut fields = line.split(' ').skip(1);
        if let (Some(on), Some(of)) = (fields.next(), fields.next())
            && on.len() >= at.len()
            && Path::new(dir).starts_with(on)
        {
            (at, kind) = (on, of);
        }
    }
    matches!(kind, "tmpfs" | "ramfs")
}
/// Whether `/tmp` is in memory here and `/var/tmp`, which this user can write to, isn't.
static ON_DISK: LazyLock<bool> = LazyLock::new(|| {
    let (Ok(mounts), Ok(disk)) = (std::fs::read_to_string("/proc/self/mounts"), std::fs::canonicalize(DISK)) else { return false };
    // SAFETY: the path is a C string.
    let writable = unsafe { libc::access(c"/var/tmp".as_ptr(), libc::W_OK) } == 0;
    writable && in_memory(&mounts, "/tmp") && !in_memory(&mounts, &disk.to_string_lossy())
});

fn root_in(temp: &str, data: &str) -> String {
    format!("{}/ha-{:08x}", if temp == "/" { "" } else { temp }, fnv1a(data.as_bytes()) & 0xffff_ffff)
}
/// Where the tasks' folders are: on disk when `/tmp` is in memory, though a `$TMPDIR` that names another folder is kept.
/// After the first come folders made before they moved to disk: nothing new goes there, and they go as their tasks finish.
fn roots(config: &Config, data: &str, on_disk: bool) -> Vec<String> {
    let old = root_in(&config.tmp_dir, data);
    let now = match &config.task_tmp_root {
        Some(root) => root.clone(),
        None if on_disk && config.tmp_dir == "/tmp" => root_in(DISK, data),
        None => return vec![old],
    };
    vec![now, old]
}
fn roots_of(app: &Inner) -> Vec<String> {
    roots(&app.config, &app.dir.text(), *ON_DISK)
}
fn root_of(app: &Inner) -> String {
    roots_of(app).swap_remove(0)
}

fn folder(id: &str) -> String {
    id.chars().filter(char::is_ascii_alphanumeric).take(NAME).collect()
}
/// Whose folder it is: a review's is its task's.
fn owner(task: &Task) -> &str {
    if task.kind == TaskKind::Review { task.parent_id.as_deref().unwrap_or(&task.id) } else { &task.id }
}
pub fn dir(app: &Inner, task: &Task) -> String {
    format!("{}/{}", root_of(app), folder(owner(task)))
}
/// Every folder it may have: its own, and one from before they moved.
pub fn dirs(app: &Inner, task: &Task) -> Vec<String> {
    roots_of(app).iter().map(|root| format!("{root}/{}", folder(owner(task)))).collect()
}

/// Nothing is made in or removed from a root that another user could have put there.
fn check_root(root: &str) -> Result<(), String> {
    let m = std::fs::symlink_metadata(root).map_err(|e| e.to_string())?;
    // SAFETY: geteuid has no conditions and can't fail.
    if m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0 {
        return Ok(());
    }
    Err(format!("{root} isn't a folder of this user's that only they can write to"))
}
fn make(path: &str) -> Result<(), String> {
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path).map_err(|e| e.to_string())
}

/// The task's folder, made when it isn't there; nothing when it can't be.
pub fn ensure(app: &Inner, task: &Task) -> Option<String> {
    let (root, dir) = (root_of(app), dir(app, task));
    let _one = ONE.lock();
    match make(&root).and_then(|()| check_root(&root)).and_then(|()| make(&dir)) {
        Ok(()) => Some(dir),
        Err(why) => {
            warn!("task-tmp", "task {}: couldn't set up the task's temp folder {dir}: {why}", task.id);
            None
        }
    }
}

/// The tasks a folder is of: whether each is over, and its worktree.
fn tasks_of(c: &Connection, name: &str) -> Res<Vec<(bool, Option<String>)>> {
    let mut q = c.prepare_cached(
        "SELECT t.status = 'done' AND t.running = 0
             AND NOT EXISTS (SELECT 1 FROM tasks r WHERE r.parent_id = t.id AND r.kind = 'review' AND r.running = 1), t.worktree_path
         FROM tasks t WHERE t.kind != 'review' AND substr(replace(t.id, '-', ''), 1, 12) = ?",
    )?;
    let rows = q.query_map([name], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}
fn is_over(app: &Inner, name: &str) -> bool {
    app.read(|t| tasks_of(t, name)).map(|all| all.iter().all(|(over, _)| *over)).unwrap_or(false)
}

/// Takes the folder out of the way, unless a task still needs it; where it is then, and what it was called.
fn take(app: &Inner, root: &str, name: &str) -> Option<(String, Vec<String>)> {
    let from = format!("{root}/{name}");
    let _one = ONE.lock();
    if !std::fs::symlink_metadata(&from).is_ok_and(|m| m.is_dir()) {
        return None;
    }
    if let Err(why) = check_root(root) {
        warn!("task-tmp", "not removing anything from the tasks' temp folders: {why}");
        return None;
    }
    if !is_over(app, name) {
        return None;
    }
    let (was, away) = (leftovers::variants(&from), format!("{root}/{REMOVING}{name}-{}", uuid()));
    std::fs::rename(&from, &away).ok().map(|()| (away, was))
}
fn make_writable(dir: &Path) {
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
        make_writable(&e.path());
    }
}
fn remove_all(dir: &str) -> std::io::Result<()> {
    std::fs::remove_dir_all(dir).or_else(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            return Ok(());
        }
        make_writable(Path::new(dir));
        std::fs::remove_dir_all(dir)
    })
}
fn scope(app: &Inner, tmp: Vec<String>, worktrees: Vec<String>) -> Scope {
    Scope { tmp, worktrees, data_dir: app.dir.text(), tmp_roots: roots_of(app) }
}

async fn remove(app: &Inner, root: &str, name: &str) -> bool {
    let Some((away, mut tmp)) = take(app, root, name) else { return false };
    let worktrees = app.read(|t| tasks_of(t, name)).unwrap_or_default().into_iter().filter_map(|(_, w)| w).collect();
    tmp.push(away.clone());
    leftovers::stop_task(&scope(app, tmp, worktrees), &format!("folder {name}")).await;
    match tokio::task::spawn_blocking(move || remove_all(&away)).await {
        Ok(Ok(())) => info!("task-tmp", "folder {name}: removed a task's temp folder"),
        Ok(Err(e)) => warn!("task-tmp", "folder {name}: removing a task's temp folder: {e}"),
        Err(e) => warn!("task-tmp", "folder {name}: {e}"),
    }
    true
}
fn remove_later(app: &App, name: String) {
    let app = app.clone();
    tokio::spawn(async move {
        for root in roots_of(&app) {
            remove(&app, &root, &name).await;
        }
    });
}

/// A task moved, or a run of its ended: its folder goes once it is over.
pub fn changed(app: &App, task: &Task) {
    if task.kind != TaskKind::Task || task.status == Status::Done {
        remove_later(app, folder(owner(task)));
    }
}
pub fn deleted(app: &App, id: &str) {
    remove_later(app, folder(id));
}
/// Stops what a task left running in its worktree.
pub async fn stop_in(app: &Inner, task: &Task, worktree: &str) {
    leftovers::stop_task(&scope(app, dirs(app, task), vec![worktree.to_owned()]), &format!("task {}", task.id)).await;
}

/// Stops what tasks that are over left running, whose folders are gone.
async fn stop_orphans(app: &Inner) {
    let bases = roots_of(app);
    let roots: Vec<String> = bases.iter().flat_map(|root| leftovers::variants(root)).collect();
    let Ok(procs) = leftovers::list().await else { return };
    for name in leftovers::folders_in(&procs, &roots) {
        if !bases.iter().any(|root| Path::new(&format!("{root}/{name}")).exists()) && is_over(app, &name) {
            let tmp = roots.iter().map(|r| format!("{r}/{name}")).collect();
            leftovers::stop_task(&scope(app, tmp, vec![]), &format!("folder {name} (gone)")).await;
        }
    }
}
async fn sweep(app: &Inner) -> usize {
    let mut n = 0;
    for root in roots_of(app).into_iter().filter(|root| Path::new(root).exists()) {
        if let Err(why) = check_root(&root) {
            warn!("task-tmp", "not sweeping the tasks' temp folders: {why}");
            continue;
        }
        for e in std::fs::read_dir(&root).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(REMOVING) {
                let _ = remove_all(&format!("{root}/{name}"));
            } else if name.len() == NAME && name.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) && remove(app, &root, &name).await {
                n += 1;
            }
        }
    }
    stop_orphans(app).await;
    n
}
pub async fn sweeping(app: App) -> Res<()> {
    loop {
        let n = sweep(&app).await;
        if n > 0 {
            info!("task-tmp", "removed {n} done or deleted tasks' temp folders");
        }
        tokio::time::sleep(SWEEP).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::row::Rows;
    use crate::testing::board;

    #[test]
    fn a_boards_root_is_named_after_its_data_folder() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        let config = Config { tmp_dir: "/tmp".into(), ..Config::default() };
        let [here, other] = ["/data", "/other"].map(|data| roots(&config, data, false));
        assert!(here[0].starts_with("/tmp/ha-") && here.len() == 1 && here != other);
        let moved = roots(&config, "/data", true);
        assert_eq!(moved, [format!("/var{}", here[0]), here[0].clone()]);
        let own = Config { tmp_dir: "/scratch".into(), ..Config::default() };
        assert!(roots(&own, "/data", true)[0].starts_with("/scratch/ha-"));
    }

    #[test]
    fn a_folder_is_in_memory_by_the_mount_it_is_on() {
        let arch = "/dev/mapper/root / btrfs rw 0 0\ntmpfs /tmp tmpfs rw,nosuid,nodev 0 0\ntmpfs /run tmpfs rw 0 0\n";
        assert_eq!(["/tmp", "/tmp/x", "/var/tmp", "/tmpx"].map(|dir| in_memory(arch, dir)), [true, true, false, false]);
        assert!(in_memory("tmpfs / tmpfs rw 0 0\n", "/var/tmp"));
        assert!(!in_memory(&format!("{arch}/dev/sdb1 /tmp ext4 rw 0 0\n"), "/tmp") && !in_memory("", "/tmp"));
    }

    #[tokio::test]
    async fn folders_from_before_they_moved_go_as_their_tasks_finish() {
        let mut dir = None;
        let b = crate::testing::board_with(|c| {
            let old = c.task_tmp_root.clone().unwrap().replace("/task-tmp", "/old");
            std::fs::create_dir_all(&old).unwrap();
            c.tmp_dir.clone_from(&old);
            dir = Some(old);
        })
        .await;
        let (open, done) = ("0123456789ab-cdef", "ba9876543210-cdef");
        let old = roots_of(&b).pop().unwrap();
        assert!(old.starts_with(&dir.unwrap()));
        for id in [open, done] {
            b.thread(id);
            make(&format!("{old}/{}", folder(id))).unwrap();
        }
        b.tx(|t| t.run("UPDATE tasks SET status = 'done' WHERE id = ?", [done])).unwrap();
        assert_eq!(sweep(&b).await, 1);
        let left: Vec<_> = std::fs::read_dir(&old).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["0123456789ab"]);
        let task = b.read(|t| crate::tasks::repo::need(t, open)).unwrap();
        assert!(ensure(&b, &task).unwrap().starts_with(&root_of(&b)) && !root_of(&b).starts_with(&old));
    }

    #[tokio::test]
    async fn a_folder_stays_while_its_task_is_at_work_and_goes_when_it_is_done() {
        let b = board().await;
        let id = "0123456789ab-cdef";
        b.thread(id);
        let task = b.read(|t| crate::tasks::repo::need(t, id)).unwrap();
        let dir = ensure(&b, &task).unwrap();
        assert!(dir.ends_with("/0123456789ab") && Path::new(&dir).is_dir());
        assert_eq!(sweep(&b).await, 0);
        b.tx(|t| t.run("UPDATE tasks SET status = 'done' WHERE id = ?", [id])).unwrap();
        assert_eq!(sweep(&b).await, 1);
        assert!(!Path::new(&dir).exists());
    }
}

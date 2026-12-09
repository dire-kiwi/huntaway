//! Removing the tasks' temp folders (apps/server/src/tasks/TaskTmp.ts; `TaskTmp.ensure`, which makes one, is
//! [`crate::launch::LaunchFacts::task_tmp`]). Each task's agents get a temp folder of their own,
//! `<system temp>/ha-<data dir's hash>/<start of the task id>` (a review thread uses its task's), so what they leave in
//! it (test servers' data, build output, logs, browsers' profiles) goes with the task rather than piling up in /tmp.
//!
//! A task's folder is removed as soon as the task is done and no agent works in it (its own or a reviewer), or when its
//! run ends if the task went to Done while it ran ([`TaskTmp::changed`]), and when the task is deleted
//! ([`TaskTmp::deleted`]); and every [`SWEEP`], the folders of tasks that are done or deleted (e.g. while the server was
//! down). It's set up again if the task's agent runs again. Each data dir has its own root, so a server only ever
//! removes its own tasks' folders.
//!
//! Nothing is removed unless the root is a folder (not a link) of this user's that nobody else can write to, and only
//! folders in it named like a task id (or being removed) are. Whether a folder can go is decided, and the folder renamed
//! away, under one lock ([`LOCK`]), which `ensure` takes too: as a run is registered (`tasks.running`) before it sets up
//! its folder, a run starting meanwhile either keeps the folder or gets a new one.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use huntaway_platform::db::Db;
use tokio::sync::Notify;

use crate::launch::{tmp_folder, tmp_root_in};
use crate::leftovers::{LeftoverScope, Leftovers, folders_in};

/// How often the folders of done and deleted tasks are looked for.
pub const SWEEP: Duration = Duration::from_secs(10 * 60);

/// Prefix of a folder being removed: renamed first, so a run starting meanwhile gets a new one.
pub const REMOVING: &str = ".removing-";

/// The lock under which a folder is found removable and renamed away, and under which `ensure` makes one.
pub static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The task whose folder a task's agent uses: a review thread's is the task it reviews (`owner`).
pub fn owner<'a>(id: &'a str, review_of: Option<&'a str>) -> &'a str {
    review_of.unwrap_or(id)
}

/// Whether a root entry's name is one of ours: named after a task (see `tmp_folder`) or being removed.
fn ours_by_name(name: &str) -> bool {
    name.starts_with(REMOVING)
        || (name.len() == 12 && name.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')))
}

/// A task that shares a folder: whether it's done and whether an agent works in it (its own, or a reviewer's).
#[derive(Debug, Clone)]
struct FolderTask {
    status: String,
    running: bool,
    reviewing: bool,
    worktree_path: Option<String>,
}

/// For a test: runs once a folder is found removable, before it's renamed away, with the lock held.
pub type OnRemovable = Arc<dyn Fn() + Send + Sync>;

pub struct TaskTmp {
    /// The folder all of this server's tasks' temp folders are in.
    pub root: String,
    data_dir: String,
    db: Arc<Db>,
    leftovers: Leftovers,
    /// Removals started in the background and not finished, and what `idle` waits on.
    pending: AtomicUsize,
    settled: Notify,
    on_removable: Option<OnRemovable>,
}

impl TaskTmp {
    /// The folders of data dir `data_dir`, in `task_tmp_root` if given, else in `tmp_dir`'s `ha-<hash>`.
    pub fn new(
        db: Arc<Db>,
        tmp_dir: &Path,
        task_tmp_root: Option<&Path>,
        data_dir: &Path,
    ) -> TaskTmp {
        let data = data_dir.to_string_lossy().into_owned();
        let root = match task_tmp_root {
            Some(r) => r.to_string_lossy().into_owned(),
            None => tmp_root_in(&tmp_dir.to_string_lossy(), &data),
        };
        TaskTmp {
            root,
            data_dir: data,
            db,
            leftovers: Leftovers::new(),
            pending: AtomicUsize::new(0),
            settled: Notify::new(),
            on_removable: None,
        }
    }

    /// With `hook` run once a folder is found removable (tests).
    pub fn on_removable(mut self, hook: OnRemovable) -> TaskTmp {
        self.on_removable = Some(hook);
        self
    }

    /// The board's data dir: its server and its runs' shims are never stopped.
    pub fn data_dir(&self) -> &str {
        &self.data_dir
    }

    /// Task `owner`'s folder (made or not).
    pub fn dir(&self, owner: &str) -> String {
        format!("{}/{}", self.root, tmp_folder(owner))
    }

    /// `TaskTmp.ensure`: make task `owner`'s folder (readable only by this user) and return it. None, with a warning
    /// logged, if it can't be: the agent then uses the system's temp folder. (A launch makes it with
    /// [`crate::launch::LaunchFacts::task_tmp`], under the same lock.)
    pub fn ensure(&self, owner: &str) -> Option<String> {
        use std::os::unix::fs::DirBuilderExt;
        let d = self.dir(owner);
        let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let made = (|| -> Result<(), String> {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&self.root)
                .map_err(|e| e.to_string())?;
            if let Some(problem) = self.root_problem() {
                return Err(problem);
            }
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&d)
                .map_err(|e| e.to_string())
        })();
        match made {
            Ok(()) => Some(d),
            Err(reason) => {
                tracing::warn!(
                    module = "task-tmp",
                    "task {owner}: couldn't set up the task's temp folder {d}: {reason}"
                );
                None
            }
        }
    }

    /// In a temp folder others can write to, the root must be a folder of this user's, not a link someone left there
    /// (to make us write to or empty another folder), and no one else may write to it.
    fn root_problem(&self) -> Option<String> {
        match std::fs::symlink_metadata(&self.root) {
            Err(e) => Some(e.to_string()),
            Ok(m) => {
                // SAFETY: geteuid has no preconditions.
                let me = unsafe { libc::geteuid() };
                (!m.is_dir() || m.uid() != me || m.permissions().mode() & 0o022 != 0).then(|| {
                    format!(
                        "{} isn't a folder of this user's that only they can write to",
                        self.root
                    )
                })
            }
        }
    }

    /// The tasks whose folder is `name`: usually one, none once it's deleted.
    fn tasks_of(&self, name: &str) -> Result<Vec<FolderTask>, rusqlite::Error> {
        self.db.read(|c| {
            let mut st = c.prepare(
                "SELECT t.status, t.running, t.worktree_path,
                    EXISTS (SELECT 1 FROM tasks r WHERE r.parent_id = t.id AND r.kind = 'review' AND r.running = 1)
                  FROM tasks t WHERE t.kind != 'review' AND substr(replace(t.id, '-', ''), 1, 12) = ?1",
            )?;
            let rows = st.query_map([name], |r| {
                Ok(FolderTask {
                    status: r.get(0)?,
                    running: r.get::<_, i64>(1)? != 0,
                    worktree_path: r.get(2)?,
                    reviewing: r.get::<_, i64>(3)? != 0,
                })
            })?;
            rows.collect()
        })
    }

    /// Whether folder `name` can go: its tasks are done (or deleted) and no agent works in them.
    fn removable(&self, name: &str) -> bool {
        match self.tasks_of(name) {
            Ok(tasks) => tasks
                .iter()
                .all(|t| t.status == "done" && !t.running && !t.reviewing),
            Err(e) => {
                tracing::warn!(
                    module = "task-tmp",
                    "folder {name}: reading the tasks of a temp folder: {e}"
                );
                false
            }
        }
    }

    /// Rename folder `name` away, if it can go, under the lock: a run that starts later sets up a new one. Where it
    /// went, and where it was (by the root's path and its real path, as processes started in it name it).
    fn take(&self, name: &str) -> Option<(String, Vec<String>)> {
        let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(problem) = self.root_problem() {
            tracing::warn!(
                module = "task-tmp",
                "not removing anything from the tasks' temp folders: {problem}"
            );
            return None;
        }
        let from = format!("{}/{name}", self.root);
        let is_dir = std::fs::symlink_metadata(&from).is_ok_and(|m| m.is_dir());
        // Gone already (another removal got there first), or not one of ours?
        if !is_dir || !self.removable(name) {
            return None;
        }
        if let Some(hook) = &self.on_removable {
            hook();
        }
        let away = format!("{}/{REMOVING}{name}-{}", self.root, uuid::Uuid::new_v4());
        let was = self.leftovers.variants(&from);
        std::fs::rename(&from, &away).ok()?;
        Some((away, was))
    }

    /// Remove folder `name` if it can go, stopping what the task left running first. Whether it went.
    pub async fn remove(&self, name: &str) -> bool {
        let Some((away, from)) = self.take(name) else {
            return false;
        };
        // The test servers its agents left running (and their agents), which would run on with their data gone. Also
        // by where the folder went: a server started in it with a relative `--data-dir` names it by its working
        // directory, which moved.
        let worktrees = self
            .tasks_of(name)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| t.worktree_path)
            .collect();
        let mut tmp = from;
        tmp.push(away.clone());
        let scope = LeftoverScope {
            tmp,
            worktrees,
            data_dir: self.data_dir.clone(),
            tmp_root: Some(self.root.clone()),
        };
        self.leftovers
            .stop_task(&scope, &format!("folder {name}"), None)
            .await;
        let gone = away.clone();
        match tokio::task::spawn_blocking(move || remove_all(Path::new(&gone))).await {
            Ok(Ok(())) => tracing::info!(
                module = "task-tmp",
                "folder {name}: removed a task's temp folder"
            ),
            Ok(Err(e)) => tracing::warn!(
                module = "task-tmp",
                "folder {name}: removing a task's temp folder: {e}"
            ),
            Err(e) => tracing::warn!(
                module = "task-tmp",
                "folder {name}: removing a task's temp folder: {e}"
            ),
        }
        true
    }

    /// Runs `remove(name)` in the background (`idle` waits for it).
    fn remove_later(self: &Arc<Self>, name: String) {
        self.pending.fetch_add(1, Ordering::SeqCst);
        let me = self.clone();
        tokio::spawn(async move {
            me.remove(&name).await;
            if me.pending.fetch_sub(1, Ordering::SeqCst) == 1 {
                me.settled.notify_waiters();
            }
        });
    }

    /// A task's status or running state changed (`kind_task`: a task, not a review thread; `review_of`: the task a
    /// review thread reviews): once it's done and its agents have stopped, its folder goes, in the background. A review
    /// thread's change may be the last of the task's agents stopping. Returns at once.
    pub fn changed(
        self: &Arc<Self>,
        id: &str,
        kind_task: bool,
        review_of: Option<&str>,
        done: bool,
    ) {
        if kind_task && !done {
            return;
        }
        let name = tmp_folder(owner(id, review_of));
        if !Path::new(&format!("{}/{name}", self.root)).exists() {
            return;
        }
        self.remove_later(name);
    }

    /// Task `id` has been deleted (with its agents stopped): its folder goes, in the background.
    pub fn deleted(self: &Arc<Self>, id: &str) {
        self.remove_later(tmp_folder(id));
    }

    /// Waits until the removals `changed` and `deleted` started have finished: what tests wait on.
    pub async fn idle(&self) {
        loop {
            let settled = self.settled.notified();
            if self.pending.load(Ordering::SeqCst) == 0 {
                return;
            }
            settled.await;
        }
    }

    /// Stop the test servers (and their agents) whose data dirs are in folders of done or deleted tasks that have gone
    /// already: removed by a server from before it stopped them first, or by hand. Those whose folder is still there
    /// are stopped as it's removed.
    async fn stop_orphans(&self) {
        let roots = self.leftovers.variants(&self.root);
        let Some(procs) = self.leftovers.list().await else {
            return;
        };
        for name in folders_in(&procs, &roots) {
            if Path::new(&format!("{}/{name}", self.root)).exists() {
                continue;
            }
            let Ok(tasks) = self.tasks_of(&name) else {
                continue;
            };
            if !tasks.iter().all(|t| t.status == "done" && !t.running) {
                continue;
            }
            let scope = LeftoverScope {
                tmp: roots.iter().map(|r| format!("{r}/{name}")).collect(),
                worktrees: vec![],
                data_dir: self.data_dir.clone(),
                tmp_root: Some(self.root.clone()),
            };
            // Listed again for each folder: stopping the last one's may have taken seconds, in which pids are reused.
            self.leftovers
                .stop_task(&scope, &format!("folder {name} (gone)"), None)
                .await;
        }
    }

    /// Remove the folders of tasks that are done (with no agent working in them) or deleted, and any a removal didn't
    /// finish. How many went.
    pub async fn sweep(&self) -> usize {
        let mut n = 0;
        // With the whole root gone (removed by hand), there's nothing to remove, but what ran in its folders may still
        // run.
        if Path::new(&self.root).exists() {
            if let Some(problem) = self.root_problem() {
                tracing::warn!(
                    module = "task-tmp",
                    "not sweeping the tasks' temp folders: {problem}"
                );
                return 0;
            }
            let Ok(entries) = std::fs::read_dir(&self.root) else {
                return 0;
            };
            let mut names: Vec<String> = entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| ours_by_name(n))
                .collect();
            names.sort();
            for name in names {
                if name.starts_with(REMOVING) {
                    let path = format!("{}/{name}", self.root);
                    let _ = tokio::task::spawn_blocking(move || remove_all(Path::new(&path))).await;
                } else if self.remove(&name).await {
                    n += 1;
                }
            }
        }
        self.stop_orphans().await;
        n
    }

    /// The sweeper (docs/plan/06-server.md, Startup step 4): now, then every [`SWEEP`], until the handle is aborted.
    pub fn spawn_sweeper(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                let n = me.sweep().await;
                if n > 0 {
                    tracing::info!(
                        module = "task-tmp",
                        "removed {n} done or deleted tasks' temp folders"
                    );
                }
                tokio::time::sleep(SWEEP).await;
            }
        })
    }
}

/// Makes `d` and the folders in it writable again, not following links out of it.
fn writable(d: &Path) {
    let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
    if let Ok(entries) = std::fs::read_dir(d) {
        for e in entries.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                writable(&e.path());
            }
        }
    }
}

/// Remove `d` and all in it, also when something in it took away its folders' write permission (as Go's module cache
/// does), which keeps their contents from being removed.
fn remove_all(d: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(d) {
        Ok(()) => Ok(()),
        Err(_) if !d.exists() => Ok(()),
        Err(_) => {
            writable(d);
            std::fs::remove_dir_all(d)
        }
    }
}

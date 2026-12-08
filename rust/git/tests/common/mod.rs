//! The tests' board (packages/testing's `TestBoard` and git helpers, for the git area): a database in memory with a
//! profile, projects and tasks made as rows, a [`FakeBoard`] that writes task columns and keeps thread notices, and
//! real repositories in temp folders, git with none of the machine's configuration.

#![allow(dead_code)]

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use huntaway_git::board::{Board, DeleteRefused, Level, Reads, TaskColumns, TaskNotFound};
use huntaway_git::github_access::{BoxFut, GitHubAccess, NoGitHub};
use huntaway_git::{Git, TaskBase, Worktrees};
use huntaway_platform::changes::Actor;
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::keyed_lock::KeyedLock;
use huntaway_store::rows::json::{Status, WorktreeState};
use huntaway_store::rows::profile::{self, ProfileRow};
use huntaway_store::rows::project::{self, ProjectRow};
use huntaway_store::rows::task::{self, TaskRow};
use tempfile::TempDir;
use tokio::sync::broadcast;

/// Git as "t", with nothing from the user's own configuration.
pub const GIT_ENV: &[(&str, &str)] = &[
    ("GIT_AUTHOR_NAME", "t"),
    ("GIT_AUTHOR_EMAIL", "t@example.com"),
    ("GIT_COMMITTER_NAME", "t"),
    ("GIT_COMMITTER_EMAIL", "t@example.com"),
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
];

/// Runs git in `dir` and returns what it printed, trimmed. Panics on a non-zero exit.
pub fn git(dir: &str, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(GIT_ENV.iter().copied())
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} in {dir}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Whether git exits 0.
pub fn git_ok(dir: &str, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(GIT_ENV.iter().copied())
        .output()
        .expect("git runs")
        .status
        .success()
}

pub fn rev(dir: &str, r: &str) -> String {
    git(dir, &["rev-parse", r])
}

/// Runs a command, panicking if it fails.
pub fn sh(command: &str, args: &[&str]) -> String {
    let out = Command::new(command).args(args).output().expect("it runs");
    assert!(out.status.success(), "{command} {args:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Writes `text` to `path`, its folder made first.
pub fn write(path: &str, text: &str) {
    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

pub fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

pub fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

/// A temp folder's path (kept as long as the board).
fn path(dir: &TempDir) -> String {
    std::fs::canonicalize(dir.path())
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn next() -> u64 {
    COUNTER.fetch_add(1, Ordering::Relaxed) + 1
}

fn now() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// A notice in a task's thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub task: String,
    pub level: &'static str,
    pub text: String,
    pub detail: Option<String>,
}

/// The board the git area writes to: task columns into the database (`Tasks.change` without its checks), notices kept
/// in order, each worktree state written told to `states`.
pub struct FakeBoard {
    pub db: Arc<Db>,
    pub notices: Mutex<Vec<Notice>>,
    pub states: broadcast::Sender<(String, WorktreeState)>,
}

impl FakeBoard {
    /// Change a task's row as `f` does, as the board would (`Tasks.change` with any columns).
    pub fn set(&self, id: &str, f: impl FnOnce(&mut TaskRow)) -> TaskRow {
        let row = self
            .db
            .tx(|tx| -> huntaway_store::Result<TaskRow> {
                let mut row = task::get(tx, id)?.expect("the task is there");
                f(&mut row);
                row.updated_at = now();
                task::update(tx, &row)?;
                Ok(row)
            })
            .unwrap();
        let _ = self.states.send((id.to_owned(), row.worktree_state));
        row
    }
}

impl Board for FakeBoard {
    fn change<'a>(
        &'a self,
        id: &'a str,
        columns: TaskColumns,
        _by: Actor,
    ) -> BoxFut<'a, Result<TaskRow, TaskNotFound>> {
        Box::pin(async move {
            let row = self
                .db
                .tx(|tx| -> huntaway_store::Result<Option<TaskRow>> {
                    let Some(mut row) = task::get(tx, id)? else {
                        return Ok(None);
                    };
                    columns.apply(&mut row);
                    row.updated_at = now();
                    task::update(tx, &row)?;
                    Ok(Some(row))
                })
                .unwrap()
                .ok_or_else(|| TaskNotFound { id: id.to_owned() })?;
            let _ = self.states.send((id.to_owned(), row.worktree_state));
            Ok(row)
        })
    }

    fn notice(&self, task: &str, level: Level, text: &str, detail: Option<&str>) {
        self.notices.lock().unwrap().push(Notice {
            task: task.to_owned(),
            level: level.as_str(),
            text: text.to_owned(),
            detail: detail.map(str::to_owned),
        });
    }

    fn delete_project(&self, id: &str) -> Result<(), DeleteRefused> {
        self.db
            .tx(|tx| -> rusqlite::Result<()> {
                tx.execute(
                    "DELETE FROM tasks WHERE project_id = ?1 AND kind = 'review'",
                    [id],
                )?;
                tx.execute("DELETE FROM tasks WHERE project_id = ?1", [id])?;
                tx.execute("DELETE FROM projects WHERE id = ?1", [id])?;
                Ok(())
            })
            .unwrap();
        Ok(())
    }

    fn delete_profile(&self, id: &str) -> Result<(), DeleteRefused> {
        let projects = self.db.read(|c| project::list(c, id)).unwrap();
        for p in projects {
            self.delete_project(&p.id)?;
        }
        self.db
            .tx(|tx| -> rusqlite::Result<()> {
                tx.execute("DELETE FROM tasks WHERE profile_id = ?1", [id])?;
                tx.execute("DELETE FROM profiles WHERE id = ?1", [id])?;
                Ok(())
            })
            .unwrap();
        Ok(())
    }
}

/// A board for one test: its data folder, database, fake board and the git area's services.
pub struct TestBoard {
    pub dir: TempDir,
    pub data: String,
    pub db: Arc<Db>,
    pub board: Arc<FakeBoard>,
    pub git: Git,
    pub reads: Reads,
    pub base: Arc<TaskBase>,
    pub worktrees: Arc<Worktrees>,
    temps: Mutex<Vec<TempDir>>,
}

impl TestBoard {
    pub fn new() -> TestBoard {
        TestBoard::with(Arc::new(NoGitHub), Some("/dev/null".into()))
    }

    /// Over a fake GitHub, with `ssh -G` reading `ssh_config`.
    pub fn with(gh: Arc<dyn GitHubAccess>, ssh_config: Option<String>) -> TestBoard {
        let dir = tempfile::tempdir().unwrap();
        let data = path(&dir);
        let db = Arc::new(Db::memory(Arc::new(Events::new())));
        let board = Arc::new(FakeBoard {
            db: db.clone(),
            notices: Mutex::new(Vec::new()),
            states: broadcast::channel(1024).0,
        });
        let mut env = ServerConfig::test(&data).agent_env();
        env.extend(
            GIT_ENV[4..]
                .iter()
                .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned()))),
        );
        let git = Git::new(env);
        let reads = Reads::new(db.clone());
        let base = Arc::new(TaskBase::new(
            git.clone(),
            gh,
            reads.clone(),
            board.clone(),
            data.clone(),
            ssh_config,
        ));
        let worktrees = Worktrees::new(base.clone(), KeyedLock::new());
        TestBoard {
            dir,
            data,
            db,
            board,
            git,
            reads,
            base,
            worktrees,
            temps: Mutex::new(Vec::new()),
        }
    }

    /// A fresh temp folder, kept as long as the board.
    pub fn temp_dir(&self) -> String {
        let d = tempfile::tempdir().unwrap();
        let p = path(&d);
        self.temps.lock().unwrap().push(d);
        p
    }

    /// A repository on master with one commit (and `.gitignore` given), in a folder of its own.
    pub fn repo_on_master(&self, gitignore: Option<&str>) -> String {
        let repo = format!("{}/repo", self.temp_dir());
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "master"]);
        if let Some(ignore) = gitignore {
            write(&format!("{repo}/.gitignore"), ignore);
            git(&repo, &["add", "."]);
        }
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
        repo
    }

    pub fn profile(&self, name: &str) -> ProfileRow {
        let p = ProfileRow::new(format!("profile-{}", next()), name, now());
        self.db.tx(|tx| profile::insert(tx, &p)).unwrap();
        p
    }

    /// A project with key `key` on `repo` (master its base), in `profile`.
    pub fn project_in(&self, profile: &ProfileRow, repo: &str, key: &str) -> ProjectRow {
        let id = format!("project-{}", next());
        let pdir = format!("{}/projects/{id}", self.data);
        let mut p = ProjectRow::new(
            id,
            profile.id.clone(),
            key.to_lowercase(),
            key,
            repo,
            format!("{pdir}/scratch"),
            format!("{pdir}/worktrees"),
            now(),
        );
        p.base_branch = Some("master".into());
        p.is_git = true;
        p.has_commits = true;
        self.db.tx(|tx| project::insert(tx, &p)).unwrap();
        p
    }

    /// A project with key `key` on `repo` (master its base), in a profile of its own.
    pub fn project_on(&self, repo: &str, key: &str) -> ProjectRow {
        let profile = self.profile(&format!("p-{}", key.to_lowercase()));
        self.project_in(&profile, repo, key)
    }

    pub fn update_project(&self, id: &str, f: impl FnOnce(&mut ProjectRow)) -> ProjectRow {
        self.db
            .tx(|tx| -> huntaway_store::Result<ProjectRow> {
                let mut p = project::get(tx, id)?.unwrap();
                f(&mut p);
                project::update(tx, &p)?;
                Ok(p)
            })
            .unwrap()
    }

    pub fn update_profile(&self, id: &str, f: impl FnOnce(&mut ProfileRow)) {
        self.db
            .tx(|tx| -> huntaway_store::Result<()> {
                let mut p = profile::get(tx, id)?.unwrap();
                f(&mut p);
                profile::update(tx, &p)
            })
            .unwrap()
    }

    /// A task in `project` (with a worktree, as `Tasks.create` gives one in a git repository), changed by `f` before
    /// it's stored.
    pub fn task_with(
        &self,
        project: &ProjectRow,
        title: &str,
        f: impl FnOnce(&mut TaskRow),
    ) -> TaskRow {
        let mut t = TaskRow::new(
            format!("task-{}", next()),
            project.profile_id.clone(),
            title,
            now(),
        );
        t.project_id = Some(project.id.clone());
        t.use_worktree = true;
        f(&mut t);
        self.db
            .tx(|tx| -> huntaway_store::Result<()> {
                t.number = project::take_number(tx, &project.id)?;
                t.position = t.number as f64;
                task::insert(tx, &t)
            })
            .unwrap();
        t
    }

    pub fn task(&self, project: &ProjectRow, title: &str) -> TaskRow {
        self.task_with(project, title, |_| {})
    }

    pub fn get(&self, id: &str) -> TaskRow {
        self.reads.task(id).expect("the task is there")
    }

    /// Change a task's row (`Tasks.change` with any columns).
    pub fn set(&self, id: &str, f: impl FnOnce(&mut TaskRow)) -> TaskRow {
        self.board.set(id, f)
    }

    /// Moves a task to Done, and keeps the starts of the tasks stacked on it, as the reactor does on a move to Done.
    pub async fn done(&self, id: &str) {
        self.set(id, |t| t.status = Status::Done);
        self.base.keep_starts(id).await;
    }

    /// Sets up the task's worktree.
    pub async fn set_up(&self, id: &str) -> Result<TaskRow, huntaway_git::WorktreeError> {
        self.worktrees.setup(id, false).await
    }

    /// Deletes a task as `TaskDeletion` does: `Worktrees::for_deletion`, then the row.
    pub async fn delete_task(&self, id: &str, delete_branch: bool) {
        let t = self.get(id);
        self.worktrees.for_deletion(&t, delete_branch).await;
        self.db
            .tx(|tx| tx.execute("DELETE FROM tasks WHERE id = ?1", [id]))
            .unwrap();
    }

    /// The texts of the task's thread notices.
    pub fn notices(&self, id: &str) -> Vec<String> {
        self.notices_of(id).into_iter().map(|n| n.text).collect()
    }

    pub fn notices_of(&self, id: &str) -> Vec<Notice> {
        self.board
            .notices
            .lock()
            .unwrap()
            .iter()
            .filter(|n| n.task == id)
            .cloned()
            .collect()
    }

    /// The task's notices as one text.
    pub fn log(&self, id: &str) -> String {
        self.notices(id).join("\n")
    }

    /// Waits for task `id`'s worktree to be in `state`: subscribe before starting what changes it.
    pub fn next_state(&self, id: &str, state: WorktreeState) -> tokio::task::JoinHandle<()> {
        let mut rx = self.board.states.subscribe();
        let id = id.to_owned();
        tokio::spawn(async move {
            loop {
                let (t, s) = rx.recv().await.expect("the board is there");
                if t == id && s == state {
                    return;
                }
            }
        })
    }

    /// A named pipe: a script reading from it waits until [`release`] writes to it.
    pub fn fifo(&self) -> String {
        let p = format!("{}/fifo", self.temp_dir());
        sh("mkfifo", &[&p]);
        p
    }

    /// A repository on master, ignoring `target/`, with a task whose worktree has a commit: (repo, project, task, wt,
    /// branch).
    pub async fn task_with_work(&self) -> (String, ProjectRow, TaskRow, String, String) {
        let repo = self.repo_on_master(Some("target/\n"));
        let project = self.project_on(&repo, "X");
        let t = self.task(&project, "Do it");
        let task = self.set_up(&t.id).await.unwrap();
        let wt = task.worktree_path.clone().unwrap();
        write(&format!("{wt}/a"), "a");
        git(&wt, &["add", "a"]);
        git(&wt, &["commit", "-qm", "a"]);
        let branch = task.branch.clone().unwrap();
        (repo, project, task, wt, branch)
    }
}

/// Opens the fifo for writing, which lets its reader go on.
pub async fn release(fifo: &str) {
    let fifo = fifo.to_owned();
    tokio::task::spawn_blocking(move || std::fs::write(fifo, "go\n").unwrap())
        .await
        .unwrap();
}

static FILES: AtomicU64 = AtomicU64::new(0);

/// Commit a new file `name` in `dir`, returning the commit.
pub fn commit_file(dir: &str, name: &str) -> String {
    let n = FILES.fetch_add(1, Ordering::Relaxed);
    write(&format!("{dir}/{name}"), &format!("{name} {n}"));
    git(dir, &["add", name]);
    git(dir, &["commit", "-qm", name]);
    rev(dir, "HEAD")
}

/// The reason of a failure, or its kind.
pub fn reason<T: std::fmt::Debug>(r: Result<T, huntaway_git::WorktreeError>) -> String {
    match r {
        Ok(v) => panic!("it succeeded: {v:?}"),
        Err(huntaway_git::WorktreeError::Failed(f)) => f.reason,
        Err(huntaway_git::WorktreeError::TaskNotFound(_)) => "TaskNotFound".into(),
        Err(huntaway_git::WorktreeError::AgentInWorktree) => "AgentInWorktree".into(),
    }
}

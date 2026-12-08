//! git/Relocation.test.ts' cases (huntaway's git/relocate/tests.test.ts): moving a project's folder, or pointing the
//! project at where it is now, with its worktrees, links, submodules and conversations following; telling the
//! repository by its worktrees, its history or its tasks' branches; the fingerprint recorder's pass; and a move against
//! a worktree setup and a launch. Real repositories in temp folders, git with none of the machine's configuration.

mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use common::{FakeBoard, GIT_ENV, exists, git, read, sh, write};
use huntaway_board::projects::is_history;
use huntaway_board::{Areas, Fail};
use huntaway_git::board::{Board, DeleteRefused, Level, Reads, TaskColumns, TaskNotFound};
use huntaway_git::github_access::{BoxFut, NoGitHub};
use huntaway_git::relocation::{Relocation, claude_project_dir};
use huntaway_git::{Git, TaskBase, Worktrees};
use huntaway_platform::changes::Actor;
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::keyed_lock::{KeyedLock, LockKey};
use huntaway_protocol::contracts::{Project, ProjectPatch, Task};
use huntaway_protocol::errors::RpcError;
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::profile::{self, ProfileRow};
use huntaway_store::rows::task::TaskRow;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::broadcast;

/// The git area's board, with the folder held through relocation and fingerprints recorded by the projects area.
struct TestBoardOf {
    fake: Arc<FakeBoard>,
    areas: Arc<Areas>,
    relocation: OnceLock<Arc<Relocation>>,
}

impl Board for TestBoardOf {
    fn change<'a>(
        &'a self,
        id: &'a str,
        columns: TaskColumns,
        by: Actor,
    ) -> BoxFut<'a, Result<TaskRow, TaskNotFound>> {
        self.fake.change(id, columns, by)
    }
    fn notice(&self, task: &str, level: Level, text: &str, detail: Option<&str>) {
        self.fake.notice(task, level, text, detail)
    }
    fn record_fingerprint<'a>(&'a self, project: &'a str) -> BoxFut<'a, ()> {
        Box::pin(self.areas.projects_record_fingerprint(project))
    }
    fn hold_project<'a>(&'a self, project: &'a str) -> BoxFut<'a, Box<dyn Send>> {
        Box::pin(async move {
            match self.relocation.get() {
                Some(r) => Box::new(r.hold(project).await) as Box<dyn Send>,
                None => Box::new(()) as Box<dyn Send>,
            }
        })
    }
    fn delete_project(&self, id: &str) -> Result<(), DeleteRefused> {
        self.fake.delete_project(id)
    }
    fn delete_profile(&self, id: &str) -> Result<(), DeleteRefused> {
        self.fake.delete_profile(id)
    }
}

struct T {
    _dir: TempDir,
    data: String,
    db: Arc<Db>,
    areas: Arc<Areas>,
    worktrees: Arc<Worktrees>,
    relocation: Arc<Relocation>,
    temps: Mutex<Vec<TempDir>>,
}

fn path(d: &TempDir) -> String {
    std::fs::canonicalize(d.path())
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

impl T {
    fn new() -> T {
        let dir = tempfile::tempdir().unwrap();
        let data = path(&dir);
        let db = Arc::new(Db::memory(Arc::new(Events::new())));
        let fake = Arc::new(FakeBoard {
            db: db.clone(),
            notices: Mutex::new(Vec::new()),
            states: broadcast::channel(1024).0,
        });
        let areas = Arc::new(Areas::new(
            db.clone(),
            DataDir::at(&data),
            PathBuf::from(&data),
            true,
        ));
        let board = Arc::new(TestBoardOf {
            fake,
            areas: areas.clone(),
            relocation: OnceLock::new(),
        });
        let mut env = ServerConfig::test(&data).agent_env();
        env.extend(
            GIT_ENV
                .iter()
                .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned()))),
        );
        let git = Git::new(env);
        let base = Arc::new(TaskBase::new(
            git.clone(),
            Arc::new(NoGitHub),
            Reads::new(db.clone()),
            board.clone(),
            data.clone(),
            Some("/dev/null".into()),
        ));
        let worktrees = Worktrees::new(base, KeyedLock::new());
        let relocation = Relocation::new(git, areas.clone(), &data, None);
        let _ = board.relocation.set(relocation.clone());
        T {
            _dir: dir,
            data,
            db,
            areas,
            worktrees,
            relocation,
            temps: Mutex::new(vec![]),
        }
    }

    /// A temp folder, by its real path.
    fn temp(&self) -> String {
        let d = tempfile::tempdir().unwrap();
        let p = path(&d);
        self.temps.lock().unwrap().push(d);
        p
    }

    fn profile(&self) -> String {
        let id = format!("profile-{}", uuid());
        let p = ProfileRow::new(&id, format!("p-{id}"), "2026-01-01T00:00:00.000Z");
        self.db.tx(|tx| profile::insert(tx, &p)).unwrap();
        id
    }

    async fn create(&self, input: Value) -> Project {
        self.areas
            .projects_create(&serde_json::from_value(input).unwrap())
            .await
            .unwrap()
    }

    /// A project in a new repository at `<tmp>/<name>` (key X), in a new profile.
    async fn git_project(&self, name: &str) -> Project {
        let path = format!("{}/{name}", self.temp());
        repo(&path);
        let profile = self.profile();
        self.create(json!({ "profile_id": profile, "name": name, "repo_path": path, "key": "X", "base_branch": "master" }))
            .await
    }

    async fn new_task(&self, p: &Project, title: &str) -> Task {
        self.areas
            .tasks_create(
                &serde_json::from_value(json!({ "project_id": p.id, "title": title })).unwrap(),
                &Actor::User,
            )
            .await
            .unwrap()
    }

    async fn set_up(&self, id: &str) -> TaskRow {
        self.worktrees.setup(id, false).await.unwrap()
    }

    async fn project_update(&self, p: &Project, patch: Value) -> Project {
        self.areas
            .projects_update(&p.id, &serde_json::from_value(patch).unwrap())
            .await
            .unwrap()
    }

    /// A project with a task in a worktree, kept in the repository's folder `worktrees` when given.
    async fn project_with_worktree(
        &self,
        name: &str,
        worktrees: Option<&str>,
    ) -> (Project, TaskRow) {
        let mut p = self.git_project(name).await;
        if let Some(w) = worktrees {
            p = self
                .project_update(
                    &p,
                    json!({ "worktrees_root": format!("{}/{w}", p.repo_path) }),
                )
                .await;
        }
        let t = self.new_task(&p, "Do it").await;
        (p, self.set_up(&t.id).await)
    }

    async fn update(&self, p: &Project, patch: Value) -> Result<Project, Fail> {
        let patch: ProjectPatch = serde_json::from_value(patch).unwrap();
        self.relocation.update(&p.id, &patch).await
    }

    /// Why an update fails, as its text.
    async fn refusal(&self, p: &Project, patch: Value) -> String {
        match self.update(p, patch).await {
            Err(Fail::Error(RpcError::Invalid { reason, .. })) => reason,
            Err(Fail::Error(RpcError::Conflict { detail, .. })) => detail,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn task(&self, id: &str) -> Task {
        self.areas.tasks_get_by_id(id).unwrap()
    }

    fn project(&self, p: &Project) -> Project {
        self.areas.projects_get(&p.id).unwrap()
    }

    fn repo_root(&self, p: &Project) -> Option<String> {
        self.areas.projects_repo_root(&p.id).unwrap()
    }

    /// A Claude config in a new folder, and a thread of `t`'s in it that ran in `cwd`. Its folder.
    fn conversation(&self, t: &str, cwd: &str) -> String {
        let config_dir = format!("{}/claude", self.temp());
        let id = format!("cfg-{}", uuid());
        let row = AgentConfigRow::new(&id, &id, &config_dir, "2026-01-01T00:00:00.000Z");
        self.db.tx(|tx| agent_config::insert(tx, &row)).unwrap();
        self.db
            .tx(|tx| {
                tx.execute(
                    "UPDATE tasks SET session_id = 's1', claude_config_id = ?1 WHERE id = ?2",
                    [&id, t],
                )
            })
            .unwrap();
        let dir = format!("{config_dir}/projects/{}", claude_project_dir(cwd));
        write(&format!("{dir}/s1.jsonl"), "{}\n");
        write(&format!("{dir}/s1/subagents/a.jsonl"), "{}\n");
        config_dir
    }

    fn sql(&self, sql: &str) {
        self.db.tx(|tx| tx.execute_batch(sql)).unwrap();
    }
}

fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn has_conversation(config_dir: &str, cwd: &str) -> bool {
    let dir = format!("{config_dir}/projects/{}", claude_project_dir(cwd));
    exists(&format!("{dir}/s1.jsonl")) && exists(&format!("{dir}/s1/subagents/a.jsonl"))
}

/// A new repository on master with a commit of its own at `path`.
fn repo(path: &str) {
    std::fs::create_dir_all(path).unwrap();
    git(path, &["init", "-q", "-b", "master"]);
    git(
        path,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            &format!("init {path}"),
        ],
    );
}

fn sibling(p: &str, name: &str) -> String {
    format!("{}/{name}", &p[..p.rfind('/').unwrap()])
}

/// Whether git works in `dir`.
fn works(dir: &str) -> bool {
    std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["status", "--short"])
        .envs(GIT_ENV.iter().copied())
        .output()
        .is_ok_and(|o| o.status.success())
}

fn is_dir(p: &str) -> bool {
    std::path::Path::new(p).is_dir()
}

fn rename(a: &str, b: &str) {
    std::fs::rename(a, b).unwrap();
}

fn wt(t: &TaskRow) -> String {
    t.worktree_path.clone().unwrap()
}

#[tokio::test]
async fn moves_the_folder_and_reconnects_its_worktrees() {
    let x = T::new();
    let (p, t) = x.project_with_worktree("os-sandbox", None).await;
    let wt = wt(&t);
    let old = p.repo_path.clone();
    let n = sibling(&old, "omarchy-sandbox");
    // Not over another folder, and not without a path to move to.
    std::fs::create_dir_all(&n).unwrap();
    assert!(
        x.refusal(&p, json!({ "repo_path": n, "move_repo": true }))
            .await
            .contains("already exists")
    );
    std::fs::remove_dir_all(&n).unwrap();
    assert!(
        x.refusal(&p, json!({ "name": "omarchy-sandbox", "move_repo": true }))
            .await
            .contains("needs a new repo_path")
    );

    let moved = x
        .update(
            &p,
            json!({ "name": "omarchy-sandbox", "repo_path": n, "move_repo": true }),
        )
        .await
        .unwrap();
    assert_eq!(
        (moved.name.as_str(), moved.repo_path.as_str()),
        ("omarchy-sandbox", n.as_str())
    );
    assert!(!exists(&old));
    assert!(is_dir(&format!("{n}/.git")));
    assert!(works(&wt));
    assert!(read(&format!("{wt}/.git")).contains(&n));
}

#[tokio::test]
async fn points_at_a_folder_moved_elsewhere() {
    let x = T::new();
    let (p, t) = x.project_with_worktree("os-sandbox", None).await;
    let wt = wt(&t);
    let old = p.repo_path.clone();
    let n = sibling(&old, "omarchy-sandbox");
    rename(&old, &n);
    assert!(!works(&wt));
    // Another repository, or a folder that isn't one, isn't the project's.
    let other = sibling(&old, "other");
    repo(&other);
    assert!(
        x.refusal(&p, json!({ "repo_path": other }))
            .await
            .contains("doesn't have the task worktree")
    );
    assert!(
        x.refusal(&p, json!({ "repo_path": sibling(&old, "missing") }))
            .await
            .contains("isn't a folder")
    );
    assert!(
        x.refusal(&p, json!({ "repo_path": "relative/path" }))
            .await
            .contains("absolute")
    );
    assert_eq!(
        x.update(&p, json!({ "repo_path": n }))
            .await
            .unwrap()
            .repo_path,
        n
    );
    assert!(works(&wt));
}

#[tokio::test]
async fn points_at_a_links_target_so_the_link_can_go() {
    let x = T::new();
    let (p, t) = x.project_with_worktree("os-sandbox", None).await;
    let wt = wt(&t);
    let old = p.repo_path.clone();
    let n = sibling(&old, "omarchy-sandbox");
    rename(&old, &n);
    std::os::unix::fs::symlink(&n, &old).unwrap();
    assert!(works(&wt));
    // While the old folder is there, only the same repository will do.
    let other = sibling(&old, "other");
    repo(&other);
    assert!(
        x.refusal(&p, json!({ "repo_path": other }))
            .await
            .contains("isn't the project's repository")
    );
    assert!(
        x.refusal(
            &p,
            json!({ "repo_path": sibling(&other, "elsewhere"), "move_repo": true })
        )
        .await
        .contains("is a link to")
    );
    x.update(&p, json!({ "repo_path": n })).await.unwrap();
    std::fs::remove_file(&old).unwrap();
    assert!(works(&wt));
}

#[tokio::test]
async fn copies_conversations_that_ran_in_the_folder_and_brings_them_up_to_date_when_moving_back() {
    let x = T::new();
    let a = format!("{}/notes", x.temp());
    let profile = x.profile();
    let mut p = x
        .create(json!({ "profile_id": profile, "name": "notes", "repo_path": a }))
        .await;
    let t = x.new_task(&p, "Write").await;
    let config_dir = x.conversation(&t.id, &a);
    let b = sibling(&a, "journal");
    p = x
        .update(&p, json!({ "repo_path": b, "move_repo": true }))
        .await
        .unwrap();
    assert!(has_conversation(&config_dir, &b));
    assert!(has_conversation(&config_dir, &a));

    // It carries on at B…
    let at = |dir: &str| format!("{config_dir}/projects/{}", claude_project_dir(dir));
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    for (f, text) in [
        ("s1.jsonl", "{}\n{\"more\": 1}\n"),
        ("s1/subagents/a.jsonl", "{\"sub\": 2}\n"),
        ("s1/subagents/b.jsonl", "{}\n"),
    ] {
        let file = format!("{}/{f}", at(&b));
        write(&file, text);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_accessed(later)
                    .set_modified(later),
            )
            .unwrap();
    }
    // …and moving back to A, which has the copy from before, brings that up to date.
    x.update(&p, json!({ "repo_path": a, "move_repo": true }))
        .await
        .unwrap();
    assert_eq!(read(&format!("{}/s1.jsonl", at(&a))), "{}\n{\"more\": 1}\n");
    assert_eq!(
        read(&format!("{}/s1/subagents/a.jsonl", at(&a))),
        "{\"sub\": 2}\n"
    );
    assert!(exists(&format!("{}/s1/subagents/b.jsonl", at(&a))));
}

// Worktrees kept inside the repository move with it, whether the board moves it or it was moved before, and so does
// the worktrees folder (or new tasks would recreate the old one).
async fn worktrees_inside_the_folder_move_with_it(move_folder: bool) {
    let x = T::new();
    let (p0, t0) = x
        .project_with_worktree("os-sandbox", Some(".worktrees"))
        .await;
    let old_wt = wt(&t0);
    let old = p0.repo_path.clone();
    assert!(old_wt.starts_with(&format!("{old}/.worktrees/")));
    let config_dir = x.conversation(&t0.id, &old_wt);
    let n = sibling(&old, "omarchy-sandbox");
    if !move_folder {
        rename(&old, &n);
    }
    let p = x
        .update(&p0, json!({ "repo_path": n, "move_repo": move_folder }))
        .await
        .unwrap();
    assert_eq!(p.worktrees_root, format!("{n}/.worktrees"));
    let w = format!("{n}/{}", &old_wt[old.len() + 1..]);
    assert_eq!(x.task(&t0.id).worktree_path.as_deref(), Some(w.as_str()));
    assert!(works(&w));
    assert!(x.relocation.worktree_list(&n).await.contains(&w));
    assert!(has_conversation(&config_dir, &w));
    assert!(!exists(&old));
}

#[tokio::test]
async fn worktrees_inside_the_folder_move_with_it_moved_by_the_board() {
    worktrees_inside_the_folder_move_with_it(true).await;
}

#[tokio::test]
async fn worktrees_inside_the_folder_move_with_it_moved_before() {
    worktrees_inside_the_folder_move_with_it(false).await;
}

// Without worktrees to go by, a moved repository is told by the history it started from.
#[tokio::test]
async fn tells_a_moved_repository_by_its_history() {
    let x = T::new();
    let mut p = x.git_project("os-sandbox").await;
    assert_eq!(x.repo_root(&p).map(|r| r.len()), Some(40));
    let old = p.repo_path.clone();
    let n = sibling(&old, "omarchy-sandbox");
    rename(&old, &n);
    let other = sibling(&old, "other");
    repo(&other);
    let plain = sibling(&old, "plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert!(
        x.refusal(&p, json!({ "repo_path": other }))
            .await
            .contains("none of the commits")
    );
    assert!(
        x.refusal(&p, json!({ "repo_path": plain }))
            .await
            .contains("isn't a git repository")
    );
    p = x.update(&p, json!({ "repo_path": n })).await.unwrap();
    assert_eq!(p.repo_path, n);

    // When the board didn't see what was there, it can't tell.
    x.sql(&format!(
        "UPDATE projects SET repo_root = NULL WHERE id = '{}'",
        p.id
    ));
    rename(&n, &old);
    assert!(
        x.refusal(&p, json!({ "repo_path": old }))
            .await
            .contains("can't tell")
    );
    // It looks while the folder is there.
    rename(&old, &n);
    x.areas.projects_record_fingerprints().await;
    assert!(is_history(x.repo_root(&p).as_deref()));
    rename(&n, &old);
    p = x.update(&p, json!({ "repo_path": old })).await.unwrap();

    // A repository without commits isn't the one that had them.
    rename(&old, &n);
    let empty = sibling(&old, "empty");
    std::fs::create_dir_all(&empty).unwrap();
    git(&empty, &["init", "-q"]);
    assert!(
        x.refusal(&p, json!({ "repo_path": empty }))
            .await
            .contains("has no commits")
    );
}

// HA-42: a shallow clone's history starts where it was cut off.
#[tokio::test]
async fn tells_a_moved_shallow_clone_once_its_history_is_fetched() {
    let x = T::new();
    let dir = x.temp();
    let upstream = format!("{dir}/upstream");
    repo(&upstream);
    for n in [1, 2, 3] {
        git(
            &upstream,
            &[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                &format!("commit {n}"),
            ],
        );
    }
    let old = format!("{dir}/shallow");
    git(
        &upstream,
        &[
            "clone",
            "-q",
            "--depth",
            "1",
            &format!("file://{upstream}"),
            &old,
        ],
    );
    let profile = x.profile();
    let p = x
        .create(json!({ "profile_id": profile, "name": "s", "repo_path": old, "key": "X", "base_branch": "master" }))
        .await;
    let n = sibling(&old, "unshallowed");
    rename(&old, &n);
    git(&n, &["fetch", "-q", "--unshallow"]);
    assert_ne!(
        Some(x.areas.projects_fingerprint(&n).await),
        x.repo_root(&p)
    );
    assert_eq!(
        x.update(&p, json!({ "repo_path": n }))
            .await
            .unwrap()
            .repo_path,
        n
    );
}

// A repository seen before its first commit is told by its history once it has one; until the board has seen that,
// it can't tell.
#[tokio::test]
async fn a_repository_without_commits_yet_is_no_proof() {
    let x = T::new();
    let dir = x.temp();
    let old = format!("{dir}/fresh");
    std::fs::create_dir_all(&old).unwrap();
    git(&old, &["init", "-q", "-b", "master"]);
    let profile = x.profile();
    let p = x
        .create(json!({ "profile_id": profile, "name": "fresh", "repo_path": old }))
        .await;
    assert_eq!(x.repo_root(&p).as_deref(), Some("git"));
    git(&old, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let n = sibling(&old, "moved");
    let other = sibling(&old, "other");
    repo(&other);
    rename(&old, &n);
    assert!(
        x.refusal(&p, json!({ "repo_path": other }))
            .await
            .contains("can't tell")
    );
    rename(&n, &old);
    x.areas.projects_record_fingerprints().await;
    assert!(is_history(x.repo_root(&p).as_deref()));
    rename(&old, &n);
    assert!(
        x.refusal(&p, json!({ "repo_path": other }))
            .await
            .contains("none of the commits")
    );
    x.update(&p, json!({ "repo_path": n })).await.unwrap();
}

// A folder that wasn't a repository when the board looked may be one by the time it moves; setting up a worktree has
// the board look again.
#[tokio::test]
async fn a_folder_that_wasnt_a_repository_is_no_proof() {
    let x = T::new();
    let dir = x.temp();
    let old = format!("{dir}/notes");
    std::fs::create_dir_all(&old).unwrap();
    let profile = x.profile();
    let p = x
        .create(json!({ "profile_id": profile, "name": "notes", "repo_path": old, "base_branch": "master" }))
        .await;
    assert_eq!(x.repo_root(&p).as_deref(), Some(""));
    git(&old, &["init", "-q", "-b", "master"]);
    git(&old, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let n = sibling(&old, "moved");
    rename(&old, &n);
    let other = sibling(&old, "other");
    repo(&other);
    let plain = sibling(&old, "plain");
    std::fs::create_dir_all(&plain).unwrap();
    for wrong in [&other, &plain] {
        assert!(
            x.refusal(&p, json!({ "repo_path": wrong }))
                .await
                .contains("can't tell")
        );
    }
    rename(&n, &old);
    // The project's folder is a repository now (as `Projects.refreshGits` would find).
    x.sql(&format!(
        "UPDATE projects SET is_git = 1, has_commits = 1 WHERE id = '{}'",
        p.id
    ));
    let t = x.new_task(&p, "Do it").await;
    x.set_up(&t.id).await;
    assert!(is_history(x.repo_root(&p).as_deref()));
}

#[tokio::test]
async fn knows_a_worktree_repaired_before_the_board_was_told() {
    let x = T::new();
    let (p, t) = x
        .project_with_worktree("os-sandbox", Some(".worktrees"))
        .await;
    let old_wt = wt(&t);
    let old = p.repo_path.clone();
    let n = sibling(&old, "omarchy-sandbox");
    rename(&old, &n);
    let w = format!("{n}/{}", &old_wt[old.len() + 1..]);
    git(&n, &["worktree", "repair", &w]);
    assert!(works(&w));
    x.update(&p, json!({ "repo_path": n })).await.unwrap();
    assert_eq!(x.task(&t.id).worktree_path.as_deref(), Some(w.as_str()));
}

// A task whose worktree was removed gets its folder back when it runs again, in the worktrees folder's new place, and
// its conversation needs to be there.
#[tokio::test]
async fn copies_conversations_of_removed_worktrees_to_where_they_come_back() {
    let x = T::new();
    let (p0, t0) = x
        .project_with_worktree("os-sandbox", Some(".worktrees"))
        .await;
    let old_wt = wt(&t0);
    let config_dir = x.conversation(&t0.id, &old_wt);
    let t = x
        .worktrees
        .teardown(&t0.id, false, false, false)
        .await
        .unwrap();
    assert_eq!(
        (t.worktree_path.is_none(), t.branch.is_some()),
        (true, true)
    );
    let old = p0.repo_path.clone();
    let n = sibling(&old, "omarchy-sandbox");
    let p = x
        .update(&p0, json!({ "repo_path": n, "move_repo": true }))
        .await
        .unwrap();
    let w = format!("{n}/{}", &old_wt[old.len() + 1..]);
    assert!(has_conversation(&config_dir, &w));
    // Even after the key changes, it comes back there.
    x.update(&p, json!({ "key": "Y" })).await.unwrap();
    assert_eq!(
        x.set_up(&t.id).await.worktree_path.as_deref(),
        Some(w.as_str())
    );
}

// Another checkout of the same repository is another folder: the project's hasn't moved.
#[tokio::test]
async fn another_checkout_of_the_repository_isnt_the_folder() {
    let x = T::new();
    let (p, t) = x
        .project_with_worktree("os-sandbox", Some(".worktrees"))
        .await;
    let checkout = sibling(&p.repo_path, "checkout");
    git(
        &p.repo_path,
        &["worktree", "add", "-q", "-b", "other", &checkout],
    );
    assert!(
        x.refusal(&p, json!({ "repo_path": checkout }))
            .await
            .contains("still at")
    );
    assert_eq!(x.task(&t.id).worktree_path, t.worktree_path);
    assert_eq!(x.project(&p).worktrees_root, p.worktrees_root);
}

// HA-341: moving the folder updated only this project's paths, and another project on it was left at the old one.
#[tokio::test]
async fn a_folder_another_project_uses_isnt_moved() {
    let x = T::new();
    let (p, _) = x.project_with_worktree("shared", None).await;
    let other = x
        .create(json!({ "profile_id": p.profile_id, "name": "api", "repo_path": format!("{}/api", p.repo_path), "key": "Y", "base_branch": "master" }))
        .await;
    let n = sibling(&p.repo_path, "moved");
    assert!(
        x.refusal(&p, json!({ "repo_path": n, "move_repo": true }))
            .await
            .contains("also the folder of project api")
    );
    assert!(exists(&p.repo_path));
    assert!(!exists(&n));
    // Once the other project is elsewhere, it moves.
    x.sql(&format!(
        "UPDATE projects SET repo_path = '/elsewhere' WHERE id = '{}'",
        other.id
    ));
    x.update(&p, json!({ "repo_path": n, "move_repo": true }))
        .await
        .unwrap();
    assert!(exists(&n));
}

// A review thread works in the worktree of the task it reviews.
#[tokio::test]
async fn copies_a_review_threads_conversation_from_the_worktree_it_reviewed() {
    let x = T::new();
    let (p, t) = x
        .project_with_worktree("os-sandbox", Some(".worktrees"))
        .await;
    let old_wt = wt(&t);
    x.sql(&format!(
        "INSERT INTO tasks (id, profile_id, project_id, kind, parent_id, title, last_activity_at, created_at, updated_at)
         VALUES ('review-1', '{}', '{}', 'review', '{}', 'Review of X-1', '', '', '')",
        p.profile_id, p.id, t.id
    ));
    let config_dir = x.conversation("review-1", &old_wt);
    let old = p.repo_path.clone();
    let n = sibling(&old, "omarchy-sandbox");
    x.update(&p, json!({ "repo_path": n, "move_repo": true }))
        .await
        .unwrap();
    assert!(has_conversation(
        &config_dir,
        &format!("{n}/{}", &old_wt[old.len() + 1..])
    ));
}

#[tokio::test]
async fn a_change_that_cant_be_stored_leaves_the_folder_where_it_is() {
    let x = T::new();
    let (p, t) = x.project_with_worktree("os-sandbox", None).await;
    let old = p.repo_path.clone();
    let n = sibling(&old, "omarchy-sandbox");
    assert!(
        x.refusal(
            &p,
            json!({ "repo_path": n, "move_repo": true, "review_rounds": 99 })
        )
        .await
        .contains("review_rounds")
    );
    assert!(is_dir(&old));
    assert!(!exists(&n));
    let now = x.project(&p);
    assert_eq!(
        (now.repo_path, now.review_rounds),
        (p.repo_path.clone(), p.review_rounds)
    );
    assert!(works(&wt(&t)));
}

// One key goes to one project whichever commits first, and a rename while the folder moves waits for it under the
// project's lock.
#[tokio::test]
async fn a_key_taken_while_the_folder_moves_isnt_taken_twice_and_a_rename_meanwhile_keeps_every_old_key()
 {
    let x = T::new();
    let (p, _) = x.project_with_worktree("os-sandbox", None).await;
    let q = x
        .create(json!({ "profile_id": p.profile_id, "name": "q", "repo_path": format!("{}/q", x.temp()), "key": "Q" }))
        .await;
    let n = sibling(&p.repo_path, "omarchy-sandbox");
    let (moving, taking) = tokio::join!(
        x.update(
            &p,
            json!({ "repo_path": n, "move_repo": true, "key": "NEW" })
        ),
        x.update(&q, json!({ "key": "NEW" }))
    );
    let keys = [
        moving.as_ref().ok().map(|p| p.key.clone()),
        taking.as_ref().ok().map(|p| p.key.clone()),
    ];
    assert_eq!(
        keys.iter().filter(|k| k.as_deref() == Some("NEW")).count(),
        1,
        "{keys:?}"
    );
    let at = x.project(&p).repo_path;
    if moving.is_ok() {
        assert_eq!(at, n);
    } else {
        assert!(at == p.repo_path || at == n);
    }
    assert!(is_dir(&at));

    let r_path = format!("{}/renamed", x.temp());
    repo(&r_path);
    let r = x
        .create(json!({ "profile_id": p.profile_id, "name": "renamed", "repo_path": r_path, "key": "R", "base_branch": "master" }))
        .await;
    let m = sibling(&r.repo_path, "renamed-too");
    let (a, b) = tokio::join!(
        x.update(
            &r,
            json!({ "repo_path": m, "move_repo": true, "key": "NEW2" })
        ),
        x.update(&r, json!({ "key": "MIDDLE" }))
    );
    a.unwrap();
    b.unwrap();
    let now = x.project(&r);
    let mut all: Vec<String> = now.former_keys.clone();
    all.push(now.key.clone());
    all.sort();
    assert_eq!(all, ["MIDDLE", "NEW2", "R"]);
    assert_eq!(now.repo_path, m);
}

#[tokio::test]
async fn submodules_checked_out_in_worktrees_keep_working() {
    let x = T::new();
    let dir = x.temp();
    let lib = format!("{dir}/lib");
    repo(&lib);
    let old = format!("{dir}/os-sandbox");
    repo(&old);
    git(
        &old,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &lib,
            "lib",
        ],
    );
    git(&old, &["commit", "-q", "-m", "lib"]);
    let profile = x.profile();
    let p = x
        .create(json!({ "profile_id": profile, "name": "os", "repo_path": old, "key": "X", "base_branch": "master" }))
        .await;
    let t = x.new_task(&p, "Do it").await;
    let w = wt(&x.set_up(&t.id).await);
    git(
        &w,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "-q",
            "--init",
        ],
    );
    assert!(works(&format!("{w}/lib")));
    let n = sibling(&old, "omarchy-sandbox");
    x.update(&p, json!({ "repo_path": n, "move_repo": true }))
        .await
        .unwrap();
    for d in [w.clone(), format!("{w}/lib"), format!("{n}/lib")] {
        assert!(works(&d), "{d}");
    }
    // Still relative, as git keeps them, so they survive the folders moving together.
    assert!(read(&format!("{n}/lib/.git")).starts_with("gitdir: .."));
}

#[tokio::test]
async fn submodules_of_a_project_that_is_a_linked_checkout_keep_working() {
    let x = T::new();
    let dir = x.temp();
    let lib = format!("{dir}/lib");
    repo(&lib);
    let main = format!("{dir}/main");
    repo(&main);
    git(
        &main,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &lib,
            "lib",
        ],
    );
    git(&main, &["commit", "-q", "-m", "lib"]);
    let old = format!("{dir}/linked-old");
    git(&main, &["worktree", "add", "-q", "-b", "linked", &old]);
    git(
        &old,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "-q",
            "--init",
        ],
    );
    let profile = x.profile();
    let mut p = x
        .create(json!({ "profile_id": profile, "name": "linked", "repo_path": old, "key": "X", "base_branch": "linked" }))
        .await;
    p = x
        .project_update(&p, json!({ "worktrees_root": format!("{old}/.worktrees") }))
        .await;
    let t = x.new_task(&p, "Do it").await;
    let mut w = wt(&x.set_up(&t.id).await);
    git(
        &w,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "-q",
            "--init",
        ],
    );
    let n = sibling(&old, "linked-new");
    x.update(&p, json!({ "repo_path": n, "move_repo": true }))
        .await
        .unwrap();
    w = format!("{n}/{}", &w[old.len() + 1..]);
    for d in [
        n.clone(),
        format!("{n}/lib"),
        w.clone(),
        format!("{w}/lib"),
        main.clone(),
        format!("{main}/lib"),
    ] {
        assert!(works(&d), "{d}");
    }
}

#[tokio::test]
async fn agents_start_once_the_folder_has_moved() {
    let x = T::new();
    let (p, _) = x.project_with_worktree("os-sandbox", None).await;
    let n = sibling(&p.repo_path, "omarchy-sandbox");
    // The move waits for the project's lock, which the test holds, with the folder marked as moving.
    let held = x.areas.locks.lock(LockKey::Project(p.id.clone())).await;
    let moving = tokio::spawn({
        let r = x.relocation.clone();
        let id = p.id.clone();
        let patch: ProjectPatch =
            serde_json::from_value(json!({ "repo_path": n, "move_repo": true })).unwrap();
        async move { r.update(&id, &patch).await }
    });
    while !x.relocation.is_moving(&p.id) {
        tokio::task::yield_now().await;
    }
    // A launch waits, then reads where the project is now.
    let starting = tokio::spawn({
        let r = x.relocation.clone();
        let areas = x.areas.clone();
        let id = p.id.clone();
        async move {
            r.settled(&id).await;
            areas.projects_get(&id).unwrap()
        }
    });
    drop(held);
    moving.await.unwrap().unwrap();
    assert_eq!(starting.await.unwrap().repo_path, n);
}

#[tokio::test]
async fn a_worktree_being_set_up_keeps_the_folder_where_it_is() {
    let x = T::new();
    let (p, _) = x
        .project_with_worktree("os-sandbox", Some(".worktrees"))
        .await;
    let signals = x.temp();
    // The setup script says it started and waits to be let go, through two named pipes (no polling).
    sh(
        "mkfifo",
        &[&format!("{signals}/started"), &format!("{signals}/go")],
    );
    x.project_update(
        &p,
        json!({ "setup_script": format!("echo > {signals}/started; read x < {signals}/go") }),
    )
    .await;
    let t = x.new_task(&p, "Another").await;
    let n = sibling(&p.repo_path, "omarchy-sandbox");
    let setup = tokio::spawn({
        let w = x.worktrees.clone();
        let id = t.id.clone();
        async move { w.setup(&id, false).await.unwrap() }
    });
    let started = format!("{signals}/started");
    tokio::task::spawn_blocking(move || std::fs::read_to_string(started).unwrap())
        .await
        .unwrap();
    assert!(
        x.refusal(&p, json!({ "repo_path": n, "move_repo": true }))
            .await
            .contains("being set up")
    );
    let go = format!("{signals}/go");
    tokio::task::spawn_blocking(move || std::fs::write(go, "go\n").unwrap())
        .await
        .unwrap();
    let mut w = wt(&setup.await.unwrap());
    assert!(w.starts_with(&p.repo_path));
    assert!(works(&w));
    // Once it's set up, the folder moves with it.
    x.update(&p, json!({ "repo_path": n, "move_repo": true }))
        .await
        .unwrap();
    w = x.task(&t.id).worktree_path.unwrap();
    assert!(w.starts_with(&n));
    assert!(works(&w));
}

// huntaway's worktree_files.test.ts `links_are_moved_with_the_repository_even_once_out_of_the_setting`.
#[tokio::test]
async fn links_are_moved_with_the_repository_even_once_out_of_the_setting() {
    let x = T::new();
    let dir = x.temp();
    let old = format!("{dir}/repo");
    std::fs::create_dir_all(&old).unwrap();
    git(&old, &["init", "-q", "-b", "master"]);
    write(&format!("{old}/.gitignore"), "node_modules\n");
    write(&format!("{old}/node_modules/pkg/index.js"), "module");
    git(&old, &["add", ".gitignore"]);
    git(&old, &["commit", "-q", "-m", "init"]);
    let profile = x.profile();
    let mut p = x
        .create(json!({ "profile_id": profile, "name": "repo", "repo_path": old, "key": "X", "base_branch": "master" }))
        .await;
    p = x
        .project_update(&p, json!({ "link_folders": "node_modules" }))
        .await;
    let t = x.new_task(&p, "Do it").await;
    let w = wt(&x.set_up(&t.id).await);
    let link = || {
        std::fs::read_link(format!("{w}/node_modules"))
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    assert_eq!(link(), format!("{old}/node_modules"));
    p = x.project_update(&p, json!({ "link_folders": "" })).await;
    let moved = format!("{dir}/moved");
    x.update(&p, json!({ "repo_path": moved, "move_repo": true }))
        .await
        .unwrap();
    assert_eq!(link(), format!("{moved}/node_modules"));
    assert_eq!(read(&format!("{w}/node_modules/pkg/index.js")), "module");
}

#[tokio::test]
async fn records_a_projects_fingerprint_once_its_folder_is_a_repository_only_where_it_still_is() {
    let x = T::new();
    let dir = x.temp();
    let old = format!("{dir}/later");
    std::fs::create_dir_all(&old).unwrap();
    let profile = x.profile();
    let p = x
        .create(json!({ "profile_id": profile, "name": "later", "repo_path": old }))
        .await;
    x.areas.projects_record_fingerprints().await;
    assert_eq!(x.repo_root(&p).as_deref(), Some(""));
    repo(&old);
    x.areas.projects_record_fingerprints().await;
    let root = x.repo_root(&p);
    assert!(is_history(root.as_deref()));
    // A history known is kept.
    git(
        &old,
        &["commit", "-q", "--allow-empty", "--amend", "-m", "other"],
    );
    x.areas.projects_record_fingerprints().await;
    assert_eq!(x.repo_root(&p), root);
    let _ = &x.data;
}

//! The cases of apps/server/src/projects/Projects.test.ts and rpc/projects.test.ts that need no agent, over a
//! database in memory, a data folder in a temp folder and the system git. Left out: the folder's move cut in two by
//! a caller going away (huntaway-git's relocation tests), `projects.systemPrompt` (huntaway-agents' prompts).

use std::path::Path;
use std::process::Command;

use huntaway_protocol::contracts::{
    NewProject, Project, ProjectPatch, Reviewer, WatchPullRequests,
};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::events::BoardEvent;
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::profile::{self, ProfileRow};
use huntaway_store::rows::task::{self, TaskRow};
use tempfile::TempDir;
use tokio::sync::mpsc::Receiver;

use super::{Sweep, remove_unused_dir};
use crate::{Areas, Fail, new_id, now};

struct Board {
    areas: Areas,
    dir: TempDir,
    profile: String,
}

fn board() -> Board {
    let dir = tempfile::tempdir().unwrap();
    let areas = Areas::test(dir.path().join("data"));
    let profile = make_profile(&areas, "p", None);
    Board {
        areas,
        dir,
        profile,
    }
}

fn make_profile(areas: &Areas, name: &str, reviewers: Option<Vec<Reviewer>>) -> String {
    let id = new_id();
    let mut row = ProfileRow::new(&id, name, now());
    row.reviewers = reviewers.map(|r| {
        r.iter()
            .map(|r| serde_json::from_value(serde_json::to_value(r).unwrap()).unwrap())
            .collect()
    });
    areas
        .db
        .tx(|tx| profile::insert(tx, &row))
        .expect("a profile");
    id
}

fn make_config(areas: &Areas, name: &str) -> String {
    let id = new_id();
    let row = AgentConfigRow::new(&id, name, "~/.claude", now());
    areas
        .db
        .tx(|tx| agent_config::insert(tx, &row))
        .expect("a config");
    id
}

fn git(dir: &str, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A repository on main with one commit (`gitRepo`).
fn git_repo(root: &Path) -> String {
    let dir = root.join(format!("repo-{}", new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let d = dir.to_string_lossy().into_owned();
    git(&d, &["init", "-q", "-b", "main"]);
    git(
        &d,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "first",
        ],
    );
    d
}

fn new_project(profile: &str, name: Option<&str>, repo_path: &str) -> NewProject {
    NewProject {
        profile_id: profile.into(),
        name: name.map(Into::into),
        repo_path: repo_path.into(),
        key: None,
        base_branch: None,
        use_worktrees: None,
    }
}

impl Board {
    fn path(&self, name: &str) -> String {
        self.dir.path().join(name).to_string_lossy().into_owned()
    }

    async fn make(&self, name: &str) -> Project {
        self.areas
            .projects_create(&new_project(&self.profile, Some(name), &self.path(name)))
            .await
            .expect("a project")
    }

    async fn update(&self, id: &str, patch: serde_json::Value) -> Result<Project, Fail> {
        let patch: ProjectPatch = serde_json::from_value(patch).expect("a patch");
        self.areas.projects_update(id, &patch).await
    }

    async fn ok(&self, id: &str, patch: serde_json::Value) -> Project {
        self.update(id, patch.clone())
            .await
            .unwrap_or_else(|e| panic!("{patch}: {e:?}"))
    }

    fn watch(&self) -> Receiver<BoardEvent> {
        self.areas.db.events().watch(None).live
    }

    fn insert_task(&self, id: &str, project: &Project) {
        let mut row = TaskRow::new(id, &project.profile_id, id, "");
        row.project_id = Some(project.id.clone());
        self.areas.db.tx(|tx| task::insert(tx, &row)).unwrap();
    }

    fn sql(&self, sql: &str) {
        self.areas.db.tx(|tx| tx.execute_batch(sql)).unwrap();
    }
}

fn tag<A: std::fmt::Debug>(r: Result<A, Fail>) -> &'static str {
    match r {
        Err(Fail::Error(e)) => e.tag(),
        other => panic!("not an error: {other:?}"),
    }
}

fn reason<A: std::fmt::Debug>(r: Result<A, Fail>) -> String {
    match r {
        Err(Fail::Error(RpcError::Invalid { reason, .. })) => reason,
        Err(Fail::Error(RpcError::Conflict { reason, .. })) => serde_json::to_value(reason)
            .unwrap()
            .as_str()
            .unwrap()
            .into(),
        other => panic!("not an Invalid or Conflict: {other:?}"),
    }
}

fn repo_root(b: &Board, id: &str) -> Option<String> {
    b.areas
        .db
        .read(|c| huntaway_store::rows::project::get(c, id))
        .unwrap()
        .unwrap()
        .repo_root
}

#[tokio::test]
async fn creates_a_project_on_a_repository_its_branch_git_facts_folders_and_event() {
    let b = board();
    let repo = git_repo(b.dir.path());
    let mut watch = b.watch();
    let p = b
        .areas
        .projects_create(&new_project(&b.profile, None, &repo))
        .await
        .unwrap();
    assert_eq!(
        (
            p.base_branch.as_deref(),
            p.is_git,
            p.has_commits,
            p.use_worktrees
        ),
        (Some("main"), true, true, true)
    );
    assert_eq!(p.key, super::keys::derive_key(&p.name));
    assert_eq!(
        p.repo_path,
        std::fs::canonicalize(&repo).unwrap().to_string_lossy()
    );
    assert_eq!(
        p.scratch_path,
        b.areas
            .data
            .project_dir(&p.id)
            .join("scratch")
            .to_string_lossy()
    );
    assert!(Path::new(&p.scratch_path).is_dir());
    assert_eq!(
        repo_root(&b, &p.id),
        Some(git(&repo, &["rev-list", "--max-parents=0", "HEAD"]))
    );
    let event = watch.try_recv().unwrap();
    assert_eq!(event.kind(), "project");
    assert_eq!(event.0["project"], serde_json::to_value(&p).unwrap());
}

// HE-94
#[tokio::test]
async fn makes_a_missing_folder_only_for_an_absolute_path_as_a_repository_with_a_readme() {
    let b = board();
    let mut input = new_project(&b.profile, None, &b.path("new/folder"));
    input.key = Some(Some(" nf ".into()));
    let p = b.areas.projects_create(&input).await.unwrap();
    assert_eq!(
        (
            p.name.as_str(),
            p.key.as_str(),
            p.is_git,
            p.has_commits,
            p.base_branch.as_deref()
        ),
        ("folder", "NF", true, true, Some("main"))
    );
    assert_eq!(
        std::fs::read_to_string(Path::new(&p.repo_path).join("README.md")).unwrap(),
        "# folder\n"
    );
    assert_eq!(
        git(&p.repo_path, &["log", "--format=%s", "main"]),
        "Initial commit"
    );
    assert_eq!(git(&p.repo_path, &["status", "--porcelain"]), "");
    let mut kiwi = new_project(&b.profile, Some("Kiwi"), &b.path("kiwi"));
    kiwi.base_branch = Some(Some("trunk".into()));
    let named = b.areas.projects_create(&kiwi).await.unwrap();
    assert_eq!(named.base_branch.as_deref(), Some("trunk"));
    assert_eq!(
        git(&named.repo_path, &["symbolic-ref", "--short", "HEAD"]),
        "trunk"
    );
    assert_eq!(
        std::fs::read_to_string(Path::new(&named.repo_path).join("README.md")).unwrap(),
        "# Kiwi\n"
    );
    assert_eq!(
        tag(b
            .areas
            .projects_create(&new_project(&b.profile, None, "relative/missing"))
            .await),
        "Invalid"
    );
    let nope = b
        .areas
        .projects_create(&new_project("nope", None, &b.path("")))
        .await;
    assert_eq!(
        nope,
        Err(Fail::Error(RpcError::not_found("profile", "nope")))
    );
    // A bad base branch is refused before the folder is made.
    let mut bad = new_project(&b.profile, None, &b.path("bad"));
    bad.base_branch = Some(Some("no..pe".into()));
    assert_eq!(tag(b.areas.projects_create(&bad).await), "Invalid");
    assert!(!Path::new(&b.path("bad")).exists());
}

#[tokio::test]
async fn leaves_a_folder_that_exists_as_it_is_and_refreshes_the_git_facts_when_asked() {
    let b = board();
    std::fs::create_dir_all(b.path("plain")).unwrap();
    let p = b
        .areas
        .projects_create(&new_project(&b.profile, None, &b.path("plain")))
        .await
        .unwrap();
    assert_eq!(
        (p.is_git, p.has_commits, p.base_branch.as_deref()),
        (false, false, None)
    );
    assert!(!Path::new(&p.repo_path).join("README.md").exists());
    git(&p.repo_path, &["init", "-q", "-b", "trunk"]);
    let q = b.areas.projects_refresh_git(&p.id).await.unwrap();
    assert_eq!((q.is_git, q.has_commits), (true, false));
    git(
        &p.repo_path,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "first",
        ],
    );
    let q = b.areas.projects_refresh_git(&p.id).await.unwrap();
    assert_eq!((q.is_git, q.has_commits), (true, true));
}

// rpc/projects.test.ts: projects.get looks at the folder again.
#[tokio::test]
async fn reading_a_project_again_sees_its_repository_gone() {
    let b = board();
    let repo = git_repo(b.dir.path());
    let p = b
        .areas
        .projects_create(&new_project(&b.profile, Some("Web"), &repo))
        .await
        .unwrap();
    assert_eq!((p.is_git, p.has_commits), (true, true));
    std::fs::remove_dir_all(Path::new(&repo).join(".git")).unwrap();
    let read = b.areas.projects_refresh_git(&p.id).await.unwrap();
    assert_eq!((read.is_git, read.has_commits), (false, false));
}

// 9.2: the git sweep.
#[tokio::test]
async fn the_git_sweep_reads_again_the_folders_not_ready_or_every_projects() {
    let b = board();
    std::fs::create_dir_all(b.path("later")).unwrap();
    std::fs::create_dir_all(b.path("plain")).unwrap();
    let later = b
        .areas
        .projects_create(&new_project(&b.profile, None, &b.path("later")))
        .await
        .unwrap();
    let mut plain_input = new_project(&b.profile, None, &b.path("plain"));
    plain_input.use_worktrees = Some(Some(false));
    let plain = b.areas.projects_create(&plain_input).await.unwrap();
    for p in [&later, &plain] {
        git(&p.repo_path, &["init", "-q"]);
        git(
            &p.repo_path,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "first",
            ],
        );
    }
    let facts = |p: &Project| {
        let q = b.areas.projects_get(&p.id).unwrap();
        (q.is_git, q.has_commits)
    };
    let mut watch = b.watch();
    b.areas.projects_refresh_gits(Sweep::Unready).await.unwrap();
    assert_eq!(facts(&later), (true, true));
    assert_eq!(
        facts(&plain),
        (false, false),
        "one that doesn't want worktrees waits for the slow sweep"
    );
    let event = watch.try_recv().unwrap();
    assert_eq!(event.0["project"]["id"], later.id.as_str());
    assert_eq!(event.0["project"]["is_git"], true);
    b.areas.projects_refresh_gits(Sweep::All).await.unwrap();
    assert_eq!(facts(&plain), (true, true));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_git_sweep_whose_pass_fails_goes_on() {
    let b = board();
    let later = b.make("later").await;
    git(&later.repo_path, &["init", "-q"]);
    let areas = std::sync::Arc::new(b.areas);
    let rename = |sql: &str| areas.db.tx(|tx| tx.execute_batch(sql)).unwrap();
    rename("ALTER TABLE projects RENAME TO elsewhere");
    let (tx, mut passes) = tokio::sync::mpsc::unbounded_channel();
    let sweep = tokio::spawn(areas.clone().projects_git_sweep(
        Sweep::Unready,
        std::time::Duration::from_millis(1),
        move |ok| {
            let _ = tx.send(ok);
        },
    ));
    assert_eq!(
        passes.recv().await,
        Some(false),
        "the first pass is at once"
    );
    rename("ALTER TABLE elsewhere RENAME TO projects");
    while !passes.recv().await.expect("the loop goes on") {}
    assert!(areas.projects_get(&later.id).unwrap().is_git);
    sweep.abort();
}

#[tokio::test]
async fn no_project_can_have_the_assistants_key_a_derived_key_steers_clear() {
    let b = board();
    let mut apps = new_project(&b.profile, Some("Apps"), &b.path(""));
    apps.key = Some(Some("A".into()));
    assert_eq!(
        reason(b.areas.projects_create(&apps).await),
        "the key A is used by the assistant; pick another"
    );
    let first = b.make("Oms").await;
    let second = b.make("oms").await;
    assert_eq!((first.key.as_str(), second.key.as_str()), ("OMS", "OMS2"));
    let mut dup = new_project(&b.profile, None, &b.path(""));
    dup.key = Some(Some("oms".into()));
    assert_eq!(
        reason(b.areas.projects_create(&dup).await),
        "the project \"Oms\" already has the key OMS"
    );
}

#[tokio::test]
async fn keeps_a_renamed_projects_old_keys_and_refuses_them_to_another() {
    let b = board();
    let mut os = new_project(&b.profile, Some("os"), &b.path("os"));
    os.key = Some(Some("OS".into()));
    let os = b.areas.projects_create(&os).await.unwrap();
    let web = b.make("web").await;
    let v = b
        .ok(
            &os.id,
            serde_json::json!({ "name": " omarchy-sandbox ", "key": "oms" }),
        )
        .await;
    assert_eq!(
        (v.name.as_str(), v.key.as_str(), v.former_keys.clone()),
        ("omarchy-sandbox", "OMS", vec!["OS".to_owned()])
    );
    assert_eq!(
        reason(b.update(&os.id, serde_json::json!({ "key": "WEB" })).await),
        "the project \"web\" already has the key WEB"
    );
    assert_eq!(
        reason(b.update(&os.id, serde_json::json!({ "name": "  " })).await),
        "name can't be blank"
    );
    let v = b.ok(&os.id, serde_json::json!({ "key": "OSX" })).await;
    assert_eq!(v.former_keys, ["OS", "OMS"]);
    let v = b.ok(&os.id, serde_json::json!({ "key": "OS" })).await;
    assert_eq!(v.former_keys, ["OMS", "OSX"]);
    assert_eq!(
        reason(b.update(&web.id, serde_json::json!({ "key": "OMS" })).await),
        "the key OMS was the project \"omarchy-sandbox\"'s, and its old task keys still use it"
    );
    let mut x = new_project(&b.profile, Some("x"), &b.path(""));
    x.key = Some(Some("OSX".into()));
    assert_eq!(
        reason(b.areas.projects_create(&x).await),
        "the key OSX was the project \"omarchy-sandbox\"'s, and its old task keys still use it"
    );
}

#[tokio::test]
async fn two_changes_at_once_neither_take_one_key_twice_nor_lose_an_old_key() {
    let b = board();
    let p = b.make("x").await;
    let q = b.make("q").await;
    let (one, two) = tokio::join!(
        b.update(&p.id, serde_json::json!({ "key": "NEW" })),
        b.update(&q.id, serde_json::json!({ "key": "NEW" }))
    );
    assert_eq!(
        [one.is_ok(), two.is_ok()].iter().filter(|ok| **ok).count(),
        1
    );
    let (one, two) = tokio::join!(
        b.update(&p.id, serde_json::json!({ "key": "ONE" })),
        b.update(&p.id, serde_json::json!({ "key": "TWO" }))
    );
    one.unwrap();
    two.unwrap();
    let now = b.areas.projects_get(&p.id).unwrap();
    let mut all = now.former_keys.clone();
    all.push(now.key);
    for k in ["X", "ONE", "TWO"] {
        assert!(all.contains(&k.to_owned()), "{k} in {all:?}");
    }
}

#[tokio::test]
async fn stores_scripts_as_given_null_as_none_and_a_blank_model_as_the_default() {
    let b = board();
    let p = b.make("x").await;
    let back = b
        .ok(
            &p.id,
            serde_json::json!({ "setup_script": "make", "model": " haiku ", "output_style": " Explanatory " }),
        )
        .await;
    assert_eq!(
        (
            back.setup_script.as_str(),
            back.model.as_deref(),
            back.output_style.clone().flatten().as_deref()
        ),
        ("make", Some("haiku"), Some("Explanatory"))
    );
    let back = b
        .ok(
            &p.id,
            serde_json::json!({ "setup_script": null, "status_script": null, "model": "", "output_style": " " }),
        )
        .await;
    assert_eq!(
        (
            back.setup_script.as_str(),
            back.status_script.as_str(),
            back.model.as_deref(),
            back.output_style.clone().flatten().as_deref()
        ),
        ("", "", None, None)
    );
    let back = b
        .ok(
            &p.id,
            serde_json::json!({ "start_prompt": "  Go.  ", "review_prompt": " " }),
        )
        .await;
    assert_eq!(
        (back.start_prompt.as_deref(), back.review_prompt.as_deref()),
        (Some("Go."), None)
    );
}

#[tokio::test]
async fn turn_pull_requests_on_and_off_and_watch_them_for_failures() {
    let b = board();
    let p = b.make("x").await;
    assert_eq!(
        (p.pull_requests, p.watch_pull_requests),
        (true, WatchPullRequests::Failures)
    );
    assert!(
        !b.ok(&p.id, serde_json::json!({ "pull_requests": false }))
            .await
            .pull_requests
    );
    for mode in ["off", "all", "failures"] {
        let v = b
            .ok(&p.id, serde_json::json!({ "watch_pull_requests": mode }))
            .await;
        assert_eq!(v.watch_pull_requests.as_str(), mode);
    }
    assert_eq!(
        tag(b
            .update(
                &p.id,
                serde_json::json!({ "pr_preview_url": "https://x.example" })
            )
            .await),
        "Invalid"
    );
    assert_eq!(
        b.ok(
            &p.id,
            serde_json::json!({ "pr_preview_url": " https://pr-{pr}.example " })
        )
        .await
        .pr_preview_url
        .as_deref(),
        Some("https://pr-{pr}.example")
    );
    assert_eq!(
        b.ok(&p.id, serde_json::json!({ "pr_preview_url": "" }))
            .await
            .pr_preview_url,
        None
    );
}

// HA-42
#[tokio::test]
async fn checks_worktree_settings_and_base_branches() {
    let b = board();
    let repo = git_repo(b.dir.path());
    let p = b
        .areas
        .projects_create(&new_project(&b.profile, None, &repo))
        .await
        .unwrap();
    let dir = p.repo_path.clone();
    let base = dir.rsplit('/').next().unwrap().to_owned();
    for bad in [
        serde_json::json!({ "worktrees_root": "worktrees" }),
        serde_json::json!({ "worktrees_root": "./w" }),
        serde_json::json!({ "worktrees_root": dir }),
        serde_json::json!({ "worktrees_root": format!("{dir}/") }),
        serde_json::json!({ "worktrees_root": format!("{dir}/../{base}") }),
        serde_json::json!({ "worktrees_root": " " }),
        serde_json::json!({ "base_branch": "a..b" }),
        serde_json::json!({ "base_branch": "-x" }),
        serde_json::json!({ "base_branch": "@{-1}" }),
        serde_json::json!({ "base_branch": "with space" }),
        serde_json::json!({ "base_branch": "main.lock" }),
    ] {
        assert_eq!(tag(b.update(&p.id, bad.clone()).await), "Invalid", "{bad}");
    }
    let kept = b.areas.projects_get(&p.id).unwrap();
    assert_eq!(
        (kept.worktrees_root.as_str(), kept.base_branch.as_deref()),
        (p.worktrees_root.as_str(), Some("main"))
    );
    let updated = b
        .ok(
            &p.id,
            serde_json::json!({ "worktrees_root": format!("{dir}/.worktrees"), "base_branch": " feature/x " }),
        )
        .await;
    assert_eq!(updated.worktrees_root, format!("{dir}/.worktrees"));
    assert_eq!(updated.base_branch.as_deref(), Some("feature/x"));
    assert_eq!(
        b.ok(&p.id, serde_json::json!({ "base_branch": "" }))
            .await
            .base_branch,
        None
    );
    let mut y = new_project(&b.profile, Some("y"), &dir);
    y.key = Some(Some("Y".into()));
    y.base_branch = Some(Some("no..pe".into()));
    assert_eq!(tag(b.areas.projects_create(&y).await), "Invalid");
}

#[tokio::test]
async fn groups_projects() {
    let b = board();
    let p = b.make("x").await;
    assert_eq!(p.group_name, None);
    assert_eq!(
        b.ok(&p.id, serde_json::json!({ "group_name": "  Work  " }))
            .await
            .group_name
            .as_deref(),
        Some("Work")
    );
    assert_eq!(
        b.ok(&p.id, serde_json::json!({ "group_name": " " }))
            .await
            .group_name,
        None
    );
    b.ok(&p.id, serde_json::json!({ "group_name": "Work" }))
        .await;
    assert_eq!(
        b.ok(&p.id, serde_json::json!({ "group_name": null }))
            .await
            .group_name,
        None
    );
    assert_eq!(
        tag(b
            .update(&p.id, serde_json::json!({ "group_name": "x".repeat(101) }))
            .await),
        "Invalid"
    );
}

#[tokio::test]
async fn archives_projects_not_while_one_of_their_agents_runs() {
    let b = board();
    let p = b.make("x").await;
    b.make("y").await;
    b.insert_task("t", &p);
    b.sql("UPDATE tasks SET running = 1");
    let refused = b
        .update(&p.id, serde_json::json!({ "archived": true }))
        .await;
    assert_eq!(reason(refused.clone()), "agent_running");
    match refused {
        Err(Fail::Error(RpcError::Conflict { detail, .. })) => assert_eq!(
            detail,
            "1 of the project's agents is running; stop it before archiving it"
        ),
        other => panic!("{other:?}"),
    }
    b.sql("UPDATE tasks SET running = 0");
    let archived = b
        .ok(&p.id, serde_json::json!({ "archived": true }))
        .await
        .archived_at;
    assert!(archived.is_some());
    // Archiving again keeps when it was archived.
    assert_eq!(
        b.ok(&p.id, serde_json::json!({ "archived": true }))
            .await
            .archived_at,
        archived
    );
    assert_eq!(
        b.ok(&p.id, serde_json::json!({ "archived": false }))
            .await
            .archived_at,
        None
    );
}

#[tokio::test]
async fn sets_a_script_per_status() {
    let b = board();
    let p = b.make("x").await;
    assert_eq!(serde_json::to_string(&p.status_scripts).unwrap(), "{}");
    let v = b
        .ok(
            &p.id,
            serde_json::json!({ "status_scripts": { "done": "make clean", "todo": "  " } }),
        )
        .await;
    assert_eq!(
        serde_json::to_string(&v.status_scripts).unwrap(),
        r#"{"done":"make clean"}"#
    );
    assert_eq!(
        b.areas.projects_get(&p.id).unwrap().status_scripts,
        v.status_scripts
    );
    assert_eq!(
        serde_json::to_string(
            &b.ok(&p.id, serde_json::json!({ "status_scripts": null }))
                .await
                .status_scripts
        )
        .unwrap(),
        "{}"
    );
}

#[tokio::test]
async fn checks_the_files_copied_and_the_folders_linked_into_worktrees() {
    let b = board();
    let p = b.make("x").await;
    assert_eq!(
        b.ok(
            &p.id,
            serde_json::json!({ "copy_files": " .env\n# note\n!secret \n", "link_folders": "node_modules/\n" })
        )
        .await
        .copy_files,
        ".env\n# note\n!secret"
    );
    for bad in [
        serde_json::json!({ "copy_files": "../up" }),
        serde_json::json!({ "link_folders": "/abs" }),
        serde_json::json!({ "link_folders": "~/x" }),
        serde_json::json!({ "link_folders": "a/.git" }),
        serde_json::json!({ "link_folders": "./" }),
    ] {
        assert_eq!(tag(b.update(&p.id, bad.clone()).await), "Invalid", "{bad}");
    }
    assert_eq!(
        b.ok(&p.id, serde_json::json!({ "link_folders": null }))
            .await
            .link_folders,
        ""
    );
}

fn reviewer(fields: serde_json::Value) -> Reviewer {
    let mut base = serde_json::json!({ "claude_config_id": null, "model": null, "effort": null });
    for (k, v) in fields.as_object().unwrap() {
        base[k] = v.clone();
    }
    serde_json::from_value(base).unwrap()
}

#[tokio::test]
async fn have_reviewers_and_summarizers_of_their_own_kept_when_the_profiles_config_is_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let areas = Areas::test(dir.path().join("data"));
    let gone = make_config(&areas, "Gone");
    let spec = reviewer(serde_json::json!({ "claude_config_id": gone, "model": "haiku" }));
    let profile = make_profile(&areas, "work", Some(vec![spec]));
    let b = Board {
        areas,
        dir,
        profile,
    };
    let p = b.make("x").await;
    // One with the defaults is a project's own choice (the task's config) over the profile's.
    let v = b
        .ok(
            &p.id,
            serde_json::json!({ "reviewers": [reviewer(serde_json::json!({}))], "summarizers": [reviewer(serde_json::json!({ "skills": ["x"] }))] }),
        )
        .await;
    assert_eq!(v.reviewers, [reviewer(serde_json::json!({}))]);
    assert_eq!(
        b.areas.projects_get(&p.id).unwrap().summarizers,
        [reviewer(serde_json::json!({ "skills": ["x"] }))]
    );
    let back = b
        .ok(
            &p.id,
            serde_json::json!({ "reviewers": [], "summarizers": null }),
        )
        .await;
    assert!(back.reviewers.is_empty() && back.summarizers.is_empty());
    b.sql(&format!("DELETE FROM agent_configs WHERE id = '{gone}'"));
    // A project taking its own, starting from the profile's, keeps the profile's deleted config.
    let v = b
        .ok(
            &p.id,
            serde_json::json!({ "reviewers": [reviewer(serde_json::json!({ "claude_config_id": gone, "model": "sonnet" }))] }),
        )
        .await;
    assert_eq!(v.reviewers[0].model.as_deref(), Some("sonnet"));
    assert_eq!(
        tag(b
            .update(
                &p.id,
                serde_json::json!({ "summarizers": [reviewer(serde_json::json!({ "claude_config_id": "nope" }))] })
            )
            .await),
        "Invalid"
    );
    assert_eq!(
        tag(b
            .update(
                &p.id,
                serde_json::json!({ "reviewers": [reviewer(serde_json::json!({ "skills": ["two words"] }))] })
            )
            .await),
        "Invalid"
    );
    let own = make_config(&b.areas, "own");
    assert_eq!(
        b.ok(
            &p.id,
            serde_json::json!({ "claude_config_ids": [own, own] })
        )
        .await
        .claude_config_ids,
        Some(vec![own.clone()])
    );
    assert_eq!(
        b.ok(&p.id, serde_json::json!({ "claude_config_ids": [] }))
            .await
            .claude_config_ids,
        None
    );
}

#[tokio::test]
async fn leaves_a_new_folder_to_relocation() {
    let b = board();
    let p = b.make("x").await;
    // A new folder is relocation's (`huntaway_git::relocation`): `Projects.update` refuses it as Invalid, as the
    // TypeScript's does.
    assert_eq!(
        tag(b
            .update(
                &p.id,
                serde_json::json!({ "repo_path": b.path("y"), "move_repo": true })
            )
            .await),
        "Invalid"
    );
    assert_eq!(
        tag(b
            .update(&p.id, serde_json::json!({ "move_repo": true }))
            .await),
        "Invalid"
    );
    assert_eq!(
        b.ok(
            &p.id,
            serde_json::json!({ "repo_path": p.repo_path, "name": "z" })
        )
        .await
        .name,
        "z",
        "its own folder is no change"
    );
    // A preview shows a new folder as given, and changes nothing.
    let patch: ProjectPatch =
        serde_json::from_value(serde_json::json!({ "repo_path": b.path("y"), "name": "w" }))
            .unwrap();
    let mut watch = b.watch();
    let seen = b.areas.projects_preview(&p.id, &patch).await.unwrap();
    assert_eq!((seen.name.as_str(), seen.repo_path), ("w", b.path("y")));
    assert_eq!(b.areas.projects_get(&p.id).unwrap().name, "z");
    assert!(
        watch.try_recv().is_err(),
        "a preview's event is rolled back"
    );
}

#[tokio::test]
async fn deleting_a_project_deletes_its_tasks_and_data_folder_never_its_repository() {
    let b = board();
    let p = b.make("x").await;
    b.insert_task("t", &p);
    let mut watch = b.watch();
    b.areas.projects_delete(&p.id).await.unwrap();
    let event = watch.try_recv().unwrap();
    assert_eq!(event.kind(), "project_deleted");
    assert_eq!(event.0["id"], p.id.as_str());
    let left: i64 = b
        .areas
        .db
        .read(|c| c.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(left, 0);
    assert!(!b.areas.data.project_dir(&p.id).exists());
    assert!(Path::new(&p.repo_path).exists());
    assert_eq!(
        b.areas.projects_delete(&p.id).await,
        Err(Fail::Error(RpcError::not_found("project", p.id.as_str())))
    );
}

#[tokio::test]
async fn deleting_a_project_is_refused_while_its_agents_run() {
    let b = board();
    let p = b.make("x").await;
    b.insert_task("t", &p);
    b.sql("UPDATE tasks SET running = 1");
    assert_eq!(
        reason(b.areas.projects_delete(&p.id).await),
        "agent_running"
    );
    assert!(b.areas.projects_get(&p.id).is_ok());
    // Its tasks' worktrees are the server's to remove first (`Worktrees::clear_project`): the board deletes it.
    b.sql("UPDATE tasks SET running = 0, worktree_path = '/somewhere'");
    b.areas.projects_delete(&p.id).await.unwrap();
    assert_eq!(tag(b.areas.projects_get(&p.id)), "NotFound");
}

#[tokio::test]
async fn deleting_a_project_keeps_its_folder_if_another_uses_it() {
    let b = board();
    let a = b.make("a").await;
    let c = b.make("b").await;
    let shared = b.areas.data.project_dir(&a.id).join("shared");
    b.ok(
        &c.id,
        serde_json::json!({ "worktrees_root": shared.to_string_lossy() }),
    )
    .await;
    b.areas.projects_delete(&a.id).await.unwrap();
    assert!(b.areas.data.project_dir(&a.id).exists());
    b.areas.projects_delete(&c.id).await.unwrap();
    assert!(!b.areas.data.project_dir(&c.id).exists());
}

// HA-47
#[test]
fn keeps_a_folder_for_a_path_in_it_through_a_symbolic_link() {
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    std::fs::create_dir_all(t.join("real/projects/x")).unwrap();
    std::os::unix::fs::symlink(t.join("real"), t.join("link")).unwrap();
    let dir = t.join("link/projects/x");
    let d = dir.to_string_lossy().into_owned();
    remove_unused_dir(&dir, &[format!("{d}/worktrees")], "project");
    assert!(t.join("real/projects/x").exists());
    remove_unused_dir(
        &dir,
        &[t.join("elsewhere").to_string_lossy().into_owned()],
        "project",
    );
    assert!(!t.join("real/projects/x").exists());
}

#[tokio::test]
async fn branches_are_newest_first_and_remote_only_ones_named_with_their_remote() {
    let b = board();
    let repo = git_repo(b.dir.path());
    git(&repo, &["branch", "feature"]);
    git(
        &repo,
        &["update-ref", "refs/remotes/origin/feature", "HEAD"],
    );
    git(
        &repo,
        &["update-ref", "refs/remotes/origin/only-there", "HEAD"],
    );
    git(
        &repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/feature",
        ],
    );
    let p = b
        .areas
        .projects_create(&new_project(&b.profile, None, &repo))
        .await
        .unwrap();
    let names: Vec<(String, bool)> = b
        .areas
        .projects_branches(&p.id)
        .await
        .unwrap()
        .into_iter()
        .map(|br| (br.name, br.remote))
        .collect();
    assert!(names.contains(&("main".into(), false)));
    assert!(names.contains(&("feature".into(), false)));
    assert!(names.contains(&("origin/only-there".into(), true)));
    assert!(
        !names
            .iter()
            .any(|(n, _)| n == "origin/feature" || n == "origin/HEAD")
    );
}

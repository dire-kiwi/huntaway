//! The tasks' branches and worktrees, on repositories made for each test.

use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

use super::run::git;
use super::{base, changes, checkpoints, relocation, restack, view, worktrees};
use crate::contract::types::*;
use crate::platform::changes::Actor;
use crate::testing::{Board, board};
use crate::{projects, tasks, threads};

pub fn sh(dir: &str, args: &[&str]) -> String {
    let name = |c: &mut Command| {
        c.env("GIT_CONFIG_GLOBAL", "/dev/null").envs([
            ("GIT_AUTHOR_NAME", "A"),
            ("GIT_AUTHOR_EMAIL", "a@x"),
            ("GIT_COMMITTER_NAME", "A"),
            ("GIT_COMMITTER_EMAIL", "a@x"),
        ]);
    };
    let mut c = Command::new("git");
    name(c.args(["-C", dir]).args(args));
    let out = c.output().expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}
pub fn commit(dir: &str, file: &str, text: &str) -> String {
    std::fs::write(Path::new(dir).join(file), text).unwrap();
    sh(dir, &["add", "-A"]);
    sh(dir, &["commit", "-q", "-m", file]);
    sh(dir, &["rev-parse", "HEAD"])
}

pub struct Repo {
    pub board: Board,
    pub project: Project,
    /// Where it is, and the one it is pushed to.
    pub dir: String,
    pub origin: String,
}
pub async fn repo() -> Repo {
    let board = board().await;
    let root = Path::new(&board.config.home).canonicalize().unwrap().to_string_lossy().into_owned();
    let (dir, origin) = (format!("{root}/repo"), format!("{root}/origin.git"));
    std::fs::create_dir_all(&dir).unwrap();
    sh(&dir, &["init", "-q", "-b", "main"]);
    sh(&dir, &["config", "user.name", "Me"]);
    sh(&dir, &["config", "user.email", "me@x"]);
    commit(&dir, "a.txt", "one\n");
    sh(&dir, &["init", "-q", "--bare", "-b", "main", &origin]);
    sh(&dir, &["remote", "add", "origin", &origin]);
    sh(&dir, &["push", "-q", "-u", "origin", "main"]);
    let new = serde_json::from_value(json!({"profile_id": "p", "name": "Repo", "repo_path": dir})).unwrap();
    let project = projects::create(&board, &new).await.unwrap();
    Repo { board, project, dir, origin }
}
impl Repo {
    pub async fn task(&self, more: Value) -> Task {
        let mut new = json!({"project_id": self.project.id, "title": "A task", "use_worktree": true});
        new.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        tasks::create(&self.board, &serde_json::from_value(new).unwrap(), &Actor::User).await.unwrap()
    }
    pub async fn ready(&self, more: Value) -> Task {
        let task = self.task(more).await;
        worktrees::setup(&self.board, &task.id, true).await.unwrap()
    }
    pub fn now(&self, t: &Task) -> Task {
        tasks::get(&self.board, &t.id).unwrap()
    }
    pub async fn update(&self, t: &Task, patch: Value) -> Task {
        tasks::update(&self.board, &t.id, &serde_json::from_value(patch).unwrap(), &Actor::User).await.unwrap()
    }
    pub fn notices(&self, t: &Task) -> Vec<String> {
        let page = threads::page(&self.board, &t.id, i64::MAX, 100).unwrap();
        page["items"].as_array().unwrap().iter().filter_map(|i| i["text"].as_str().map(str::to_owned)).collect()
    }
}
pub fn wt(t: &Task) -> &str {
    t.worktree_path.as_deref().expect("a worktree")
}
pub fn branch(t: &Task) -> &str {
    t.branch.as_deref().expect("a branch")
}

#[tokio::test]
async fn a_worktree_is_made_from_the_newest_base_and_kept_while_it_has_work() {
    let r = repo().await;
    // Pushed by somebody else since.
    let other = format!("{}/other", r.board.config.home);
    sh(&r.dir, &["clone", "-q", &r.origin, &other]);
    let theirs = commit(&other, "b.txt", "theirs\n");
    sh(&other, &["push", "-q", "origin", "main"]);

    let t = r.ready(json!({})).await;
    assert_eq!((branch(&t), t.base_branch.as_deref(), t.worktree_state), ("ia/rep-1-a-task", Some("main"), WorktreeState::Ready));
    assert_eq!(sh(wt(&t), &["rev-parse", "HEAD"]), theirs);
    assert!(!base::has_work_to_merge(&r.board, &t).await.unwrap());

    std::fs::write(format!("{}/new.txt", wt(&t)), "x\n").unwrap();
    let diff = base::diff(&r.board, &t.id).await.unwrap();
    assert!(json!(diff).to_string().contains("+x"), "{diff:?}");
    let refused = worktrees::teardown(&r.board, &t.id, false, false, true).await.unwrap_err();
    assert!(refused.text().contains("uncommitted"), "{}", refused.text());
    commit(wt(&t), "new.txt", "x\n");
    assert!(base::has_work_to_merge(&r.board, &t).await.unwrap());

    let gone = worktrees::teardown(&r.board, &t.id, false, false, true).await.unwrap();
    assert_eq!((gone.worktree_state, gone.worktree_path.as_deref()), (WorktreeState::None, None));
    assert!(!Path::new(wt(&t)).exists());
    let again = worktrees::setup(&r.board, &t.id, true).await.unwrap();
    assert_eq!(branch(&again), branch(&t), "its branch is taken up again");
    assert!(Path::new(wt(&again)).join("new.txt").exists());
}

#[tokio::test]
async fn a_level_goes_onto_what_the_one_below_was_merged_into() {
    let r = repo().await;
    let below = r.ready(json!({"title": "Below"})).await;
    commit(wt(&below), "below.txt", "below\n");
    let level = r.ready(json!({"title": "Level", "start_from": {"type": "task", "task_id": below.id}})).await;
    let above = r.ready(json!({"title": "Above", "start_from": {"type": "task", "task_id": level.id}})).await;
    commit(wt(&level), "level.txt", "level\n");
    sh(wt(&level), &["push", "-q", "-u", "origin", branch(&level)]);
    commit(wt(&above), "above.txt", "above\n");

    // Squashed, as GitHub does it.
    sh(&r.dir, &["merge", "-q", "--squash", branch(&below)]);
    sh(&r.dir, &["commit", "-q", "-m", "Below"]);
    sh(&r.dir, &["push", "-q", "origin", "main"]);
    let merged = r.update(&below, json!({"status": "done", "resolution": "done"})).await;
    restack::dependants(&r.board, &merged).await.unwrap();
    restack::settled(&r.board, &level.id).await;
    restack::settled(&r.board, &above.id).await;

    let (level, above) = (r.now(&level), r.now(&above));
    assert_eq!((level.restack, level.base_branch.as_deref()), (None, Some("main")), "{:?}", r.notices(&level));
    let own = |t: &Task, from: &str| sh(wt(t), &["log", "--format=%s", &format!("{from}..HEAD")]);
    assert_eq!(own(&level, "main"), "level.txt");
    assert_eq!(sh(&r.origin, &["rev-parse", branch(&level)]), sh(wt(&level), &["rev-parse", "HEAD"]), "and pushed");
    assert_eq!(own(&above, "main"), "above.txt\nlevel.txt", "{:?}", r.notices(&above));
    assert_eq!(sh(&r.dir, &["rev-parse", &changes::start_ref(&level.id)]), sh(&r.dir, &["rev-parse", "main"]));
    assert!(r.notices(&level).iter().any(|n| n == "Restacked onto main: 1 commit of its own rebased and pushed to origin"));
}

#[tokio::test]
async fn a_restack_that_conflicts_is_left_to_the_agent_and_then_to_the_user() {
    let r = repo().await;
    let below = r.ready(json!({"title": "Below"})).await;
    commit(wt(&below), "below.txt", "below\n");
    let level = r.ready(json!({"title": "Level", "start_from": {"type": "task", "task_id": below.id}})).await;
    let head = commit(wt(&level), "a.txt", "level\n");
    commit(&r.dir, "a.txt", "main\n");
    sh(&r.dir, &["push", "-q", "origin", "main"]);
    let merged = r.update(&below, json!({"status": "done", "resolution": "done"})).await;
    let mut changes = r.board.changes.take().unwrap();
    restack::dependants(&r.board, &merged).await.unwrap();
    let asked = loop {
        if let crate::platform::changes::Change::RestackAsk { text, .. } = changes.recv().await.unwrap() {
            break text;
        }
    };
    assert!(asked.contains("its commits conflict with it") && asked.contains("git rebase --onto"), "{asked}");
    assert_eq!((r.now(&level).restack, sh(wt(&level), &["rev-parse", "HEAD"])), (Some(AssistantTaskRestack::Conflict), head));
    restack::schedule(&r.board, &level.id).unwrap();
    restack::settled(&r.board, &level.id).await;
    let level = r.now(&level);
    assert_eq!(level.status, Status::NeedsAttention);
    assert_eq!(level.attention_reason.as_deref(), Some("Couldn't restack it onto main: its commits conflict with it"));
}

#[tokio::test]
async fn a_moved_repository_keeps_its_worktrees() {
    let r = repo().await;
    let t = r.ready(json!({})).await;
    commit(wt(&t), "new.txt", "x\n");
    let to = format!("{}/elsewhere", r.board.config.home);
    let patch = |more: Value| serde_json::from_value::<ProjectPatch>(more).unwrap();
    let not_there = relocation::update(&r.board, &r.project.id, &patch(json!({"repo_path": to}))).await.unwrap_err();
    assert!(not_there.text().contains("isn't a folder"), "{}", not_there.text());
    std::fs::create_dir(&to).unwrap();
    let not_it = relocation::update(&r.board, &r.project.id, &patch(json!({"repo_path": to}))).await.unwrap_err();
    assert!(not_it.text().contains("still at"), "{}", not_it.text());
    std::fs::remove_dir(&to).unwrap();

    let held = relocation::hold(&r.board, &r.project.id).await;
    let move_it = patch(json!({"repo_path": to, "move_repo": true, "name": "Moved"}));
    assert!(relocation::update(&r.board, &r.project.id, &move_it).await.unwrap_err().text().contains("being set up"));
    drop(held);
    let moved = relocation::update(&r.board, &r.project.id, &move_it).await.unwrap();
    assert_eq!((moved.name.as_str(), projects::canonical(&to)), ("Moved", moved.repo_path.clone()));
    assert!(!Path::new(&r.dir).exists());
    let t = r.now(&t);
    assert_eq!(sh(wt(&t), &["log", "-1", "--format=%s"]), "new.txt");
    assert!(git(&r.board, &moved.repo_path).has_worktree(wt(&t)).await);
}

#[tokio::test]
async fn the_changes_tab_stages_commits_and_stashes() {
    let r = repo().await;
    let t = r.ready(json!({})).await;
    let of = |more: Value| {
        let mut p = json!({"id": t.id});
        p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        p
    };
    std::fs::write(format!("{}/a.txt", wt(&t)), "two\n").unwrap();
    std::fs::write(format!("{}/sp ace.txt", wt(&t)), "x\n").unwrap();
    let status = json!(view::status(&r.board, &t.id).await.unwrap());
    assert_eq!((status["files"][0]["path"].as_str(), status["branch"].as_str()), (Some("a.txt"), t.branch.as_deref()), "{status}");
    view::stage(&r.board, &t.id, &["sp ace.txt".to_owned()]).await.unwrap();
    let head = view::commit(&r.board, &serde_json::from_value(of(json!({"message": "Add it"}))).unwrap()).await.unwrap();
    assert_eq!(sh(wt(&t), &["rev-parse", "HEAD"]), head);
    assert_eq!(sh(wt(&t), &["show", "--name-only", "--format=%s"]), "Add it\n\nsp ace.txt");
    view::discard(&r.board, &serde_json::from_value(of(json!({"paths": ["a.txt"]}))).unwrap()).await.unwrap();
    assert_eq!(std::fs::read_to_string(format!("{}/a.txt", wt(&t))).unwrap(), "one\n");
    let outside = view::stage(&r.board, &t.id, &["../x".to_owned()]).await.unwrap_err();
    assert!(outside.text().contains("not a path in the repository"));
}

#[tokio::test]
async fn a_task_without_a_turn_has_none_to_go_back_to() {
    let r = repo().await;
    let t = r.ready(json!({})).await;
    let turns = checkpoints::turns(&r.board, &t.id).await.unwrap();
    assert_eq!(turns["turns"], json!([]), "{turns}");
    assert!(checkpoints::rewind(&r.board, &t.id, 1, false, false).await.is_err());
}

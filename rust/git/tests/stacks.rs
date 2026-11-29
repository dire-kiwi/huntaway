//! Stacks on the git area's services (HE-141, R5.5): the restack cases of apps/server/src/merge/Stacks.test.ts and the
//! cases of github/GhStacks.test.ts, on real git and the Rust fake gh. Levels are tasks with worktrees on a repository
//! whose `origin` is a bare one in a temp folder; a level below is merged as GitHub squash-merges one.
//!
//! No reactor runs here: where the TypeScript's reactor acts on a change (a level merged, a pull request set), the test
//! calls what the reactor calls (`Restack::reconcile_dependants`, `GhStacks::link`); a restack's `RestackAsk` is read
//! off the reactor's queue rather than sent to the agent (`MergeTargets.askToRestack`, the flow area's). Left to the
//! flow area's tests, as they need `MergeTargets` or `Merges`: "a waiting level merges once restacked", "a restacked
//! level's agent is told it goes where the level below went", "a waiting level can be talked to without holding a
//! merge slot", and the "where held tasks go now" and whole-stack cases. "Unstacked before its pull request is
//! retargeted" sends the level onward with the columns `MergeTargets.setTarget`'s `onward` writes, then schedules it.

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use huntaway_board::Areas;
use huntaway_board::tasks::columns::TaskColumns as Columns;
use huntaway_board::tasks::lanes::{StackState, stack_state, stack_waits};
use huntaway_board::tasks::repo as task_repo;
use huntaway_git::Git;
use huntaway_git::github::access::GitHubAccessLive;
use huntaway_git::github::gh::{Gh, GhConfig};
use huntaway_git::github::stacks::{GhStacks, GitHubAccessStacked};
use huntaway_git::github_access::{GitHubAccess, NoGitHub};
use huntaway_git::restack::Restack;
use huntaway_git::worktree::changes::start_ref;
use huntaway_platform::changes::{Actor, Change};
use huntaway_protocol::contracts::{Resolution, StartFrom as WireStart, Status, Task, TaskRestack};
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::json::{Resolution as RowResolution, StartFrom, Status as RowStatus};
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::task::TaskRow;
use serde_json::{Value, json};
use tempfile::TempDir;

// ---- the board ----------------------------------------------------------------------------------------------

/// A fake GitHub in a temp folder: its state's file and the `gh` that answers from it.
struct FakeGitHub {
    _dir: TempDir,
    path: PathBuf,
    bin: String,
}

impl FakeGitHub {
    fn new(state: Value) -> FakeGitHub {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("github.json");
        std::fs::write(&path, serde_json::to_string(&state).unwrap()).unwrap();
        let bin = dir.path().join("gh");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\nHUNTAWAY_FAKE_GH_STATE='{}' exec '{}' \"$@\"\n",
                path.display(),
                env!("CARGO_BIN_EXE_fake-gh")
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeGitHub {
            bin: bin.to_string_lossy().into_owned(),
            _dir: dir,
            path,
        }
    }

    fn state(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(&self.path).unwrap()).unwrap()
    }

    fn update(&self, f: impl FnOnce(&mut Value)) {
        let mut s = self.state();
        f(&mut s);
        std::fs::write(&self.path, serde_json::to_string(&s).unwrap()).unwrap();
    }

    /// The calls' arguments, joined, gh's help reads aside.
    fn asked(&self) -> Vec<String> {
        self.state()["calls"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|c| {
                c["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a.as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .filter(|a| !a.contains("--help"))
            .collect()
    }

    fn posts(&self) -> Vec<String> {
        self.asked()
            .into_iter()
            .filter(|c| c.contains("POST"))
            .collect()
    }

    fn pull(&self, repo: &str, n: i64) -> Value {
        self.state()["repos"][repo]["pulls"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["number"] == json!(n))
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// The repository `o/r`'s pull requests and stacks.
    fn set_pulls(&self, pulls: Vec<Value>, stacks: Value) {
        self.update(|s| s["repos"] = json!({ "o/r": { "pulls": pulls, "stacks": stacks } }));
    }
}

fn me() -> Value {
    json!({ "host": "github.com", "login": "me", "token": "tok-me", "active": true })
}

fn url(n: i64) -> String {
    format!("https://github.com/o/r/pull/{n}")
}

/// A pull request of `t`'s branch into `base`, with `more`.
fn pull_of(n: i64, t: &TaskRow, base: &str, more: Value) -> Value {
    let mut p = json!({ "title": format!("PR {n}"), "body": "", "state": "OPEN", "base": base, "number": n,
                        "head": t.branch.clone().unwrap() });
    if let Value::Object(m) = more {
        for (k, v) in m {
            p[k] = v;
        }
    }
    p
}

fn gh_over(fake: &FakeGitHub) -> (Arc<Gh>, TempDir) {
    let root = tempfile::tempdir().unwrap();
    let agent_env: Vec<(String, Option<String>)> = GIT_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
        .collect();
    let config = GhConfig {
        gh_bin: fake.bin.clone(),
        path: std::env::var("PATH").unwrap_or_default(),
        cache_dir: root.path().join("cache"),
        data_dir: root.path().join("data"),
        exe: None,
        home: root.path().to_string_lossy().into_owned(),
        agent_env: agent_env.clone(),
    };
    (Arc::new(Gh::new(config, Git::new(agent_env))), root)
}

/// The git area's board with the board's `Tasks.change` (`Areas`), the restack, and GitHub's stacks over the fake gh.
struct Stacks {
    b: TestBoard,
    areas: Arc<Areas>,
    restack: Arc<Restack>,
    stacks: Option<Arc<GhStacks>>,
    _root: Option<TempDir>,
}

fn board(fake: Option<&FakeGitHub>) -> Stacks {
    let (b, gh, root) = match fake {
        Some(f) => {
            let (gh, root) = gh_over(f);
            let b = TestBoard::with(
                Arc::new(GitHubAccessLive { gh: gh.clone() }),
                Some("/dev/null".into()),
            );
            (b, Some(gh), Some(root))
        }
        None => (TestBoard::new(), None, None),
    };
    let areas = Arc::new(Areas::new(
        b.db.clone(),
        DataDir::at(&b.data),
        PathBuf::from(&b.data),
        true,
    ));
    let stacks = gh
        .as_ref()
        .map(|gh| GhStacks::new(gh.clone(), b.base.clone(), areas.clone()));
    let access: Arc<dyn GitHubAccess> = match (&gh, &stacks) {
        (Some(gh), Some(stacks)) => Arc::new(GitHubAccessStacked {
            live: GitHubAccessLive { gh: gh.clone() },
            stacks: stacks.clone(),
        }),
        _ => Arc::new(NoGitHub),
    };
    let restack = Restack::new(b.base.clone(), b.worktrees.clone(), areas.clone(), access);
    Stacks {
        b,
        areas,
        restack,
        stacks,
        _root: root,
    }
}

impl Stacks {
    /// A project "X" on a repository on master with a bare `origin` it's pushed to (none without `remote`): (project,
    /// repo, remote).
    fn project(&self, remote: bool) -> (ProjectRow, String, String) {
        let repo = self.b.repo_on_master(None);
        let bare = format!("{}/remote.git", self.b.temp_dir());
        if remote {
            git(
                &self.b.temp_dir(),
                &["init", "-q", "--bare", "-b", "master", &bare],
            );
            git(&repo, &["remote", "add", "origin", &bare]);
            git(&repo, &["push", "-q", "-u", "origin", "master"]);
        }
        (self.b.project_on(&repo, "X"), repo, bare)
    }

    /// A task (stacked on `on`, if given) with a commit writing `file`, its branch pushed to origin if `push`.
    async fn level(
        &self,
        p: &ProjectRow,
        title: &str,
        file: &str,
        on: Option<&TaskRow>,
        push: bool,
    ) -> TaskRow {
        let made = self.b.task_with(p, title, |t| {
            if let Some(on) = on {
                t.start_from = Some(StartFrom::Task {
                    task_id: on.id.clone(),
                });
            }
        });
        let t = self.b.set_up(&made.id).await.unwrap();
        let wt = t.worktree_path.clone().unwrap();
        write(&format!("{wt}/{file}"), &format!("{title}\n"));
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-q", "-m", title]);
        if push {
            git(
                &wt,
                &["push", "-q", "-u", "origin", t.branch.as_deref().unwrap()],
            );
        }
        self.b.get(&t.id)
    }

    fn task(&self, id: &str) -> Task {
        self.areas
            .db
            .read(|c| task_repo::get(c, id))
            .unwrap()
            .unwrap()
    }

    fn rows(&self, p: &ProjectRow) -> Vec<Task> {
        self.areas
            .db
            .read(|c| task_repo::project_tasks(c, &p.id))
            .unwrap()
    }

    /// Moves `id` to Done (merged, unless `resolution` says otherwise), and what the reactor does then: the levels on
    /// it are restacked.
    async fn done(&self, id: &str, resolution: Option<RowResolution>) {
        self.b.set(id, |t| {
            t.status = RowStatus::Done;
            t.resolution = resolution;
        });
        let t = self.task(id);
        if huntaway_board::tasks::checks::merged(&t) {
            self.restack.reconcile_dependants(&t).await;
        }
    }

    /// Until the restacks of `ids` (and those they led to) and GitHub's links are over.
    async fn restacked(&self, ids: &[&str]) {
        for _ in 0..4 {
            for id in ids {
                self.restack.settled(id).await;
            }
            if let Some(s) = &self.stacks {
                s.settled().await;
            }
        }
    }

    /// The `RestackAsk`s offered so far, as (task, text, reason); the rest of the queue let go.
    fn asks(&self) -> Vec<(String, String, String)> {
        let mut out = vec![];
        loop {
            let next = futures_now(self.areas.changes.take());
            let Some(change) = next else { return out };
            self.areas.changes.done();
            if let Change::RestackAsk { task, text, reason } = change {
                out.push((task, text, reason));
            }
        }
    }

    /// Sets the task's pull request as `update_task` does, and waits for the links it led to (the reactor's step).
    async fn set_pr(&self, id: &str, n: i64) {
        self.change(id, |c| c.pr_url = Some(Some(url(n)))).await;
        let stacks = self.stacks.as_ref().unwrap();
        stacks.link(id);
        stacks.settled().await;
    }

    async fn change(&self, id: &str, f: impl FnOnce(&mut Columns)) -> Task {
        let mut c = Columns::default();
        f(&mut c);
        self.areas
            .tasks_change(id, |_| Some(c), &Actor::User)
            .await
            .unwrap()
    }
}

/// A future's output if it's ready now (the reactor's queue drained without waiting).
fn futures_now<F: std::future::Future>(f: F) -> Option<F::Output> {
    let waker = std::task::Waker::noop();
    let mut cx = std::task::Context::from_waker(waker);
    let mut f = std::pin::pin!(f);
    match f.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(v) => Some(v),
        std::task::Poll::Pending => None,
    }
}

/// Squash `t`'s branch (as on origin) into origin's master, as GitHub's squash merge does: the new master.
fn squash_merge(repo: &str, t: &TaskRow) -> String {
    git(repo, &["fetch", "-q", "origin"]);
    let branch = t.branch.clone().unwrap();
    let tree = git(repo, &["rev-parse", &format!("origin/{branch}^{{tree}}")]);
    let sha = git(
        repo,
        &[
            "commit-tree",
            &tree,
            "-p",
            "origin/master",
            "-m",
            &format!("{} (#1)", t.title),
        ],
    );
    git(
        repo,
        &["push", "-q", "origin", &format!("{sha}:refs/heads/master")],
    );
    sha
}

/// The subjects of the commits on `rev` that `base` doesn't have, oldest first.
fn own(repo: &str, base: &str, rev: &str) -> Vec<String> {
    git(
        repo,
        &["log", "--reverse", "--format=%s", &format!("{base}..{rev}")],
    )
    .lines()
    .filter(|l| !l.is_empty())
    .map(str::to_owned)
    .collect()
}

fn branch(t: &TaskRow) -> String {
    t.branch.clone().unwrap()
}

// ---- restacking (Stacks.test.ts) ----------------------------------------------------------------------------

#[tokio::test]
async fn a_squash_merged_level_below_restacks_the_level_above_onto_where_it_went() {
    let s = board(None);
    let (p, repo, remote) = s.project(true);
    let low = s.level(&p, "Low", "low.txt", None, true).await;
    let up = s.level(&p, "Up", "up.txt", Some(&low), true).await;
    assert_eq!(rev(&repo, &start_ref(&up.id)), rev(&repo, &branch(&low)));
    let squash = squash_merge(&repo, &low);
    s.done(&low.id, None).await;
    s.restacked(&[&up.id]).await;
    let t = s.task(&up.id);
    assert_eq!(t.restack, None);
    assert_eq!(t.base_branch.as_deref(), Some("master"));
    assert_eq!(stack_state(&s.rows(&p), &t), StackState::Merged);
    // Only its own commit, on the squash; pushed (the lease held), and its worktree moved with it.
    let b = branch(&up);
    assert_eq!(own(&repo, "origin/master", &b), ["Up"]);
    assert_eq!(rev(&repo, &format!("{b}^")), squash);
    assert_eq!(git(&remote, &["rev-parse", &b]), rev(&repo, &b));
    let wt = up.worktree_path.clone().unwrap();
    assert_eq!(rev(&wt, "HEAD"), rev(&repo, &b));
    assert_eq!(git(&wt, &["status", "--porcelain"]), "");
    assert_eq!(rev(&repo, &start_ref(&up.id)), squash);
    assert!(
        s.b.notices(&up.id).iter().any(|n| n.starts_with(
            "Restacked onto master: 1 commit of its own rebased and pushed to origin"
        )),
        "{}",
        s.b.log(&up.id)
    );
    assert!(s.b.notices(&up.id).contains(
        &"X-1, which this task lands after, was merged: restacking it onto master".to_owned()
    ));
    // gh pr create goes to the project's base branch now.
    assert_eq!(
        git(
            &repo,
            &[
                "config",
                "--default",
                "",
                &format!("branch.{b}.gh-merge-base")
            ]
        ),
        ""
    );
}

#[tokio::test]
async fn a_restack_doesnt_push_to_another_branch_its_branch_tracks() {
    let s = board(None);
    let (p, repo, remote) = s.project(true);
    let low = s.level(&p, "Low", "low.txt", None, true).await;
    let up = s.level(&p, "Up", "up.txt", Some(&low), false).await;
    git(
        up.worktree_path.as_deref().unwrap(),
        &["push", "-q", "-u", "origin", "HEAD:refs/heads/shared"],
    );
    let shared = git(&remote, &["rev-parse", "shared"]);
    squash_merge(&repo, &low);
    s.done(&low.id, None).await;
    s.restacked(&[&up.id]).await;
    assert_eq!(
        own(&repo, "origin/master", &branch(&up)),
        ["Up"],
        "restacked here"
    );
    assert_eq!(
        git(&remote, &["rev-parse", "shared"]),
        shared,
        "the branch it tracked wasn't pushed to"
    );
    assert!(s.b.notices(&up.id).iter().any(|n| n.starts_with(&format!(
        "Not pushing {} to refs/heads/shared on origin, which it tracks: that's another branch",
        branch(&up)
    ))));
}

#[tokio::test]
async fn a_three_level_stack_restacks_each_level_on_the_one_below_it() {
    let s = board(None);
    let (p, repo, remote) = s.project(true);
    let one = s.level(&p, "One", "one.txt", None, true).await;
    let two = s.level(&p, "Two", "two.txt", Some(&one), true).await;
    let three = s.level(&p, "Three", "three.txt", Some(&two), true).await;
    squash_merge(&repo, &one);
    s.done(&one.id, None).await;
    s.restacked(&[&two.id, &three.id]).await;
    let t2 = s.task(&two.id);
    let t3 = s.task(&three.id);
    assert_eq!(
        (t2.restack, t2.base_branch.as_deref()),
        (None, Some("master"))
    );
    // Three follows Two's new branch, still stacked on it, with neither One's commit nor Two's old one.
    assert_eq!(t3.restack, None);
    assert_eq!(t3.base_branch, two.branch);
    assert_eq!(stack_state(&s.rows(&p), &t3), StackState::Open);
    let b3 = branch(&three);
    assert_eq!(own(&repo, "origin/master", &b3), ["Two", "Three"]);
    assert_eq!(rev(&repo, &format!("{b3}^")), rev(&repo, &branch(&two)));
    assert_eq!(git(&remote, &["rev-parse", &b3]), rev(&repo, &b3));
    assert_eq!(rev(&repo, &start_ref(&three.id)), rev(&repo, &branch(&two)));
    // Two merges in turn (a plain merge this time): Three goes to master.
    git(
        &repo,
        &[
            "push",
            "-q",
            "origin",
            &format!("{}:refs/heads/master", branch(&two)),
        ],
    );
    s.done(&two.id, None).await;
    s.restacked(&[&three.id]).await;
    let t3 = s.task(&three.id);
    assert_eq!(
        (t3.restack, t3.base_branch.as_deref()),
        (None, Some("master"))
    );
    assert_eq!(stack_state(&s.rows(&p), &t3), StackState::Merged);
    assert_eq!(own(&repo, "origin/master", &b3), ["Three"]);
}

#[tokio::test]
async fn a_restack_that_conflicts_is_left_to_the_agent_then_to_the_user_and_a_run_end_finishes_it()
{
    let s = board(None);
    let (p, repo, _) = s.project(true);
    let low = s.level(&p, "Low", "low.txt", None, true).await;
    let up = s.level(&p, "Up", "low.txt", Some(&low), true).await;
    s.b.set(&up.id, |t| t.status = RowStatus::InReview);
    let head = rev(&repo, &branch(&up));
    // Low was squashed in with a change to the same file.
    git(&repo, &["fetch", "-q", "origin"]);
    let wt = format!("{}/wt", s.b.temp_dir());
    git(
        &repo,
        &["worktree", "add", "-q", "--detach", &wt, "origin/master"],
    );
    write(&format!("{wt}/low.txt"), "Low, as merged\n");
    git(&wt, &["add", "."]);
    git(&wt, &["commit", "-q", "-m", "Low (#1)"]);
    git(&wt, &["push", "-q", "origin", "HEAD:refs/heads/master"]);
    s.done(&low.id, None).await;
    s.restacked(&[&up.id]).await;
    let t = s.task(&up.id);
    // Nothing moved, and its agent is asked to do it (the reactor's `RestackAsk`).
    assert_eq!(t.restack, Some(TaskRestack::Conflict));
    assert_eq!(rev(&repo, &branch(&up)), head);
    assert_eq!(
        git(
            up.worktree_path.as_deref().unwrap(),
            &["status", "--porcelain"]
        ),
        ""
    );
    let asks = s.asks();
    assert_eq!(asks.len(), 1, "{asks:?}");
    let (task, asked, reason) = &asks[0];
    assert_eq!(task, &up.id);
    assert!(
        asked.contains(&format!(
            "couldn't restack its branch `{}` onto `master` itself: its commits conflict with it",
            branch(&up)
        )),
        "{asked}"
    );
    assert!(asked.contains(&start_ref(&up.id)));
    assert_eq!(
        reason,
        "Couldn't restack it onto master: its commits conflict with it"
    );
    // Its run ends with the restack still to do: the user's turn.
    s.restack.after_run(&up.id).await;
    s.restacked(&[&up.id]).await;
    let t = s.task(&up.id);
    assert_eq!(t.status, Status::NeedsAttention);
    assert_eq!(
        t.attention_reason.as_deref(),
        Some("Couldn't restack it onto master: its commits conflict with it")
    );
    assert!(stack_waits(&s.rows(&p), &t));
    assert!(s.asks().is_empty(), "asked once");
    // Once its agent has rebased and pushed it, the next run's end finishes the restack.
    let uwt = up.worktree_path.clone().unwrap();
    git(&uwt, &["fetch", "-q", "origin"]);
    git(&uwt, &["reset", "-q", "--hard", "origin/master"]);
    write(&format!("{uwt}/low.txt"), "Up\n");
    git(&uwt, &["commit", "-q", "-am", "Up"]);
    git(&uwt, &["push", "-q", "-f", "origin", &branch(&up)]);
    s.restack.after_run(&up.id).await;
    s.restacked(&[&up.id]).await;
    let t = s.task(&up.id);
    assert_eq!(
        (t.restack, t.base_branch.as_deref()),
        (None, Some("master"))
    );
}

async fn left_to_the_agent(remote_ahead: bool) {
    let s = board(None);
    let (p, repo, remote) = s.project(true);
    let low = s.level(&p, "Low", "low.txt", None, true).await;
    let up = s.level(&p, "Up", "up.txt", Some(&low), true).await;
    let head = rev(&repo, &branch(&up));
    if remote_ahead {
        // Someone pushed to its branch from elsewhere.
        let other = format!("{}/other", s.b.temp_dir());
        git(
            &s.b.temp_dir(),
            &["clone", "-q", "-b", &branch(&up), &remote, &other],
        );
        write(&format!("{other}/more.txt"), "more\n");
        git(&other, &["add", "."]);
        git(&other, &["commit", "-q", "-m", "More"]);
        git(&other, &["push", "-q", "origin", &branch(&up)]);
    } else {
        write(
            &format!("{}/up.txt", up.worktree_path.as_deref().unwrap()),
            "changed\n",
        );
    }
    let remote_head = git(&remote, &["rev-parse", &branch(&up)]);
    squash_merge(&repo, &low);
    s.done(&low.id, None).await;
    s.restacked(&[&up.id]).await;
    let t = s.task(&up.id);
    assert_eq!(t.restack, Some(TaskRestack::Conflict));
    let asks = s.asks();
    let want = if remote_ahead {
        "has commits that aren't in"
    } else {
        "uncommitted changes"
    };
    assert!(asks.len() == 1 && asks[0].1.contains(want), "{asks:?}");
    assert_eq!(rev(&repo, &branch(&up)), head);
    assert_eq!(git(&remote, &["rev-parse", &branch(&up)]), remote_head);
}

#[tokio::test]
async fn a_restack_with_its_branchs_remote_ahead_is_left_to_the_agent() {
    left_to_the_agent(true).await;
}

#[tokio::test]
async fn a_restack_with_uncommitted_changes_is_left_to_the_agent() {
    left_to_the_agent(false).await;
}

#[tokio::test]
async fn a_level_with_no_remote_is_restacked_here() {
    let s = board(None);
    let (p, repo, _) = s.project(false);
    let low = s.level(&p, "Low", "low.txt", None, false).await;
    let up = s.level(&p, "Up", "up.txt", Some(&low), false).await;
    git(&repo, &["merge", "-q", "--squash", &branch(&low)]);
    git(&repo, &["commit", "-q", "-m", "Low (squashed)"]);
    s.done(&low.id, None).await;
    s.restacked(&[&up.id]).await;
    let t = s.task(&up.id);
    assert_eq!(
        (t.restack, t.base_branch.as_deref()),
        (None, Some("master"))
    );
    assert_eq!(own(&repo, "master", &branch(&up)), ["Up"]);
}

#[tokio::test]
async fn a_level_whose_agent_is_running_is_restacked_when_its_run_ends() {
    let s = board(None);
    let (p, repo, _) = s.project(true);
    let low = s.level(&p, "Low", "low.txt", None, true).await;
    let up = s.level(&p, "Up", "up.txt", Some(&low), true).await;
    squash_merge(&repo, &low);
    // Its agent is working.
    s.b.set(&up.id, |t| t.running = true);
    s.done(&low.id, None).await;
    s.restacked(&[&up.id]).await;
    assert_eq!(s.task(&up.id).restack, Some(TaskRestack::Due));
    s.b.set(&up.id, |t| t.running = false);
    s.restack.after_run(&up.id).await;
    s.restacked(&[&up.id]).await;
    let t = s.task(&up.id);
    assert_eq!(
        (t.restack, t.base_branch.as_deref()),
        (None, Some("master"))
    );
}

#[tokio::test]
async fn a_level_whose_reviewer_runs_waits_as_the_runs_area_says() {
    let s = board(None);
    let (p, repo, _) = s.project(true);
    let low = s.level(&p, "Low", "low.txt", None, true).await;
    let up = s.level(&p, "Up", "up.txt", Some(&low), true).await;
    squash_merge(&repo, &low);
    let running = Arc::new(std::sync::atomic::AtomicBool::new(true));
    s.restack.set_is_running(Arc::new({
        let running = running.clone();
        let id = up.id.clone();
        move |t: &str| t == id && running.load(std::sync::atomic::Ordering::SeqCst)
    }));
    s.done(&low.id, None).await;
    s.restacked(&[&up.id]).await;
    assert_eq!(s.task(&up.id).restack, Some(TaskRestack::Due));
    running.store(false, std::sync::atomic::Ordering::SeqCst);
    s.restack.after_run(&up.id).await;
    s.restacked(&[&up.id]).await;
    assert_eq!(s.task(&up.id).restack, None);
}

#[tokio::test]
async fn a_restack_due_when_the_server_stopped_is_done_after_a_restart() {
    let s = board(None);
    let (p, repo, _) = s.project(true);
    let low = s.level(&p, "Low", "low.txt", None, true).await;
    let up = s.level(&p, "Up", "up.txt", Some(&low), true).await;
    squash_merge(&repo, &low);
    // Merged and marked, as a restart finds it: nothing restacking it.
    s.b.set(&low.id, |t| {
        t.status = RowStatus::Done;
        t.resolution = Some(RowResolution::Done);
    });
    s.change(&up.id, |c| c.restack = Some(Some(TaskRestack::Due)))
        .await;
    s.restack.resume().await;
    s.restacked(&[&up.id]).await;
    let t = s.task(&up.id);
    assert_eq!(
        (t.restack, t.base_branch.as_deref()),
        (None, Some("master"))
    );
    assert_eq!(own(&repo, "origin/master", &branch(&up)), ["Up"]);
}

// ---- GitHub stacks (GhStacks.test.ts) -----------------------------------------------------------------------

#[tokio::test]
async fn a_levels_pull_request_is_linked_into_a_github_stack_with_the_one_below_a_second_isnt() {
    let fake = FakeGitHub::new(json!({ "accounts": [me()] }));
    let s = board(Some(&fake));
    let (p, _, _) = s.project(true);
    let low = s.level(&p, "Low", "low.txt", None, true).await;
    let up = s.level(&p, "Up", "up.txt", Some(&low), true).await;
    let other = s.level(&p, "Other", "other.txt", Some(&low), true).await;
    let lb = branch(&low);
    fake.set_pulls(
        vec![
            pull_of(2, &low, "master", json!({})),
            pull_of(3, &up, &lb, json!({})),
            pull_of(4, &other, &lb, json!({})),
        ],
        json!({}),
    );
    s.set_pr(&low.id, 2).await;
    // Up has no pull request yet.
    assert_eq!(s.task(&up.id).github_stack, None);
    s.set_pr(&up.id, 3).await;
    assert_eq!(s.task(&up.id).github_stack, Some(1));
    assert!(
        s.b.notices(&up.id).contains(
            &"Its pull request is stacked on X-1's on GitHub: https://github.com/o/r/stack/1"
                .to_owned()
        )
    );
    assert!(fake.asked().contains(
        &"api -X POST repos/o/r/stacks -F pull_requests[]=2 -F pull_requests[]=3".to_owned()
    ));
    // GitHub's stacks are single chains: Other's isn't linked, and lands after Low all the same.
    s.set_pr(&other.id, 4).await;
    assert_eq!(s.task(&other.id).github_stack, None);
    assert!(
        s.b.notices(&other.id).iter().any(
            |n| n.starts_with("X-1's pull request has another stacked on it on GitHub already")
        ),
        "{}",
        s.b.log(&other.id)
    );
    assert!(!fake.asked().iter().any(|c| c.contains("stacks/1/add")));
    // Said once, not on every change.
    s.change(&other.id, |c| c.title = Some("Other 2".into()))
        .await;
    s.change(&other.id, |c| c.pr_url = Some(None)).await;
    s.set_pr(&other.id, 4).await;
    assert_eq!(
        s.b.notices(&other.id)
            .iter()
            .filter(|n| n.contains("another stacked on it"))
            .count(),
        1
    );
}

#[tokio::test]
async fn a_level_below_is_linked_on_github_before_the_one_on_it_so_all_three_are_one_stack() {
    let fake = FakeGitHub::new(json!({ "accounts": [me()] }));
    let s = board(Some(&fake));
    let (p, _, _) = s.project(true);
    let one = s.level(&p, "One", "one.txt", None, true).await;
    let two = s.level(&p, "Two", "two.txt", Some(&one), true).await;
    let three = s.level(&p, "Three", "three.txt", Some(&two), true).await;
    fake.set_pulls(
        vec![
            pull_of(2, &one, "master", json!({})),
            pull_of(3, &two, &branch(&one), json!({})),
            pull_of(4, &three, &branch(&two), json!({})),
        ],
        json!({}),
    );
    // One's and Two's pull requests were set before (not linked), and Three's is set now.
    s.change(&one.id, |c| c.pr_url = Some(Some(url(2)))).await;
    s.change(&two.id, |c| c.pr_url = Some(Some(url(3)))).await;
    s.set_pr(&three.id, 4).await;
    assert_eq!(
        (s.task(&two.id).github_stack, s.task(&three.id).github_stack),
        (Some(1), Some(1))
    );
    assert_eq!(
        fake.posts(),
        [
            "api -X POST repos/o/r/stacks -F pull_requests[]=2 -F pull_requests[]=3",
            "api -X POST repos/o/r/stacks/1/add -F pull_requests[]=4"
        ]
    );
}

#[tokio::test]
async fn at_a_start_the_open_levels_whose_pull_requests_arent_in_a_github_stack_are_linked() {
    let fake = FakeGitHub::new(json!({ "accounts": [me()] }));
    let s = board(Some(&fake));
    let (p, _, _) = s.project(true);
    let one = s.level(&p, "One", "one.txt", None, true).await;
    let two = s.level(&p, "Two", "two.txt", Some(&one), true).await;
    let done = s.level(&p, "Done", "done.txt", Some(&one), true).await;
    fake.set_pulls(
        vec![
            pull_of(2, &one, "master", json!({})),
            pull_of(3, &two, &branch(&one), json!({})),
            pull_of(4, &done, &branch(&one), json!({})),
        ],
        json!({}),
    );
    // Set while the server was down: nothing linked them.
    s.change(&one.id, |c| c.pr_url = Some(Some(url(2)))).await;
    s.change(&two.id, |c| c.pr_url = Some(Some(url(3)))).await;
    s.change(&done.id, |c| {
        c.pr_url = Some(Some(url(4)));
        c.status = Some(Status::Done);
    })
    .await;
    let stacks = s.stacks.as_ref().unwrap();
    stacks.link_all();
    stacks.settled().await;
    assert_eq!(s.task(&two.id).github_stack, Some(1));
    // A level that's done isn't linked.
    assert_eq!(s.task(&done.id).github_stack, None);
    assert_eq!(
        fake.posts(),
        ["api -X POST repos/o/r/stacks -F pull_requests[]=2 -F pull_requests[]=3"]
    );
}

#[tokio::test]
async fn a_level_isnt_stacked_on_github_on_one_whose_base_will_change() {
    let fake = FakeGitHub::new(json!({ "accounts": [me()] }));
    let s = board(Some(&fake));
    let (p, _, _) = s.project(true);
    let one = s.level(&p, "One", "one.txt", None, true).await;
    let two = s.level(&p, "Two", "two.txt", Some(&one), true).await;
    let three = s.level(&p, "Three", "three.txt", Some(&two), true).await;
    // Two lands after One, and isn't in a stack on GitHub itself (One has no pull request).
    fake.set_pulls(
        vec![
            pull_of(3, &two, &branch(&one), json!({})),
            pull_of(4, &three, &branch(&two), json!({})),
        ],
        json!({}),
    );
    s.change(&two.id, |c| c.pr_url = Some(Some(url(3)))).await;
    s.set_pr(&three.id, 4).await;
    assert_eq!(s.task(&three.id).github_stack, None);
    assert!(
        s.b.notices(&three.id).iter().any(|n| n.starts_with(
            "X-2 isn't in a stack on GitHub itself, and its pull request's base changes once the task it lands after lands"
        )),
        "{}",
        s.b.log(&three.id)
    );
    assert!(fake.posts().is_empty());
}

#[tokio::test]
async fn a_level_in_a_github_stack_takes_in_githubs_restack_with_what_wasnt_pushed_on_top() {
    let fake = FakeGitHub::new(json!({ "accounts": [me()] }));
    let s = board(Some(&fake));
    let (p, repo, remote) = s.project(true);
    let low = s.level(&p, "Low", "low.txt", None, true).await;
    let up = s.level(&p, "Up", "up.txt", Some(&low), true).await;
    s.change(&up.id, |c| {
        c.pr_url = Some(Some(url(3)));
        c.github_stack = Some(Some(9));
    })
    .await;
    // A commit of Up's agent that isn't pushed yet.
    let wt = up.worktree_path.clone().unwrap();
    write(&format!("{wt}/up2.txt"), "Up 2\n");
    git(&wt, &["add", "."]);
    git(&wt, &["commit", "-q", "-m", "Up 2"]);
    // Low squash-merged; GitHub rebases Up's own commit onto it as another committer, and force-pushes it.
    git(&repo, &["fetch", "-q", "origin"]);
    let tree = git(
        &repo,
        &["rev-parse", &format!("origin/{}^{{tree}}", branch(&low))],
    );
    let squash = git(
        &repo,
        &[
            "commit-tree",
            &tree,
            "-p",
            "origin/master",
            "-m",
            "Low (#2)",
        ],
    );
    git(
        &repo,
        &[
            "push",
            "-q",
            "origin",
            &format!("{squash}:refs/heads/master"),
        ],
    );
    let gh = format!("{}/gh", s.b.temp_dir());
    git(&s.b.temp_dir(), &["clone", "-q", &remote, &gh]);
    git(
        &gh,
        &[
            "checkout",
            "-q",
            "-b",
            "gh",
            &format!("origin/{}", branch(&up)),
        ],
    );
    git(
        &gh,
        &[
            "-c",
            "user.name=GitHub",
            "-c",
            "user.email=noreply@github.com",
            "rebase",
            "-q",
            "--onto",
            "origin/master",
            &format!("origin/{}", branch(&low)),
        ],
    );
    let by_github = rev(&gh, "HEAD");
    git(
        &gh,
        &["push", "-q", "-f", "origin", &format!("gh:{}", branch(&up))],
    );
    fake.set_pulls(
        vec![
            pull_of(2, &low, "master", json!({ "state": "MERGED" })),
            pull_of(
                3,
                &up,
                "master",
                json!({ "headOid": by_github, "stack": 9 }),
            ),
        ],
        json!({ "9": [3] }),
    );
    s.done(&low.id, None).await;
    s.restacked(&[&up.id]).await;
    let t = s.task(&up.id);
    assert_eq!(
        (
            t.restack,
            t.base_branch.as_deref(),
            t.status == Status::NeedsAttention
        ),
        (None, Some("master"), false),
        "{}",
        s.b.log(&up.id)
    );
    // GitHub's commit, with the one that wasn't pushed on top of it, here, in its worktree and on the remote.
    let b = branch(&up);
    assert_eq!(rev(&repo, &format!("{b}^")), by_github);
    assert_eq!(rev(&repo, &format!("{by_github}^")), squash);
    assert_eq!(own(&repo, "origin/master", &b), ["Up", "Up 2"]);
    assert_eq!(git(&remote, &["rev-parse", &b]), rev(&repo, &b));
    assert_eq!(rev(&wt, "HEAD"), rev(&repo, &b));
    assert_eq!(rev(&repo, &start_ref(&up.id)), squash);
    assert!(s.b.notices(&up.id).iter().any(|n| n.starts_with(
        "GitHub restacked it onto master, and the board took that in (with the commits that weren't pushed yet on top)"
    )));
    // GitHub retargeted its pull request already.
    assert!(!fake.asked().iter().any(|c| c.starts_with("pr edit")));
}

async fn unstacked_before_retarget(recorded: bool) {
    let fake = FakeGitHub::new(json!({ "accounts": [me()] }));
    let s = board(Some(&fake));
    let (p, repo, _) = s.project(true);
    let low = s.level(&p, "Low", "low.txt", None, true).await;
    let up = s.level(&p, "Up", "up.txt", Some(&low), true).await;
    fake.set_pulls(
        vec![
            pull_of(2, &low, "master", json!({ "stack": 9 })),
            pull_of(3, &up, &branch(&low), json!({ "stack": 9 })),
        ],
        json!({ "9": [2, 3] }),
    );
    // Not through update_task, which would try to link it.
    s.change(&up.id, |c| {
        c.pr_url = Some(Some(url(3)));
        c.github_stack = Some(recorded.then_some(9));
    })
    .await;
    s.done(&low.id, Some(RowResolution::WontFix)).await;
    // Sent onward, as `MergeTargets.setTarget(id, "onward")` sends a level on a closed one: from where its own work
    // starts, to where that one was going, restacked there.
    let start = rev(&repo, &start_ref(&up.id));
    s.change(&up.id, |c| {
        c.start_from = Some(Some(WireStart::Commit { commit: start }));
        c.base_branch = Some(Some("master".into()));
        c.restack = Some(Some(TaskRestack::Due));
    })
    .await;
    s.restack.schedule(&up.id);
    s.restacked(&[&up.id]).await;
    let calls = fake.asked();
    let unstack = calls
        .iter()
        .position(|c| c == "api -X POST repos/o/r/stacks/9/unstack");
    let edit = calls
        .iter()
        .position(|c| *c == format!("pr edit {} --base master", url(3)));
    assert!(
        matches!((unstack, edit), (Some(u), Some(e)) if u < e),
        "{}",
        calls.join("\n")
    );
    assert_eq!(s.task(&up.id).github_stack, None);
    assert_eq!(fake.pull("o/r", 3)["base"], json!("master"));
    assert!(
        s.b.notices(&up.id)
            .iter()
            .any(|n| n.contains("its pull request targets master now")),
        "{}",
        s.b.log(&up.id)
    );
    assert_eq!(
        s.task(&low.id).resolution,
        Some(Resolution::WontFix),
        "closed, not merged"
    );
}

#[tokio::test]
async fn a_level_in_a_github_stack_is_unstacked_before_its_pull_request_is_retargeted_recorded() {
    unstacked_before_retarget(true).await;
}

#[tokio::test]
async fn a_level_in_a_github_stack_is_unstacked_before_its_pull_request_is_retargeted_not_recorded()
{
    unstacked_before_retarget(false).await;
}

#[tokio::test]
async fn githubs_restack_wait_gives_up_after_its_time() {
    let fake = FakeGitHub::new(json!({ "accounts": [me()] }));
    let s = board(Some(&fake));
    let (p, _, _) = s.project(true);
    let low = s.level(&p, "Low", "low.txt", None, true).await;
    let up = s.level(&p, "Up", "up.txt", Some(&low), true).await;
    s.change(&up.id, |c| c.pr_url = Some(Some(url(3)))).await;
    let pushed = rev(&s.b.reads.project(&p.id).unwrap().repo_path, &branch(&up));
    fake.set_pulls(
        vec![pull_of(
            3,
            &up,
            "master",
            json!({ "headOid": pushed, "stack": 9 }),
        )],
        json!({ "9": [3] }),
    );
    let stacks = s.stacks.as_ref().unwrap();
    stacks.set_wait(huntaway_git::github::stacks::GhStackWait {
        wait: Duration::from_millis(0),
        poll: Duration::from_millis(1),
    });
    let dir = s.b.reads.project(&p.id).unwrap().repo_path;
    // GitHub hasn't rebased it (its head is where it was pushed): nothing known once the wait is up.
    assert_eq!(
        stacks.restacked(&up.id, &dir, &pushed, "master").await,
        huntaway_git::github_access::GitHubRestack::Unknown
    );
    // Out of its stack on GitHub: unstacked, and the board restacks it.
    fake.set_pulls(vec![pull_of(3, &up, "master", json!({}))], json!({}));
    s.change(&up.id, |c| c.github_stack = Some(Some(9))).await;
    assert_eq!(
        stacks.restacked(&up.id, &dir, &pushed, "master").await,
        huntaway_git::github_access::GitHubRestack::Unstacked
    );
    assert_eq!(s.task(&up.id).github_stack, None);
}

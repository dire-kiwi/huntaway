//! apps/server/src/git/TaskBase.test.ts: where a branch starts (the latest base, `start_from`'s four kinds, stacked
//! tasks), what a task's own work is (diffs, start refs, `has_work_to_merge`, `merge_work`) and the GitHub remote its
//! pull request goes to. Not here: the board's checks on `start_from` (the tasks area's), and "a stacked task still goes
//! where its merged parent went once that is deleted", which needs 4.8's `Restack` (R5.5).

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use common::*;
use huntaway_git::Removal;
use huntaway_git::git::Env;
use huntaway_git::github_access::{BoxFut, GitHubAccess, GitHubUnavailable, PullRequestView};
use huntaway_git::wire::{DiffResult, MergeWork, Presence};
use huntaway_git::worktree::changes::{WorkScope, start_ref};
use huntaway_git::worktree::remote::Github;
use huntaway_store::rows::json::{StartFrom, Status, WorktreeState};
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::task::TaskRow;

async fn diff(b: &TestBoard, id: &str) -> DiffResult {
    b.base.diff(id).await.unwrap().unwrap()
}

/// The files a task's Changes tab shows.
async fn changed_files(b: &TestBoard, id: &str) -> Vec<String> {
    let mut files: Vec<String> = diff(b, id)
        .await
        .patch
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_prefix("+++ b/"))
        .map(str::to_owned)
        .collect();
    files.sort();
    files
}

async fn merge_work(b: &TestBoard, id: &str) -> MergeWork {
    b.base.merge_work(&b.get(id)).await
}

fn mw(
    commits: Option<i64>,
    uncommitted: Option<i64>,
    branch: Presence,
    worktree: Presence,
) -> MergeWork {
    MergeWork {
        base: Some("master".into()),
        branch,
        worktree,
        commits,
        uncommitted,
    }
}

/// A task stacked on `on` (`start_from` a task).
fn on_task(b: &TestBoard, project: &ProjectRow, title: &str, on: &TaskRow) -> TaskRow {
    let id = on.id.clone();
    b.task_with(project, title, |t| {
        t.start_from = Some(StartFrom::Task { task_id: id })
    })
}

fn starting(b: &TestBoard, project: &ProjectRow, title: &str, from: StartFrom) -> TaskRow {
    b.task_with(project, title, |t| t.start_from = Some(from))
}

/// A repository cloned from a bare `origin`, master pushed, another clone to push from as someone else would, a
/// project on it: (root, repo, other, project).
fn stacking_repo(b: &TestBoard) -> (String, String, String, ProjectRow) {
    let root = b.temp_dir();
    let repo = format!("{root}/repo");
    let other = format!("{root}/other");
    git(
        &root,
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "master",
            &format!("{root}/origin"),
        ],
    );
    git(&root, &["clone", "-q", &format!("{root}/origin"), &repo]);
    commit_file(&repo, "notes");
    git(&repo, &["push", "-q", "-u", "origin", "master"]);
    git(&root, &["clone", "-q", &format!("{root}/origin"), &other]);
    let project = b.project_on(&repo, "X");
    (root, repo, other, project)
}

#[tokio::test]
async fn finds_the_github_remote_pull_requests_go_to() {
    let b = TestBoard::new();
    let base = &b.base;
    let repo = b.temp_dir();
    git(&repo, &["init", "-q", "-b", "master"]);
    let gh = |remote: &str, repo: &str| {
        Some(Github {
            remote: remote.into(),
            repo: repo.into(),
        })
    };
    assert_eq!(base.github(&repo, Some("master")).await, None);
    git(
        &repo,
        &["remote", "add", "history", "git@github.com:o/history.git"],
    );
    assert_eq!(
        base.github(&repo, Some("master")).await,
        gh("history", "o/history")
    );
    git(
        &repo,
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    );
    assert_eq!(
        base.github(&repo, Some("master")).await,
        gh("origin", "o/r")
    );
    assert_eq!(base.github(&repo, None).await, gh("origin", "o/r"));
    // The base branch's upstream comes first.
    git(&repo, &["config", "branch.master.remote", "history"]);
    assert_eq!(
        base.github(&repo, Some("master")).await.unwrap().remote,
        "history"
    );
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "history",
            "git@gitlab.com:o/history.git",
        ],
    );
    assert_eq!(base.github(&repo, Some("master")).await, None);
    // It's where the branch is pushed that counts, not where it's fetched from.
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "--push",
            "history",
            "git@github.com:o/mirror.git",
        ],
    );
    assert_eq!(
        base.github(&repo, Some("master")).await.unwrap().repo,
        "o/mirror"
    );
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "git@gitlab.com:o/r.git",
        ],
    );
    assert_eq!(base.github(&repo, None).await, None);
}

#[tokio::test]
async fn an_ssh_host_alias_is_the_host_it_stands_for() {
    let dir = tempfile::tempdir().unwrap();
    let config = format!("{}/ssh_config", dir.path().display());
    write(
        &config,
        "Host github-work\n  HostName github.com\n  IdentityFile ~/.ssh/work\nHost ghe\n  HostName GHE.acme.com\n",
    );
    let b = TestBoard::with(
        Arc::new(huntaway_git::github_access::NoGitHub),
        Some(config),
    );
    let base = &b.base;
    let repo = b.temp_dir();
    git(&repo, &["init", "-q", "-b", "master"]);
    git(
        &repo,
        &["remote", "add", "origin", "git@github-work:o/r.git"],
    );
    let pr = |h: &str| Some((h.to_owned(), "o/r".to_owned()));
    assert_eq!(base.push_repo(&repo, None).await, pr("github.com"));
    assert_eq!(base.github(&repo, None).await.unwrap().repo, "o/r");
    git(
        &repo,
        &["remote", "set-url", "origin", "ssh://git@ghe/o/r.git"],
    );
    assert_eq!(base.push_repo(&repo, None).await, pr("ghe.acme.com"));
    assert_eq!(base.github(&repo, None).await, None);
    // Only SSH remotes' hosts are aliases.
    git(
        &repo,
        &["remote", "set-url", "origin", "https://github-work/o/r.git"],
    );
    assert_eq!(base.push_repo(&repo, None).await, pr("github-work"));
    // A host the config doesn't name is as it is.
    git(
        &repo,
        &["remote", "set-url", "origin", "git@gitlab.com:o/r.git"],
    );
    assert_eq!(base.push_repo(&repo, None).await, pr("gitlab.com"));
}

// HA-42: untracked files were listed without -z, so a name git quotes or one starting with `-` dropped out.
#[tokio::test(flavor = "multi_thread")]
async fn a_diff_has_every_untracked_file_whatever_its_name() {
    let b = TestBoard::new();
    let (_, _, task, wt, _) = b.task_with_work().await;
    for name in ["café.txt", "-n.txt", "plain.txt"] {
        write(&format!("{wt}/{name}"), &format!("in {name}\n"));
    }
    let d = diff(&b, &task.id).await;
    let mut untracked = d.untracked.clone().unwrap();
    untracked.sort();
    assert_eq!(untracked, vec!["-n.txt", "café.txt", "plain.txt"]);
    for name in ["café.txt", "-n.txt", "plain.txt"] {
        assert!(
            d.patch
                .as_deref()
                .unwrap()
                .contains(&format!("+in {name}\n"))
        );
    }
}

// HE-96: a project on a folder of its repository had the whole repository's changes, and its new files' paths from the
// folder while the others' were from the top.
#[tokio::test(flavor = "multi_thread")]
async fn a_diff_of_a_project_on_a_folder_of_its_repository_is_that_folders() {
    let b = TestBoard::new();
    let repo = b.temp_dir();
    git(&repo, &["init", "-q", "-b", "master"]);
    write(&format!("{repo}/root.txt"), "root\n");
    write(&format!("{repo}/web/src/a.txt"), "a\n");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    let project = b.project_on(&format!("{repo}/web"), "X");
    let task = b.task_with(&project, "Do it", |t| t.use_worktree = false);
    write(&format!("{repo}/root.txt"), "root, changed\n");
    write(&format!("{repo}/web/src/a.txt"), "a, changed\n");
    write(&format!("{repo}/web/src/new.txt"), "new\n");
    write(&format!("{repo}/outside.txt"), "outside\n");
    let d = diff(&b, &task.id).await;
    assert_eq!(d.untracked, Some(vec!["web/src/new.txt".to_owned()]));
    assert_eq!(
        changed_files(&b, &task.id).await,
        vec!["web/src/a.txt", "web/src/new.txt"]
    );
    assert!(!d.stat.unwrap().contains("root.txt"));
}

// HA-51: a task whose worktree was removed showed the project folder's changes as its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_diff_without_its_worktree_is_its_branchs() {
    let b = TestBoard::new();
    let (repo, _, task, _, branch) = b.task_with_work().await;
    write(&format!("{repo}/main-only"), "not the task's\n");
    b.worktrees
        .teardown(&task.id, false, false, false)
        .await
        .unwrap();
    let d = diff(&b, &task.id).await;
    assert_eq!(
        (d.available, d.branch.as_deref()),
        (true, Some(branch.as_str()))
    );
    let patch = d.patch.unwrap();
    assert!(patch.contains("+++ b/a"));
    assert!(!patch.contains("main-only"));
    assert!(d.commits.unwrap().contains(" a\n"));
    assert_eq!(d.untracked, Some(vec![]));
    git(&repo, &["branch", "-D", &branch]);
    let d = diff(&b, &task.id).await;
    assert!(!d.available);
    assert!(d.reason.unwrap().contains("is gone"));
}

// HE-96 review: only a task working in the project's folder has its diff limited to that folder; a worktree's is its
// whole repository's, and so is its branch's once the worktree is gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_diff_of_a_project_on_a_folder_in_a_worktree_is_the_whole_worktrees() {
    let b = TestBoard::new();
    let repo = b.temp_dir();
    git(&repo, &["init", "-q", "-b", "master"]);
    write(&format!("{repo}/web/src/a.txt"), "a\n");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    let project = b.project_on(&format!("{repo}/web"), "X");
    let task = b.set_up(&b.task(&project, "Do it").id).await.unwrap();
    let top = git(
        task.worktree_path.as_deref().unwrap(),
        &["rev-parse", "--show-toplevel"],
    );
    write(&format!("{top}/web/src/a.txt"), "a, changed\n");
    write(&format!("{top}/docs/b.md"), "b\n");
    git(&top, &["add", "."]);
    git(&top, &["commit", "-qm", "both"]);
    let both = vec!["docs/b.md", "web/src/a.txt"];
    assert_eq!(changed_files(&b, &task.id).await, both);
    b.worktrees
        .teardown(&task.id, false, false, false)
        .await
        .unwrap();
    assert_eq!(changed_files(&b, &task.id).await, both);
}

// HA-92: a worktree removed while its diff was being read failed the request with git's "cannot change to" the folder.
#[tokio::test(flavor = "multi_thread")]
async fn a_diff_of_a_worktree_removed_meanwhile_is_its_branchs() {
    let b = TestBoard::new();
    let (repo, _, task, wt, branch) = b.task_with_work().await;
    git(&repo, &["worktree", "remove", "--force", &wt]);
    let d = diff(&b, &task.id).await;
    assert_eq!(
        (d.available, d.branch.as_deref()),
        (true, Some(branch.as_str()))
    );
    assert!(d.patch.unwrap().contains("+++ b/a"));
}

// HA-90: the same, with the folder going after the diff checked for it, while git runs in it.
#[tokio::test(flavor = "multi_thread")]
async fn a_diff_of_a_worktree_removed_while_git_reads_it_is_its_branchs() {
    let b = TestBoard::new();
    let (_, _, task, wt, branch) = b.task_with_work().await;
    write(&format!("{wt}/draft"), "uncommitted\n");
    let (from, to) = (wt.clone(), format!("{wt}.gone"));
    b.base.on_diff_read(Box::new(move || {
        Box::pin(async move {
            std::fs::rename(from, to).unwrap();
        })
    }));
    let d = diff(&b, &task.id).await;
    assert_eq!(
        (d.available, d.branch.as_deref()),
        (true, Some(branch.as_str()))
    );
    assert!(d.patch.unwrap().contains("+++ b/a"));
    // Back in place, it's the worktree's again, uncommitted work and all.
    std::fs::rename(format!("{wt}.gone"), &wt).unwrap();
    let d = diff(&b, &task.id).await;
    assert_eq!(
        (d.branch, d.untracked),
        (None, Some(vec!["draft".to_owned()]))
    );
}

// HA-262: with status.showUntrackedFiles=no the agent's new files didn't count, and Ready for merge marked the task
// done with them unmerged.
#[tokio::test(flavor = "multi_thread")]
async fn counts_new_files_as_work_to_merge_whatever_git_status_is_told_to_show() {
    let b = TestBoard::new();
    let repo = b.temp_dir();
    git(&repo, &["init", "-q", "-b", "master"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
    git(&repo, &["config", "status.showUntrackedFiles", "no"]);
    let project = b.project_on(&repo, "X");
    let t = b.set_up(&b.task(&project, "Do it").id).await.unwrap();
    let wt = t.worktree_path.clone().unwrap();
    assert!(!b.base.has_work_to_merge(&t).await);
    write(&format!("{wt}/notes"), "1");
    assert!(b.base.has_work_to_merge(&t).await);
    git(&wt, &["add", "notes"]);
    git(&wt, &["commit", "-qm", "notes"]);
    assert!(b.base.has_work_to_merge(&t).await);
    git(
        &repo,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "merge",
            t.branch.as_deref().unwrap(),
        ],
    );
    assert!(!b.base.has_work_to_merge(&t).await);
}

// HE-51: the board's mark on a task in review counts what it has to merge, and says what's gone rather than failing.
#[tokio::test(flavor = "multi_thread")]
async fn counts_the_commits_and_uncommitted_files_to_merge_and_says_when_the_worktree_or_branch_is_gone()
 {
    let b = TestBoard::new();
    let (repo, _, task, wt, branch) = b.task_with_work().await;
    use Presence::{Gone, Ok};
    assert_eq!(merge_work(&b, &task.id).await, mw(Some(1), Some(0), Ok, Ok));
    // It's polled: a tracked file's stat info gone stale (touched, not changed) isn't written back to the index, which
    // would take the index lock a git command run there meanwhile wants.
    let index = git(
        &wt,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    );
    let before = std::fs::read(&index).unwrap();
    sh("touch", &["-d", "1 minute", &format!("{wt}/a")]);
    assert_eq!(merge_work(&b, &task.id).await, mw(Some(1), Some(0), Ok, Ok));
    assert_eq!(
        std::fs::read(&index).unwrap(),
        before,
        "the index is left as it was"
    );
    commit_file(&wt, "b");
    write(&format!("{wt}/c"), "draft");
    write(&format!("{wt}/a"), "changed");
    assert_eq!(merge_work(&b, &task.id).await, mw(Some(2), Some(2), Ok, Ok));
    // Merged, and the changes thrown away: nothing to merge.
    git(&wt, &["checkout", "-q", "--", "a"]);
    std::fs::remove_file(format!("{wt}/c")).unwrap();
    git(&repo, &["merge", "-q", "--no-ff", "-m", "merge", &branch]);
    assert_eq!(merge_work(&b, &task.id).await, mw(Some(0), Some(0), Ok, Ok));
    // The worktree deleted behind the board's back, its branch kept (FLO-12): its commits are still counted.
    commit_file(&wt, "d");
    std::fs::remove_dir_all(&wt).unwrap();
    assert_eq!(merge_work(&b, &task.id).await, mw(Some(1), None, Ok, Gone));
    // And then its branch.
    git(&repo, &["worktree", "prune"]);
    git(&repo, &["branch", "-qD", &branch]);
    assert_eq!(merge_work(&b, &task.id).await, mw(None, None, Gone, Gone));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_starts_from_the_latest_base() {
    let b = TestBoard::new();
    let (_, repo, other, project) = stacking_repo(&b);
    // Someone else pushes to master.
    let push = |file: &str| {
        commit_file(&other, file);
        git(&other, &["push", "-q", "origin", "HEAD"]);
        rev(&other, "HEAD")
    };
    // A task's worktree: the task, the commit it starts from, whether its branch tracks anything, and its log. It has
    // nothing of its own to show or merge.
    struct Made {
        t: TaskRow,
        head: String,
        tracks: bool,
        log: String,
    }
    let task = |title: &'static str, base_branch: Option<&'static str>| {
        let b = &b;
        let project = &project;
        async move {
            let made = b.task_with(project, title, |t| {
                t.base_branch = base_branch.map(Into::into)
            });
            let t = b.set_up(&made.id).await.unwrap();
            let wt = t.worktree_path.clone().unwrap();
            let tracks = b
                .git
                .run(&wt, &["rev-parse", "--abbrev-ref", "@{upstream}"])
                .await
                .unwrap()
                .ok;
            assert!(!b.base.has_work_to_merge(&t).await, "{title}");
            let d = diff(b, &t.id).await;
            assert_eq!(
                (d.merge_base, d.commits, d.patch),
                (
                    Some(Some(rev(&wt, "HEAD"))),
                    Some(String::new()),
                    Some(String::new())
                ),
                "{title}"
            );
            Made {
                head: rev(&wt, "HEAD"),
                tracks,
                log: b.log(&t.id),
                t,
            }
        }
    };
    let compared = |base: &'static str| b.base.compare_ref(&repo, base);

    // The main checkout is on master, with a change in the way of pulling it.
    let mut latest = push("notes");
    write(&format!("{repo}/notes"), "mine");
    let r = task("Dirty", None).await;
    assert_eq!(r.head, latest, "{}", r.log);
    assert_eq!(compared("master").await, "origin/master");
    assert!(!r.tracks);
    assert!(r.log.contains(
        "Branching from origin/master, 1 commit ahead of master, which couldn't be fast-forwarded"
    ));
    assert!(r.log.contains("(from origin/master)"));
    assert_ne!(rev(&repo, "master"), latest);

    // Clean, it's pulled.
    git(&repo, &["checkout", "-q", "notes"]);
    latest = push("b");
    let r = task("Clean", None).await;
    assert_eq!(
        (r.head.clone(), rev(&repo, "master")),
        (latest.clone(), latest.clone())
    );
    assert_eq!(compared("master").await, "master");
    assert!(
        r.log
            .contains("Pulled master from origin/master (2 new commits)")
    );

    // Local commits that aren't pushed are kept.
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "local"]);
    let local = rev(&repo, "master");
    let r = task("Ahead", None).await;
    assert_eq!(r.head, local, "{}", r.log);
    assert_eq!(compared("master").await, "master");

    // Diverged: the upstream, where its pull request goes.
    latest = push("c");
    let r = task("Diverged", None).await;
    assert_eq!(r.head, latest);
    assert_eq!(compared("master").await, "origin/master");
    assert!(r.log.contains(
        "master has diverged from origin/master; branching from origin/master, without the 1 commit only master has"
    ));
    assert_eq!(rev(&repo, "master"), local);

    // Pushed without -u, the branch of the same name on origin counts.
    git(&repo, &["reset", "-q", "--hard", "origin/master"]);
    git(&repo, &["branch", "-q", "--unset-upstream"]);
    latest = push("d");
    let r = task("No upstream", None).await;
    assert_eq!(r.head, latest, "{}", r.log);
    assert_eq!(compared("master").await, "master");

    // A base branch only on the remote.
    git(&other, &["push", "-q", "origin", "HEAD:dev"]);
    let r = task("Remote only", Some("dev")).await;
    assert_eq!(r.head, latest, "{}", r.log);
    assert!(
        !r.tracks && r.log.contains("(from origin/dev)"),
        "{}",
        r.log
    );
    assert_eq!(compared("dev").await, "origin/dev");
    // Its work shows up in its diff.
    commit_file(r.t.worktree_path.as_deref().unwrap(), "feature");
    let d = diff(&b, &r.t.id).await;
    assert_eq!(d.merge_base, Some(Some(latest.clone())));
    assert_eq!(
        d.commits.unwrap().lines().filter(|l| !l.is_empty()).count(),
        1
    );
    assert!(d.patch.unwrap().contains("+++ b/feature"));

    // Unreachable, it goes by the last fetch.
    git(
        &repo,
        &["remote", "set-url", "origin", &format!("{repo}/../gone")],
    );
    push("e");
    let r = task("Offline", None).await;
    assert_eq!(r.head, latest, "{}", r.log);
    assert!(
        r.log
            .contains("Could not fetch origin/master; branching from the copy fetched before")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_stacked_on_another_starts_from_its_branch_and_compares_with_it() {
    let b = TestBoard::new();
    let (_, repo, _, project) = stacking_repo(&b);
    let a = b.set_up(&b.task(&project, "First").id).await.unwrap();
    let a_wt = a.worktree_path.clone().unwrap();
    commit_file(&a_wt, "a-file");
    // Stacked on it: from its branch, which it's compared with (and its pull request targets).
    let second = on_task(&b, &project, "Second", &a);
    let s = b.set_up(&second.id).await.unwrap();
    let s_wt = s.worktree_path.clone().unwrap();
    assert_eq!(rev(&s_wt, "HEAD"), rev(&a_wt, "HEAD"));
    assert_eq!(s.base_branch, a.branch);
    assert!(
        b.log(&s.id)
            .contains("Lands after X-1: starting from its branch")
    );
    assert!(!b.base.has_work_to_merge(&s).await);
    commit_file(&s_wt, "b-file");
    assert_eq!(changed_files(&b, &s.id).await, vec!["b-file"]);
    assert!(b.base.has_work_to_merge(&s).await);

    // A task to stack on with no branch yet has its worktree set up first.
    let c = b.task(&project, "Third");
    let d = b
        .set_up(&on_task(&b, &project, "Fourth", &c).id)
        .await
        .unwrap();
    let c_now = b.get(&c.id);
    assert_eq!(c_now.worktree_state, WorktreeState::Ready);
    assert_eq!(d.base_branch, c_now.branch);
    assert!(b.log(&d.id).contains("Setting up X-3's worktree first"));

    // Merged into master by way of First's branch: Second's worktree goes, though First's branch doesn't have its work.
    git(
        &repo,
        &["merge", "-q", "--ff-only", s.branch.as_deref().unwrap()],
    );
    b.done(&s.id).await;
    assert_eq!(
        b.worktrees.remove_if_merged(&s.id, false).await.unwrap(),
        Removal::Removed {
            into: "master".into()
        }
    );

    // Once First is merged, a task stacked on it starts from where it went.
    b.done(&a.id).await;
    let e = b
        .set_up(&on_task(&b, &project, "Fifth", &a).id)
        .await
        .unwrap();
    assert_eq!(e.base_branch.as_deref(), Some("master"));
    assert_eq!(
        rev(e.worktree_path.as_deref().unwrap(), "HEAD"),
        rev(&repo, "master")
    );
    assert!(
        b.log(&e.id)
            .contains("X-1 is merged already, so starting from master")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stacked_task_keeps_its_base_when_its_setup_script_fails() {
    let b = TestBoard::new();
    let (_, _, _, project) = stacking_repo(&b);
    let a = b.set_up(&b.task(&project, "First").id).await.unwrap();
    let second = on_task(&b, &project, "Second", &a);
    b.update_project(&project.id, |p| p.setup_script = "exit 1".into());
    assert!(reason(b.set_up(&second.id).await).contains("script exited with exit status: 1"));
    let failed = b.get(&second.id);
    assert_eq!(
        (failed.worktree_state, failed.base_branch),
        (WorktreeState::Error, a.branch.clone())
    );
    // Set up again once the script is fixed, it's still stacked on First.
    b.update_project(&project.id, |p| p.setup_script = String::new());
    let s = b.set_up(&second.id).await.unwrap();
    assert_eq!(s.base_branch, a.branch);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stacked_task_merges_where_the_task_it_stacks_on_went() {
    let b = TestBoard::new();
    let (_, repo, _, project) = stacking_repo(&b);
    let a = b.set_up(&b.task(&project, "First").id).await.unwrap();
    let a_branch = a.branch.clone().unwrap();
    commit_file(a.worktree_path.as_deref().unwrap(), "parent-file");
    let s = b
        .set_up(&on_task(&b, &project, "Second", &a).id)
        .await
        .unwrap();
    let s_wt = s.worktree_path.clone().unwrap();
    commit_file(&s_wt, "child-file");
    // First is squashed into master and done: Second now merges into master, and its changes are still only its own,
    // before and after it's rebased onto master.
    git(&repo, &["merge", "-q", "--squash", &a_branch]);
    git(&repo, &["commit", "-qm", "First"]);
    b.done(&a.id).await;
    assert_eq!(
        b.base.task_base(&b.get(&s.id), Some(&project)).as_deref(),
        Some("master")
    );
    assert_eq!(changed_files(&b, &s.id).await, vec!["child-file"]);
    assert_eq!(diff(&b, &s.id).await.base, Some(Some("master".into())));
    git(&s_wt, &["rebase", "-q", "--onto", "master", &a_branch]);
    assert_eq!(changed_files(&b, &s.id).await, vec!["child-file"]);
    assert_eq!(
        diff(&b, &s.id).await.merge_base,
        Some(Some(rev(&repo, "master")))
    );
    // And with First's branch gone too.
    git(
        &repo,
        &[
            "worktree",
            "remove",
            "--force",
            a.worktree_path.as_deref().unwrap(),
        ],
    );
    git(&repo, &["branch", "-q", "-D", &a_branch]);
    assert_eq!(changed_files(&b, &s.id).await, vec!["child-file"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_started_from_a_merged_task_goes_where_that_went() {
    for after_first in [false, true] {
        let b = TestBoard::new();
        let (_, repo, _, project) = stacking_repo(&b);
        let a = b.set_up(&b.task(&project, "First").id).await.unwrap();
        let a_wt = a.worktree_path.clone().unwrap();
        let a_branch = a.branch.clone().unwrap();
        commit_file(&a_wt, "parent-file");
        let s = b
            .set_up(&on_task(&b, &project, "Second", &a).id)
            .await
            .unwrap();
        commit_file(s.worktree_path.as_deref().unwrap(), "child-file");
        // Second is squashed into First and done.
        git(
            &a_wt,
            &["merge", "-q", "--squash", s.branch.as_deref().unwrap()],
        );
        git(&a_wt, &["commit", "-qm", "Second"]);
        b.done(&s.id).await;
        let first_merged = || async {
            git(&repo, &["merge", "-q", "--squash", &a_branch]);
            git(&repo, &["commit", "-qm", "First"]);
            b.done(&a.id).await;
            b.worktrees
                .teardown(&a.id, false, true, true)
                .await
                .unwrap();
        };
        if after_first {
            first_merged().await;
        }
        let c = b
            .set_up(&on_task(&b, &project, "Third", &s).id)
            .await
            .unwrap();
        let went = if after_first {
            "master".to_owned()
        } else {
            a_branch.clone()
        };
        assert_eq!(
            c.base_branch.as_deref(),
            Some(went.as_str()),
            "{after_first}"
        );
        assert!(
            b.log(&c.id)
                .contains(&format!("X-2 is merged already, so starting from {went}"))
        );
        assert_eq!(
            rev(c.worktree_path.as_deref().unwrap(), "HEAD"),
            rev(&repo, &went)
        );
        commit_file(c.worktree_path.as_deref().unwrap(), "third-file");
        // First is merged afterwards: Third goes to master too.
        if !after_first {
            first_merged().await;
        }
        assert_eq!(
            b.base.task_base(&b.get(&c.id), Some(&project)).as_deref(),
            Some("master")
        );
        assert_eq!(
            changed_files(&b, &c.id).await,
            vec!["third-file"],
            "{after_first}"
        );
    }
}

// Second takes in some of First's later work, and the board hears of it as First is done or as First's worktree and
// branch are removed, without anyone reading Second's changes before First's branch is gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_stacked_task_keeps_its_own_changes_when_the_branch_it_stacks_on_is_deleted() {
    for how in ["done", "teardown"] {
        let b = TestBoard::new();
        let g = &b.git;
        let (_, repo, _, project) = stacking_repo(&b);
        let a = b.set_up(&b.task(&project, "First").id).await.unwrap();
        let a_wt = a.worktree_path.clone().unwrap();
        let a_branch = a.branch.clone().unwrap();
        commit_file(&a_wt, "parent-file");
        let s = b
            .set_up(&on_task(&b, &project, "Second", &a).id)
            .await
            .unwrap();
        let s_wt = s.worktree_path.clone().unwrap();
        let taken_in = commit_file(&a_wt, "more-parent-file");
        git(&s_wt, &["merge", "-q", "--no-edit", &a_branch]);
        commit_file(&s_wt, "child-file");
        // First moves on again, past what Second took in.
        commit_file(&a_wt, "latest-parent-file");
        // First is squashed into master, done, and its branch deleted (pushed and fetched too), before Second is
        // brought up to date: its changes are still only its own.
        git(&repo, &["merge", "-q", "--squash", &a_branch]);
        git(&repo, &["commit", "-qm", "First"]);
        git(
            &repo,
            &[
                "push",
                "-q",
                "origin",
                "master",
                &format!("{a_branch}:{a_branch}"),
            ],
        );
        git(&repo, &["fetch", "-q", "origin"]);
        b.done(&a.id).await;
        if how == "done" {
            assert_eq!(
                g.commit(&repo, &start_ref(&s.id)).await,
                Some(taken_in.clone()),
                "{how}"
            );
            git(&repo, &["worktree", "remove", "--force", &a_wt]);
            git(&repo, &["branch", "-q", "-D", &a_branch]);
        } else {
            b.worktrees
                .teardown(&a.id, false, true, true)
                .await
                .unwrap();
        }
        assert_eq!(
            g.commit(&repo, &format!("refs/heads/{a_branch}")).await,
            None
        );
        git(&repo, &["push", "-q", "origin", "--delete", &a_branch]);
        git(&repo, &["fetch", "-q", "--prune", "origin"]);
        assert_eq!(changed_files(&b, &s.id).await, vec!["child-file"], "{how}");
        // So do a review and a summary, which compare with the same commit, rather than the pull request's diff.
        let s_now = b.get(&s.id);
        assert_eq!(
            b.base
                .changes_base(&s_wt, &s_now, Some(&project))
                .await
                .start,
            Some(rev(&s_wt, "HEAD~1")),
            "{how}"
        );
        assert_eq!(
            b.base.work_scope(&s_wt, &s_now, Some(&project)).await,
            WorkScope {
                r#ref: Some(taken_in.clone()),
                own_start: true
            },
            "{how}"
        );
        // And its branch's, with its worktree removed.
        b.worktrees
            .teardown(&s.id, false, false, false)
            .await
            .unwrap();
        assert_eq!(changed_files(&b, &s.id).await, vec!["child-file"], "{how}");
        b.set_up(&s.id).await.unwrap();
        // Rebased onto master (First's commits dropped), it's compared with master.
        git(&s_wt, &["rebase", "-q", "--onto", "master", "HEAD~1"]);
        assert_eq!(changed_files(&b, &s.id).await, vec!["child-file"], "{how}");
        assert_eq!(
            diff(&b, &s.id).await.merge_base,
            Some(Some(rev(&repo, "master")))
        );
        assert_eq!(
            b.base
                .work_scope(&s_wt, &b.get(&s.id), Some(&project))
                .await,
            WorkScope {
                r#ref: Some(rev(&repo, "master")),
                own_start: false
            },
            "{how}"
        );
        // Deleting the task drops what it kept.
        b.delete_task(&s.id, false).await;
        assert_eq!(g.commit(&repo, &start_ref(&s.id)).await, None);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remotes_branch_is_that_remotes() {
    let b = TestBoard::new();
    let (root, repo, other, project) = stacking_repo(&b);
    // Another remote with a feature branch of its own, and origin's, neither fetched.
    let fork = format!("{root}/fork");
    git(
        &root,
        &["clone", "-q", "--bare", &format!("{root}/origin"), &fork],
    );
    git(&repo, &["remote", "add", "upstream", &fork]);
    git(&other, &["checkout", "-q", "-b", "feature"]);
    let theirs = commit_file(&other, "fork-file");
    git(&other, &["push", "-q", &fork, "feature"]);
    git(&other, &["reset", "-q", "--hard", "origin/master"]);
    let ours = commit_file(&other, "origin-file");
    git(&other, &["push", "-q", "origin", "feature"]);
    // Upstream's isn't a branch this task's pull request (which goes to origin's repository) can target: it starts
    // from its latest commit, and its pull request targets master.
    let branch = |b: &str| StartFrom::Branch { branch: b.into() };
    let t = b
        .set_up(&starting(&b, &project, "Fork's", branch("upstream/feature")).id)
        .await
        .unwrap();
    let wt = t.worktree_path.clone().unwrap();
    assert_eq!(
        (rev(&wt, "HEAD"), t.base_branch.as_deref()),
        (theirs.clone(), Some("master"))
    );
    assert!(
        b.log(&t.id).contains(
            "upstream/feature is on upstream, which this task's pull request doesn't go to"
        )
    );
    commit_file(&wt, "mine");
    assert_eq!(changed_files(&b, &t.id).await, vec!["mine"]);
    let t = b.get(&t.id);
    assert!(b.base.has_work_to_merge(&t).await);
    // A review and a summary read its changes from where it started, not its pull request's diff.
    assert_eq!(
        b.base.work_scope(&wt, &t, Some(&project)).await,
        WorkScope {
            r#ref: Some(theirs),
            own_start: true
        }
    );
    // Origin's, never fetched: fetched, and its pull request goes to feature there.
    let t = b
        .set_up(&starting(&b, &project, "Origin's", branch("origin/feature")).id)
        .await
        .unwrap();
    assert_eq!(
        (
            rev(t.worktree_path.as_deref().unwrap(), "HEAD"),
            t.base_branch.as_deref()
        ),
        (ours, Some("feature"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_can_start_from_a_commit_or_a_remote_branch() {
    let b = TestBoard::new();
    let (_, repo, other, project) = stacking_repo(&b);
    let commit = |c: &str| StartFrom::Commit { commit: c.into() };
    let first = rev(&repo, "master");
    commit_file(&repo, "later");
    // An older commit of master, by a short SHA: it starts there, and merges into master.
    let t = b
        .set_up(&starting(&b, &project, "Old", commit(&first[..8])).id)
        .await
        .unwrap();
    assert_eq!(
        (
            rev(t.worktree_path.as_deref().unwrap(), "HEAD"),
            t.base_branch.as_deref()
        ),
        (first.clone(), Some("master"))
    );
    assert!(
        b.log(&t.id)
            .contains(&format!("Starting from commit {}", &first[..12]))
    );
    // A commit on a branch master doesn't have: its changes are only what's after it.
    git(&repo, &["checkout", "-q", "-b", "side", &first]);
    let side = commit_file(&repo, "side-file");
    git(&repo, &["checkout", "-q", "master"]);
    let t = b
        .set_up(&starting(&b, &project, "Side", commit(&side)).id)
        .await
        .unwrap();
    commit_file(t.worktree_path.as_deref().unwrap(), "mine");
    assert_eq!(changed_files(&b, &t.id).await, vec!["mine"]);
    assert_eq!(diff(&b, &t.id).await.merge_base, Some(Some(side)));
    // A commit only on the remote, by its full SHA, is fetched.
    git(&other, &["checkout", "-q", "-b", "elsewhere"]);
    let elsewhere = commit_file(&other, "elsewhere-file");
    git(&other, &["push", "-q", "origin", "elsewhere"]);
    git(&other, &["push", "-q", "origin", "--delete", "elsewhere"]);
    git(
        &other,
        &["push", "-q", "origin", "elsewhere:refs/keep/elsewhere"],
    );
    let t = b
        .set_up(&starting(&b, &project, "Fetched", commit(&elsewhere)).id)
        .await
        .unwrap();
    assert_eq!(rev(t.worktree_path.as_deref().unwrap(), "HEAD"), elsewhere);
    // One that's nowhere fails, saying so.
    let t = starting(&b, &project, "Nowhere", commit("deadbeefdeadbeef"));
    assert!(reason(b.set_up(&t.id).await).contains(
        "commit deadbeefdeadbeef isn't in the repository (give its full SHA to fetch it)"
    ));
    assert_eq!(b.get(&t.id).worktree_state, WorktreeState::Error);
    // It can be put right (the board's update clears the error), and set up again.
    let short = first[..8].to_owned();
    b.set(&t.id, |t| {
        t.start_from = Some(StartFrom::Commit { commit: short });
        t.worktree_state = WorktreeState::None;
        t.worktree_error = None;
    });
    assert_eq!(
        rev(
            b.set_up(&t.id)
                .await
                .unwrap()
                .worktree_path
                .as_deref()
                .unwrap(),
            "HEAD"
        ),
        first
    );
    // A branch only on the remote, named with it, is that branch: fetched, and its base.
    git(
        &other,
        &["checkout", "-q", "-b", "feature", "origin/master"],
    );
    let feature = commit_file(&other, "feature-file");
    git(&other, &["push", "-q", "origin", "feature"]);
    git(&repo, &["fetch", "-q", "origin"]);
    let from = StartFrom::Branch {
        branch: "origin/feature".into(),
    };
    let t = b
        .set_up(&starting(&b, &project, "Feature", from).id)
        .await
        .unwrap();
    assert_eq!(
        (
            rev(t.worktree_path.as_deref().unwrap(), "HEAD"),
            t.base_branch.as_deref()
        ),
        (feature, Some("feature"))
    );
}

/// A fake GitHub whose pull requests are `prs` by number in `repo`, recording what it was asked; its fetches get
/// `env`.
struct FakeGitHub {
    asked: Mutex<Vec<String>>,
    prs: Mutex<HashMap<String, PullRequestView>>,
    repo: String,
    env: Env,
}

impl FakeGitHub {
    fn new(repo: &str, env: Env) -> Arc<FakeGitHub> {
        Arc::new(FakeGitHub {
            asked: Mutex::new(Vec::new()),
            prs: Mutex::new(HashMap::new()),
            repo: repo.into(),
            env,
        })
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl GitHubAccess for FakeGitHub {
    fn fetch_env<'a>(
        &'a self,
        _: &'a str,
        account: Option<&'a str>,
        _: &'a str,
    ) -> BoxFut<'a, Env> {
        self.asked
            .lock()
            .unwrap()
            .push(account.unwrap_or("null").to_owned());
        let env = self.env.clone();
        Box::pin(async move { env })
    }

    fn pull_request<'a>(
        &'a self,
        _: &'a str,
        _: Option<&'a str>,
        reference: &'a str,
        repo: Option<&'a str>,
    ) -> BoxFut<'a, Result<Option<PullRequestView>, GitHubUnavailable>> {
        self.asked.lock().unwrap().push(format!(
            "pr view {reference} --repo {}",
            repo.unwrap_or("null")
        ));
        let pr = (repo == Some(self.repo.as_str()))
            .then(|| self.prs.lock().unwrap().get(reference).cloned())
            .flatten();
        Box::pin(async move {
            pr.map(Some).ok_or(GitHubUnavailable {
                reason: "no such pull request".into(),
            })
        })
    }
}

fn pr(state: &str, head: &str, oid: &str, cross: bool) -> PullRequestView {
    PullRequestView {
        state: state.into(),
        head_ref_name: head.into(),
        base_ref_name: "master".into(),
        head_ref_oid: oid.into(),
        is_cross_repository: cross,
        url: "https://github.com/o/r/pull/0".into(),
    }
}

fn pull_request(number: i64, repo: Option<&str>) -> StartFrom {
    StartFrom::PullRequest {
        number,
        repo: repo.map(Into::into),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_started_from_a_pull_request_starts_from_its_branch_its_head_commit_or_where_it_went()
 {
    let gh = FakeGitHub::new("o/r", Vec::new());
    let b = TestBoard::with(gh.clone(), Some("/dev/null".into()));
    let (_, repo, other, project) = stacking_repo(&b);
    // On GitHub as far as the board can tell.
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "git@github.com:o/r.git",
        ],
    );
    git(&other, &["checkout", "-q", "-b", "feature"]);
    let feature = commit_file(&other, "feature-file");
    git(&other, &["push", "-q", "origin", "feature"]);
    git(&other, &["checkout", "-q", "-b", "fork", "master"]);
    let fork = commit_file(&other, "fork-file");
    git(&other, &["push", "-q", "origin", "fork:refs/pull/8/head"]);
    gh.prs.lock().unwrap().extend([
        ("7".to_owned(), pr("OPEN", "feature", &feature, false)),
        ("8".to_owned(), pr("OPEN", "patch-1", &fork, true)),
        ("9".to_owned(), pr("MERGED", "done", &feature, false)),
    ]);

    // An open one from the repository: its branch, which its pull request targets.
    let t = b
        .set_up(&starting(&b, &project, "On a PR", pull_request(7, None)).id)
        .await
        .unwrap();
    assert_eq!(
        (
            rev(t.worktree_path.as_deref().unwrap(), "HEAD"),
            t.base_branch.as_deref()
        ),
        (feature.clone(), Some("feature"))
    );
    assert!(gh.asked().contains(&"pr view 7 --repo o/r".to_owned()));
    commit_file(t.worktree_path.as_deref().unwrap(), "mine");
    assert_eq!(changed_files(&b, &t.id).await, vec!["mine"]);
    // From a fork: its head commit, fetched, on top of its base.
    let t = b
        .set_up(&starting(&b, &project, "On a fork's PR", pull_request(8, Some("o/r"))).id)
        .await
        .unwrap();
    assert_eq!(
        (
            rev(t.worktree_path.as_deref().unwrap(), "HEAD"),
            t.base_branch.as_deref()
        ),
        (fork, Some("master"))
    );
    assert!(b.log(&t.id).contains("Pull request #8 is from a fork"));
    // Merged: where it went.
    let t = b
        .set_up(&starting(&b, &project, "On a merged PR", pull_request(9, None)).id)
        .await
        .unwrap();
    assert_eq!(t.base_branch.as_deref(), Some("master"));
    // One in another repository, or that gh can't find, fails.
    let elsewhere = starting(&b, &project, "Elsewhere", pull_request(7, Some("o/other")));
    assert!(
        reason(b.set_up(&elsewhere.id).await)
            .contains("pull request #7 is in o/other, not in the project's repository o/r")
    );
    let missing = starting(&b, &project, "Missing", pull_request(10, None));
    assert!(
        reason(b.set_up(&missing.id).await)
            .contains("couldn't read pull request #10 of o/r with gh")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pull_request_is_looked_up_where_the_projects_tasks_open_theirs() {
    let gh = FakeGitHub::new("o/upstream", Vec::new());
    let b = TestBoard::with(gh.clone(), Some("/dev/null".into()));
    let (root, repo, other, project) = stacking_repo(&b);
    // Origin and upstream are different repositories on GitHub, and master follows upstream's.
    let up = format!("{root}/upstream");
    git(
        &root,
        &["clone", "-q", "--bare", &format!("{root}/origin"), &up],
    );
    git(&repo, &["remote", "add", "upstream", &up]);
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "git@github.com:o/origin.git",
        ],
    );
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "--push",
            "upstream",
            "git@github.com:o/upstream.git",
        ],
    );
    git(&repo, &["fetch", "-q", "upstream"]);
    git(&repo, &["branch", "-q", "-u", "upstream/master", "master"]);
    git(&other, &["checkout", "-q", "-b", "feature"]);
    let feature = commit_file(&other, "feature-file");
    git(&other, &["push", "-q", &up, "feature"]);
    gh.prs
        .lock()
        .unwrap()
        .insert("7".into(), pr("OPEN", "feature", &feature, false));
    // Its branch isn't one `feature` alone follows here (that would be origin's): its head commit, fetched from
    // upstream, on top of its base, where the task's pull request goes.
    let upstream = Some(Github {
        remote: "upstream".into(),
        repo: "o/upstream".into(),
    });
    for from in [pull_request(7, Some("o/upstream")), pull_request(7, None)] {
        let t = b
            .set_up(&starting(&b, &project, "On upstream's PR", from).id)
            .await
            .unwrap();
        assert_eq!(
            (
                rev(t.worktree_path.as_deref().unwrap(), "HEAD"),
                t.base_branch.as_deref()
            ),
            (feature.clone(), Some("master"))
        );
        assert!(
            b.log(&t.id)
                .contains("Pull request #7 has its branch on upstream")
        );
        assert_eq!(
            b.base.github(&repo, t.base_branch.as_deref()).await,
            upstream
        );
    }
    assert!(
        gh.asked()
            .iter()
            .filter(|l| l.starts_with("pr view"))
            .all(|l| l.ends_with("--repo o/upstream"))
    );
    // With a local feature that follows upstream's, it's that branch, and the task's pull request targets it there.
    git(&repo, &["fetch", "-q", "upstream"]);
    git(
        &repo,
        &["branch", "-q", "--track", "feature", "upstream/feature"],
    );
    let t = b
        .set_up(&starting(&b, &project, "On upstream's branch", pull_request(7, None)).id)
        .await
        .unwrap();
    assert_eq!(t.base_branch.as_deref(), Some("feature"));
    assert_eq!(
        b.base.github(&repo, t.base_branch.as_deref()).await,
        upstream
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_merged_middle_task_stacks_its_tasks_on_the_one_below() {
    let b = TestBoard::new();
    let (_, repo, _, project) = stacking_repo(&b);
    let a = b.set_up(&b.task(&project, "First").id).await.unwrap();
    let a_wt = a.worktree_path.clone().unwrap();
    commit_file(&a_wt, "first-file");
    let s = b
        .set_up(&on_task(&b, &project, "Second", &a).id)
        .await
        .unwrap();
    commit_file(s.worktree_path.as_deref().unwrap(), "second-file");
    // Third has a branch on Second's, Fourth isn't set up yet.
    let c = b
        .set_up(&on_task(&b, &project, "Third", &s).id)
        .await
        .unwrap();
    commit_file(c.worktree_path.as_deref().unwrap(), "third-file");
    let d = on_task(&b, &project, "Fourth", &s);
    // Second is squashed into First, done and deleted with its branch, before First is merged.
    git(
        &a_wt,
        &["merge", "-q", "--squash", s.branch.as_deref().unwrap()],
    );
    git(&a_wt, &["commit", "-qm", "Second"]);
    b.done(&s.id).await;
    b.delete_task(&s.id, true).await;
    let on_first = Some(StartFrom::Task {
        task_id: a.id.clone(),
    });
    let c_now = b.get(&c.id);
    let d_now = b.get(&d.id);
    assert_eq!(
        (c_now.start_from.clone(), c_now.base_branch.clone()),
        (on_first.clone(), a.branch.clone())
    );
    assert_eq!(
        (d_now.start_from.clone(), d_now.base_branch.clone()),
        (on_first, None)
    );
    assert!(b.log(&c.id).contains(
        "X-2, which this task landed after, was deleted: it's merged into X-1, so this task lands after that now"
    ));
    assert_eq!(changed_files(&b, &c.id).await, vec!["third-file"]);
    // First is squashed into master, done and its branch deleted: both go to master.
    git(
        &repo,
        &["merge", "-q", "--squash", a.branch.as_deref().unwrap()],
    );
    git(&repo, &["commit", "-qm", "First"]);
    b.done(&a.id).await;
    b.worktrees
        .teardown(&a.id, false, true, true)
        .await
        .unwrap();
    assert_eq!(
        b.base.task_base(&b.get(&c.id), Some(&project)).as_deref(),
        Some("master")
    );
    assert_eq!(
        b.base.task_base(&b.get(&d.id), Some(&project)).as_deref(),
        Some("master")
    );
    assert_eq!(changed_files(&b, &c.id).await, vec!["third-file"]);
    assert_eq!(diff(&b, &c.id).await.base, Some(Some("master".into())));
    let d_now = b.set_up(&d.id).await.unwrap();
    assert_eq!(
        (
            rev(d_now.worktree_path.as_deref().unwrap(), "HEAD"),
            d_now.base_branch.as_deref()
        ),
        (rev(&repo, "master"), Some("master"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_stacked_on_an_unpushed_branch_opens_its_pull_request_where_that_ones_goes() {
    let b = TestBoard::new();
    let (root, repo, _, project) = stacking_repo(&b);
    let up = format!("{root}/upstream");
    git(
        &root,
        &["clone", "-q", "--bare", &format!("{root}/origin"), &up],
    );
    git(&repo, &["remote", "add", "upstream", &up]);
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "git@github.com:o/origin.git",
        ],
    );
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "--push",
            "upstream",
            "git@github.com:o/upstream.git",
        ],
    );
    git(&repo, &["fetch", "-q", "upstream"]);
    git(&repo, &["branch", "-q", "-u", "upstream/master", "master"]);
    // Second stacks on First, which isn't set up yet: it is, without a remote of its own.
    let a = b.task(&project, "First");
    let s = b
        .set_up(&on_task(&b, &project, "Second", &a).id)
        .await
        .unwrap();
    let a_now = b.get(&a.id);
    assert_eq!(s.base_branch, a_now.branch);
    let goes_to = |t: TaskRow| {
        let (b, project, repo) = (&b, &project, &repo);
        async move {
            let base = b.base.remote_base(&t, project).await;
            b.base.github(repo, base.as_deref()).await
        }
    };
    let gh = |remote: &str, repo: &str| {
        Some(Github {
            remote: remote.into(),
            repo: repo.into(),
        })
    };
    assert_eq!(goes_to(a_now.clone()).await, gh("upstream", "o/upstream"));
    assert_eq!(goes_to(s.clone()).await, gh("upstream", "o/upstream"));
    // Once First's branch has a remote of its own, that's where.
    git(
        &repo,
        &[
            "config",
            &format!("branch.{}.remote", a_now.branch.as_deref().unwrap()),
            "origin",
        ],
    );
    assert_eq!(goes_to(s).await, gh("origin", "o/origin"));
}

#[tokio::test(flavor = "multi_thread")]
async fn worktree_fetches_use_the_projects_account_before_the_profiles() {
    // No network: the fetch is pointed at a folder that isn't there.
    let env: Env = [
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "url./nonexistent/.insteadOf"),
        ("GIT_CONFIG_VALUE_0", "https://github.com/"),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
    .collect();
    let gh = FakeGitHub::new("o/r", env);
    let b = TestBoard::with(gh.clone(), Some("/dev/null".into()));
    let (repo, project, task, _, _) = b.task_with_work().await;
    git(
        &repo,
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    );
    git(
        &repo,
        &["update-ref", "refs/remotes/origin/master", "master"],
    );
    git(
        &repo,
        &["branch", "--set-upstream-to=origin/master", "master"],
    );
    b.update_profile(&task.profile_id, |p| {
        p.github_account = Some("profile-login".into())
    });
    b.update_project(&project.id, |p| {
        p.github_account = Some("project-login".into())
    });
    let one = b
        .set_up(&b.task(&project, "Project account").id)
        .await
        .unwrap();
    b.update_project(&project.id, |p| p.github_account = None);
    let two = b
        .set_up(&b.task(&project, "Profile account").id)
        .await
        .unwrap();
    assert_eq!(gh.asked(), vec!["project-login", "profile-login"]);
    for t in [one, two] {
        assert!(
            b.log(&t.id)
                .contains("Could not fetch origin/master; branching from the copy fetched before")
        );
        assert_eq!(
            rev(t.worktree_path.as_deref().unwrap(), "HEAD"),
            rev(&repo, "master")
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_merging_into_another_has_its_work_gathered_there() {
    let b = TestBoard::new();
    let (_, _, _, project) = stacking_repo(&b);
    let a = b.set_up(&b.task(&project, "First").id).await.unwrap();
    assert!(!b.base.has_work_to_merge(&a).await);
    // A task merging into it: its branch, while it's open (`task_base`), and work to merge for it.
    let a_id = a.id.clone();
    let into = b.task_with(&project, "Into", |t| t.merges_into = Some(a_id));
    assert_eq!(b.base.task_base(&into, Some(&project)), a.branch);
    assert_eq!(b.base.stacked_base(&into).map(|t| t.id), Some(a.id.clone()));
    assert!(b.base.has_work_to_merge(&a).await);
    // Merged, it goes where that went.
    b.set(&a.id, |t| t.status = Status::Done);
    assert_eq!(
        b.base
            .task_base(&b.get(&into.id), Some(&project))
            .as_deref(),
        Some("master")
    );
}

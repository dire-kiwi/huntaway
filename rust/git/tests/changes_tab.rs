//! The cases of apps/server/src/git/ChangesTab.test.ts (huntaway's git/git_view tests), on real repositories in temp
//! folders with git with none of the machine's configuration. The old 400 is `Invalid`, the old 409 `Refused`. The
//! parsing cases are `changes::parse`'s own tests.

mod common;

use common::{TestBoard, exists, git, read, write};
use huntaway_git::changes::ChangesError;
use huntaway_git::changes_tab::{ChangesTab, StashRequest};
use huntaway_protocol::rpc::git::{GitResetMode, GitStashAction, GitStatus};

/// What a call failed with: the old status code (400 for `Invalid`, 409 for `Refused`) and the text.
fn fails<T: std::fmt::Debug>(r: Result<T, ChangesError>) -> (u16, String) {
    match r {
        Ok(v) => panic!("it succeeded: {v:?}"),
        Err(ChangesError::Invalid { field, reason }) => (400, format!("{field}: {reason}")),
        Err(ChangesError::Refused { reason, detail }) => {
            (409, format!("{}: {detail}", reason.as_str()))
        }
        Err(e) => (0, e.to_string()),
    }
}

/// git's output, untrimmed (the helper trims it).
fn out(dir: &str, args: &[&str]) -> String {
    let o = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(common::GIT_ENV.iter().copied())
        .output()
        .unwrap();
    assert!(o.status.success());
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn bytes(dir: &str, args: &[&str]) -> Vec<u8> {
    std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(common::GIT_ENV.iter().copied())
        .output()
        .unwrap()
        .stdout
}

fn lines20() -> String {
    (1..=20).map(|i| format!("{i}\n")).collect()
}

/// A repository in a folder of its own, on master, committing as "t".
fn new_repo(dir: &str) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "master"]);
    git(dir, &["config", "user.name", "t"]);
    git(dir, &["config", "user.email", "t@t"]);
}

/// A project on `repo` in a profile of its own, and a task in it (with a worktree unless `use_worktree` is false).
fn task_in(b: &TestBoard, repo: &str, use_worktree: bool) -> String {
    let project = b.project_on(repo, "X");
    b.task_with(&project, "Do it", |t| t.use_worktree = use_worktree)
        .id
}

/// A task with a worktree on a branch with one commit ("branch work"), in a repository whose master has `f.txt` (20
/// numbered lines) and `gone.txt`: the task and its worktree.
async fn task_repo(b: &TestBoard) -> (String, String) {
    let repo = format!("{}/repo", b.temp_dir());
    write(&format!("{repo}/f.txt"), &lines20());
    write(&format!("{repo}/gone.txt"), "bye\n");
    new_repo(&repo);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    let id = task_in(b, &repo, true);
    let task = b.set_up(&id).await.unwrap();
    let wt = task.worktree_path.unwrap();
    write(&format!("{wt}/b.txt"), "b\n");
    git(&wt, &["add", "b.txt"]);
    git(&wt, &["commit", "-qm", "branch work"]);
    (id, wt)
}

fn files(st: &GitStatus) -> Vec<huntaway_protocol::rpc::git::GitFile> {
    st.files.clone().unwrap_or_default()
}

async fn status(c: &ChangesTab, id: &str) -> GitStatus {
    c.status(id).await.unwrap()
}

async fn subjects(c: &ChangesTab, id: &str) -> Vec<String> {
    status(c, id)
        .await
        .commits
        .unwrap_or_default()
        .into_iter()
        .map(|x| x.subject)
        .collect()
}

async fn patch_of(c: &ChangesTab, id: &str, path: &str, staged: bool, untracked: bool) -> String {
    c.diff(id, path, staged, untracked).await.unwrap().patch
}

fn paths(p: &[&str]) -> Vec<String> {
    p.iter().map(|s| (*s).to_owned()).collect()
}

#[tokio::test]
async fn stages_lines_and_files_and_discards_them() {
    let b = TestBoard::new();
    let c = ChangesTab::new(b.base.clone());
    let (id, wt) = task_repo(&b).await;
    let f: String = (1..=20)
        .map(|i| match i {
            2 => "two\n".to_owned(),
            15 => "fifteen\n".to_owned(),
            _ => format!("{i}\n"),
        })
        .collect();
    write(&format!("{wt}/f.txt"), &f);
    std::fs::remove_file(format!("{wt}/gone.txt")).unwrap();
    write(&format!("{wt}/new/u.txt"), "u1\nu2\n");

    let st = status(&c, &id).await;
    assert_eq!(
        files(&st)
            .iter()
            .map(|x| format!("{}{} {}", x.x, x.y, x.path))
            .collect::<Vec<_>>(),
        [" M f.txt", " D gone.txt", "?? new/u.txt"]
    );
    assert_eq!(
        (st.base.clone().flatten(), st.branch.clone().flatten()),
        (
            Some("master".to_owned()),
            Some(git(&wt, &["branch", "--show-current"]))
        )
    );
    assert_eq!(
        st.commits
            .unwrap()
            .iter()
            .map(|x| (x.subject.as_str(), x.on_branch))
            .collect::<Vec<_>>(),
        [("branch work", true), ("init", false)]
    );

    // Two hunks: staging a patch of the first stages just that.
    let patch = patch_of(&c, &id, "f.txt", false, false).await;
    assert_eq!(patch.matches("\n@@ ").count(), 2, "{patch}");
    let first = &patch[..patch.rfind("\n@@ ").unwrap() + 1];
    c.apply(&id, first, true, false).await.unwrap();
    let staged = patch_of(&c, &id, "f.txt", true, false).await;
    assert!(
        staged.contains("+two\n") && !staged.contains("fifteen"),
        "{staged}"
    );
    // …and its reverse unstages it again.
    c.apply(&id, &staged, true, true).await.unwrap();
    assert_eq!(patch_of(&c, &id, "f.txt", true, false).await, "");
    // A patch that no longer fits is refused, with git's reason.
    let err = fails(
        c.apply(&id, &first.replacen("-2\n", "-3\n", 1), true, false)
            .await,
    );
    assert_eq!(err.0, 409, "{}", err.1);

    // An untracked file's diff is as if it were added.
    let u = patch_of(&c, &id, "new/u.txt", false, true).await;
    assert!(
        u.contains("new file mode") && u.contains("+++ b/new/u.txt") && u.contains("+u2\n"),
        "{u}"
    );
    assert_eq!(fails(c.diff(&id, "../x", false, true).await).0, 400);

    // Whole files, and everything.
    c.stage(&id, &paths(&["gone.txt"])).await.unwrap();
    assert_eq!(files(&status(&c, &id).await)[1].x, "D");
    c.stage(&id, &[]).await.unwrap();
    assert_eq!(
        files(&status(&c, &id).await)
            .iter()
            .map(|x| format!("{}{}", x.x, x.y))
            .collect::<Vec<_>>(),
        ["M ", "D ", "A "]
    );
    c.unstage(&id, &paths(&["f.txt"])).await.unwrap();
    assert_eq!(files(&status(&c, &id).await)[0].x, " ");
    c.unstage(&id, &[]).await.unwrap();
    assert_eq!(patch_of(&c, &id, ".", true, false).await, "");

    // HA-341: a folder isn't discarded: its untracked files would go and its tracked ones stay changed.
    write(&format!("{wt}/new/v.txt"), "v\n");
    assert_eq!(fails(c.discard(&id, &paths(&["new"]), false).await).0, 400);
    assert!(exists(&format!("{wt}/new/v.txt")));
    std::fs::remove_file(format!("{wt}/new/v.txt")).unwrap();

    // Discarding what isn't staged goes back to the index; with `staged`, to HEAD.
    git(&wt, &["add", "new/u.txt"]);
    write(&format!("{wt}/new/u.txt"), "changed\n");
    c.discard(&id, &paths(&["gone.txt", "new/u.txt"]), false)
        .await
        .unwrap();
    assert_eq!(read(&format!("{wt}/gone.txt")), "bye\n");
    assert_eq!(read(&format!("{wt}/new/u.txt")), "u1\nu2\n");
    git(&wt, &["add", "f.txt"]);
    write(&format!("{wt}/untracked.txt"), "x\n");
    c.discard(&id, &paths(&["f.txt", "new/u.txt", "untracked.txt"]), true)
        .await
        .unwrap();
    assert_eq!(files(&status(&c, &id).await), vec![]);
    assert!(!exists(&format!("{wt}/new/u.txt")) && !exists(&format!("{wt}/untracked.txt")));
    assert_eq!(read(&format!("{wt}/f.txt")), lines20());
    // Nothing to discard.
    assert_eq!(fails(c.discard(&id, &[], false).await).0, 400);
}

#[tokio::test]
async fn commits_stashes_and_resets() {
    let b = TestBoard::new();
    let c = ChangesTab::new(b.base.clone());
    let (id, wt) = task_repo(&b).await;

    assert_eq!(fails(c.commit(&id, " ", false, false).await).0, 400);
    write(&format!("{wt}/c.txt"), "c\n");
    c.stage(&id, &[]).await.unwrap();
    c.commit(&id, "add c\n\nwith a body", false, false)
        .await
        .unwrap();
    assert_eq!(subjects(&c, &id).await, ["add c", "branch work", "init"]);
    // Amending keeps the message; rewording leaves what's staged.
    write(&format!("{wt}/c.txt"), "cc\n");
    c.stage(&id, &[]).await.unwrap();
    c.commit(&id, "", true, false).await.unwrap();
    assert_eq!(subjects(&c, &id).await, ["add c", "branch work", "init"]);
    assert_eq!(out(&wt, &["show", "HEAD:c.txt"]), "cc\n");
    write(&format!("{wt}/c.txt"), "ccc\n");
    c.stage(&id, &[]).await.unwrap();
    let head = c.commit(&id, "reworded", true, true).await.unwrap();
    assert_eq!(subjects(&c, &id).await, ["reworded", "branch work", "init"]);
    assert_eq!(
        (
            out(&wt, &["show", "HEAD:c.txt"]),
            out(&wt, &["show", ":c.txt"])
        ),
        ("cc\n".to_owned(), "ccc\n".to_owned())
    );
    assert_eq!(head, git(&wt, &["rev-parse", "HEAD"]));

    // A commit's message and changes.
    let shown = c.show(&id, &head, false).await.unwrap();
    assert_eq!(
        (shown.message.as_deref(), shown.sha.as_deref()),
        (Some("reworded"), Some(head.as_str()))
    );
    assert!(shown.patch.contains("+cc\n"));
    assert_eq!(fails(c.show(&id, "HEAD", false).await).0, 400);

    // Stash everything (untracked files too), then pop it, given the stash's commit.
    write(&format!("{wt}/u.txt"), "u\n");
    let push = StashRequest {
        action: GitStashAction::Push,
        mode: None,
        message: Some("wip".into()),
        index: None,
        sha: None,
    };
    c.stash(&id, &push).await.unwrap();
    let st = status(&c, &id).await;
    assert_eq!(files(&st), vec![]);
    let stash = st.stashes.clone().unwrap()[0].clone();
    assert!(stash.subject.ends_with(": wip"));
    let stashed = c.show(&id, &stash.sha, true).await.unwrap();
    assert!(stashed.patch.contains("+u\n"));
    let pop = |of: &str| StashRequest {
        action: GitStashAction::Pop,
        mode: None,
        message: Some(String::new()),
        index: Some(0),
        sha: Some(of.to_owned()),
    };
    let changed = fails(c.stash(&id, &pop(&head)).await);
    assert_eq!(changed.0, 409);
    assert!(changed.1.contains("changed_meanwhile"));
    let bare = StashRequest {
        action: GitStashAction::Pop,
        mode: None,
        message: None,
        index: None,
        sha: None,
    };
    assert_eq!(fails(c.stash(&id, &bare).await).0, 400);
    c.stash(&id, &pop(&stash.sha)).await.unwrap();
    let st = status(&c, &id).await;
    assert_eq!((files(&st).len(), st.stashes.unwrap().len()), (2, 0));

    // A soft reset keeps the undone commit's changes staged.
    let work = status(&c, &id).await.commits.unwrap()[1].sha.clone();
    assert_eq!(
        fails(c.reset(&id, "HEAD~1", GitResetMode::Soft).await).0,
        400
    );
    c.reset(&id, &work, GitResetMode::Soft).await.unwrap();
    assert_eq!(subjects(&c, &id).await, ["branch work", "init"]);
    assert_eq!(out(&wt, &["diff", "--cached", "--name-only"]), "c.txt\n");
}

// HA-42: a project folder inside a bigger repository (a home folder kept as a dotfiles repository) staged, stashed
// and reset that whole repository.
#[tokio::test]
async fn a_folder_inside_a_bigger_repository_is_all_that_is_touched() {
    let b = TestBoard::new();
    let c = ChangesTab::new(b.base.clone());
    let home = format!("{}/home", b.temp_dir());
    let proj = format!("{home}/proj");
    write(&format!("{home}/.bashrc"), "rc\n");
    write(&format!("{proj}/a.txt"), "a\n");
    new_repo(&home);
    git(&home, &["add", "."]);
    git(&home, &["commit", "-qm", "dotfiles"]);
    write(&format!("{home}/.bashrc"), "rc\nmine\n");
    git(&home, &["commit", "-qam", "outside only"]);
    let id = task_in(&b, &proj, false);
    write(&format!("{home}/.bashrc"), "rc\nmine\nmore\n");
    write(&format!("{proj}/a.txt"), "a\nb\n");

    // Only the folder's files and commits.
    let st = status(&c, &id).await;
    assert_eq!(st.folder.clone().flatten().as_deref(), Some("proj/"));
    assert_eq!(
        files(&st)
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        ["proj/a.txt"]
    );
    assert_eq!(
        st.commits
            .unwrap()
            .iter()
            .map(|x| x.subject.as_str())
            .collect::<Vec<_>>(),
        ["dotfiles"]
    );
    assert_eq!(st.stashes, Some(vec![]));
    // Staging everything stages the folder's; files outside it can't be named.
    c.stage(&id, &[]).await.unwrap();
    assert_eq!(
        out(&home, &["diff", "--cached", "--name-only"]),
        "proj/a.txt\n"
    );
    assert_eq!(fails(c.stage(&id, &paths(&[".bashrc"])).await).0, 400);
    assert_eq!(
        fails(c.discard(&id, &paths(&[".bashrc"]), true).await).0,
        400
    );
    let rc = out(&home, &["diff", "--", ".bashrc"]);
    let err = fails(c.apply(&id, &rc, true, false).await);
    assert_eq!(err.0, 400, "{}", err.1);
    let renamed = "diff --git a/proj/a.txt b/.profile\nsimilarity index 100%\nrename from proj/a.txt\nrename to .profile\n";
    assert_eq!(fails(c.apply(&id, renamed, true, false).await).0, 400);
    // What would act on the whole repository is refused.
    let head = git(&home, &["rev-parse", "HEAD"]);
    let first = git(&home, &["rev-parse", "HEAD~"]);
    let reset = fails(c.reset(&id, &first, GitResetMode::Hard).await);
    assert_eq!(reset.0, 409);
    assert!(reset.1.contains("whole_repository"));
    let push = StashRequest {
        action: GitStashAction::Push,
        mode: None,
        message: None,
        index: None,
        sha: None,
    };
    assert_eq!(fails(c.stash(&id, &push).await).0, 409);
    assert_eq!(fails(c.commit(&id, "", true, false).await).0, 409);
    // A commit would take what's staged outside the folder too.
    git(&home, &["add", ".bashrc"]);
    let outside = fails(c.commit(&id, "a", false, false).await);
    assert!(
        outside.0 == 409 && outside.1.contains(".bashrc"),
        "{}",
        outside.1
    );
    git(&home, &["reset", "-q", "--", ".bashrc"]);
    c.commit(&id, "a", false, false).await.unwrap();
    assert_eq!(
        out(&home, &["show", "--name-only", "--format=", "HEAD"]),
        "proj/a.txt\n"
    );
    assert_eq!(git(&home, &["rev-parse", "HEAD~"]), head);
    assert_eq!(read(&format!("{home}/.bashrc")), "rc\nmine\nmore\n");
}

#[tokio::test]
async fn unstages_before_the_first_commit() {
    let b = TestBoard::new();
    let c = ChangesTab::new(b.base.clone());
    let repo = format!("{}/repo", b.temp_dir());
    write(&format!("{repo}/a"), "a\n");
    write(&format!("{repo}/b"), "b\n");
    new_repo(&repo);
    let id = task_in(&b, &repo, false);
    c.stage(&id, &[]).await.unwrap();
    let st = status(&c, &id).await;
    assert_eq!(
        (st.head.clone(), st.commits.clone(), files(&st)[0].x.clone()),
        (Some(None), Some(vec![]), "A".to_owned())
    );
    c.unstage(&id, &paths(&["a"])).await.unwrap();
    assert_eq!(out(&repo, &["diff", "--cached", "--name-only"]), "b\n");
    c.unstage(&id, &[]).await.unwrap();
    assert_eq!(out(&repo, &["diff", "--cached", "--name-only"]), "");
}

// A patch made from a lossily decoded diff wrote U+FFFD into the index in place of a Latin-1 byte.
#[tokio::test]
async fn files_not_in_utf8_are_staged_whole_not_by_line() {
    let b = TestBoard::new();
    let c = ChangesTab::new(b.base.clone());
    let (id, wt) = task_repo(&b).await;
    // A Latin-1 line added to f.txt, and an untracked Latin-1 file.
    let mut f = lines20().into_bytes();
    f.extend([0x63, 0x61, 0x66, 0xe9, 0x0a]);
    std::fs::write(format!("{wt}/f.txt"), &f).unwrap();
    let latin = vec![0x6e, 0x61, 0xef, 0x76, 0x65, 0x0a];
    std::fs::write(format!("{wt}/latin.txt"), &latin).unwrap();
    for (path, untracked, line) in [
        ("f.txt", false, "+caf\u{fffd}\n"),
        ("latin.txt", true, "+na\u{fffd}ve\n"),
    ] {
        let d = c.diff(&id, path, false, untracked).await.unwrap();
        assert_eq!((d.patch.as_str(), d.not_utf8), ("", Some(true)), "{path}");
        assert!(d.preview.unwrap_or_default().contains(line), "{path}");
    }
    // Staged whole, their bytes are kept; and the staged diff isn't for staging by line either.
    c.stage(&id, &paths(&["f.txt", "latin.txt"])).await.unwrap();
    assert_eq!(
        (
            bytes(&wt, &["show", ":f.txt"]),
            bytes(&wt, &["show", ":latin.txt"])
        ),
        (f, latin)
    );
    assert_eq!(
        c.diff(&id, "f.txt", true, false).await.unwrap().not_utf8,
        Some(true)
    );
    // UTF-8 text that isn't ASCII is staged by line as before.
    write(&format!("{wt}/utf8.txt"), "café\n");
    let d = c.diff(&id, "utf8.txt", false, true).await.unwrap();
    assert!(
        d.patch.contains("+café\n") && d.not_utf8.is_none(),
        "{}",
        d.patch
    );
    // Past 4 MiB a diff isn't sent.
    write(
        &format!("{wt}/big.txt"),
        &format!("{}\n", "x".repeat(100)).repeat(42_000),
    );
    let big = c.diff(&id, "big.txt", false, true).await.unwrap();
    assert_eq!(
        serde_json::to_string(&big).unwrap(),
        r#"{"patch":"","too_large":true}"#
    );
}

#[tokio::test]
async fn says_when_there_is_no_repository_and_refuses_to_act_on_one() {
    let b = TestBoard::new();
    let c = ChangesTab::new(b.base.clone());
    let dir = format!("{}/plain", b.temp_dir());
    write(&format!("{dir}/a"), "a\n");
    let id = task_in(&b, &dir, false);
    assert_eq!(
        serde_json::to_string(&status(&c, &id).await).unwrap(),
        r#"{"available":false,"reason":"not a git repository"}"#
    );
    assert_eq!(fails(c.stage(&id, &[]).await).0, 400);
    // A task that isn't there.
    assert!(matches!(
        c.status("nope").await,
        Err(ChangesError::TaskNotFound(_))
    ));
}

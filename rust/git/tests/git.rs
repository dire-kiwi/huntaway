//! apps/server/src/git/Git.test.ts: running git, on real repositories.

mod common;

use common::*;
use huntaway_git::git::{GitOptions, canonicalize};

#[tokio::test]
async fn runs_git_in_a_folder_with_its_failures_typed() {
    let b = TestBoard::new();
    let g = &b.git;
    let repo = b.temp_dir();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
    assert!(g.is_repo(&repo).await);
    assert!(!g.is_repo(&b.temp_dir()).await);
    assert_eq!(g.current_branch(&repo).await.as_deref(), Some("main"));
    let head = g.commit(&repo, "HEAD").await.unwrap();
    assert_eq!(head.len(), 40);
    assert!(head.bytes().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(g.commit(&repo, "nope").await, None);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "two"]);
    let two = g.commit(&repo, "HEAD").await.unwrap();
    assert!(g.is_ancestor(&repo, &head, &two).await);
    assert!(!g.is_ancestor(&repo, &two, &head).await);
    let failed = g
        .ok(&repo, &["rev-parse", "--verify", "nope"])
        .await
        .unwrap_err();
    assert_eq!(failed.command, "git rev-parse --verify nope");
    assert_eq!(failed.code, Some(128));
    // Its stdin, and a non-zero exit as a result.
    let hashed = g
        .run_with(
            &repo,
            &["hash-object", "--stdin"],
            GitOptions::stdin("hello\n"),
        )
        .await
        .unwrap();
    assert_eq!(
        hashed.stdout.trim(),
        "ce013625030ba8dba906f756967f9e9ca394464a"
    );
    assert!(
        !g.run(&repo, &["merge-base", "--is-ancestor", "nope", "HEAD"])
            .await
            .unwrap()
            .ok
    );
}

#[tokio::test]
async fn knows_its_worktrees_and_branch_names() {
    let b = TestBoard::new();
    let g = &b.git;
    let repo = b.temp_dir();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
    let other = format!("{}/wt", b.temp_dir());
    git(&repo, &["worktree", "add", "-q", "-b", "side", &other]);
    assert_eq!(
        g.checked_out_in(&repo, "refs/heads/side").await,
        canonicalize(&other)
    );
    assert_eq!(g.checked_out_in(&repo, "refs/heads/nope").await, None);
    assert!(g.is_worktree_of(&repo, &other).await);
    assert!(g.is_worktree_of(&repo, &repo).await);
    assert!(!g.is_worktree_of(&repo, &b.temp_dir()).await);
    assert!(g.valid_branch_name("ia/he-1-thing").await);
    assert!(!g.valid_branch_name("a..b").await);
    assert!(!g.valid_branch_name("@{-1}").await);
    // Bytes, cut at the cap.
    let out = g
        .bytes(
            &repo,
            &["log", "--format=%H"],
            GitOptions {
                max_bytes: Some(10),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(out.truncated);
    assert_eq!(out.stdout.len(), 10);
}

#[tokio::test]
async fn a_git_that_runs_over_its_time_is_stopped() {
    let b = TestBoard::new();
    let repo = b.temp_dir();
    // Reading a named pipe nobody writes to waits for ever.
    let fifo = b.fifo();
    let failed = b
        .git
        .run_with(
            &repo,
            &["hash-object", &fifo],
            GitOptions {
                timeout: Some(std::time::Duration::from_millis(300)),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        failed,
        huntaway_git::GitFailed {
            command: format!("git hash-object {fifo}"),
            reason: "timed out after 300ms".into(),
            code: None
        }
    );
}

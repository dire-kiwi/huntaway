//! Git stopped before it ends (its request interrupted, its time up) is sent SIGTERM, so it removes its lock files,
//! not SIGKILL, which leaves `.git/index.lock` behind and fails every later git command in the worktree. A fake `git`
//! first on PATH says it started, and on SIGTERM writes to a FIFO the test reads: no sleeps.

use std::ffi::CString;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use huntaway_git::Git;
use huntaway_git::git::GitOptions;

fn fifo(p: &Path) {
    let c = CString::new(p.to_str().unwrap()).unwrap();
    // SAFETY: mkfifo with a valid C string.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
}

/// A `git` that tells `up` it started (a FIFO with `wait_up`, else a file), then waits; on SIGTERM it tells `term`
/// and exits.
fn fake_git(dir: &Path, wait_up: bool) -> (Git, std::path::PathBuf, std::path::PathBuf) {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let (up, term) = (dir.join("up"), dir.join("term"));
    if wait_up {
        fifo(&up);
    }
    fifo(&term);
    let script = bin.join("git");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ntrap 'kill $! 2>/dev/null; echo term > {term}; exit 0' TERM\nsleep 1000 &\necho up > {up}\nwait $!\n",
            term = term.display(),
            up = up.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    (Git::new(vec![("PATH".into(), Some(path))]), up, term)
}

/// What `p` is told, failing rather than hanging when nothing ever is (a SIGKILL runs no trap).
async fn read(p: std::path::PathBuf) -> String {
    let reading = tokio::task::spawn_blocking(move || std::fs::read_to_string(p).unwrap());
    tokio::time::timeout(Duration::from_secs(30), reading)
        .await
        .expect("the fake git never said so")
        .unwrap()
}

#[tokio::test]
async fn git_whose_caller_stops_waiting_gets_sigterm() {
    let dir = tempfile::tempdir().unwrap();
    let (git, up, term) = fake_git(dir.path(), true);
    let wd = dir.path().to_str().unwrap().to_owned();
    let running = tokio::spawn(async move { git.run(&wd, &["commit", "-m", "x"]).await });
    assert_eq!(read(up).await.trim(), "up");
    // A client's interrupt, or its socket closing, aborts the request's task.
    running.abort();
    assert_eq!(read(term).await.trim(), "term");
}

#[tokio::test]
async fn git_out_of_time_gets_sigterm() {
    let dir = tempfile::tempdir().unwrap();
    let (git, _, term) = fake_git(dir.path(), false);
    let wd = dir.path().to_str().unwrap().to_owned();
    let failed = git
        .run_with(
            &wd,
            &["status"],
            GitOptions {
                timeout: Some(Duration::from_millis(200)),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(failed.reason.starts_with("timed out"), "{failed:?}");
    assert_eq!(read(term).await.trim(), "term");
}

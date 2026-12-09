//! Git stopped before it ends (its request interrupted, its time up) is sent SIGTERM, so it removes its lock files,
//! not SIGKILL, which leaves `.git/index.lock` behind and fails every later git command in the worktree. A fake `git`
//! first on PATH says it started, and on SIGTERM writes to a FIFO the test reads: no sleeps.

use std::ffi::CString;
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
    huntaway_platform::proc::write_executable(
        &script,
        format!(
            "#!/bin/sh\ntrap 'kill $! 2>/dev/null; echo term > {term}; exit 0' TERM\nsleep 1000 &\necho up > {up}\nwait $!\n",
            term = term.display(),
            up = up.display()
        ),
    )
    .unwrap();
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
    let mut running = tokio::spawn(async move { git.run(&wd, &["commit", "-m", "x"]).await });
    tokio::select! {
        up = read(up) => assert_eq!(up.trim(), "up"),
        ended = &mut running => panic!("the fake git ended: {ended:?}"),
    }
    // A client's interrupt, or its socket closing, aborts the request's task.
    running.abort();
    assert_eq!(read(term).await.trim(), "term");
}

#[tokio::test]
async fn git_out_of_time_gets_sigterm() {
    let dir = tempfile::tempdir().unwrap();
    let (git, _, term) = fake_git(dir.path(), false);
    let wd = dir.path().to_str().unwrap().to_owned();
    // Read meanwhile: git is waited for, and it waits to be read.
    let told = tokio::spawn(read(term));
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
    assert_eq!(told.await.unwrap().trim(), "term");
}

/// A repository whose `pre-commit` hook starts `sleep`, notes it in `pid`, and waits for it: on SIGTERM too, with
/// `deaf`.
fn slow_hook(dir: &Path, deaf: bool) -> (Git, std::path::PathBuf) {
    let git = |args: &[&str]| {
        let done = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status()
            .unwrap();
        assert!(done.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "t"]);
    git(&["config", "user.email", "t@example.com"]);
    std::fs::write(dir.join("a"), "a").unwrap();
    git(&["add", "a"]);
    let pid = dir.join("pid");
    let trap = if deaf { "trap '' TERM\n" } else { "" };
    huntaway_platform::proc::write_executable(
        dir.join(".git/hooks/pre-commit"),
        format!(
            "#!/bin/sh\n{trap}sleep 1000 &\necho $! > {pid}.part\nmv {pid}.part {pid}\nwait\n",
            pid = pid.display()
        ),
    )
    .unwrap();
    let env = vec![("GIT_CONFIG_GLOBAL".into(), Some("/dev/null".into()))];
    (Git::new(env), pid)
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only looks.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// A commit out of time while its hook runs: the failure, and the pid the hook noted.
async fn commit_out_of_time(git: &Git, dir: &Path, pid: &Path) -> i32 {
    // Longer each time, should this machine be too busy to have started the hook by then.
    for secs in [1, 5, 25] {
        let failed = git
            .run_with(
                dir.to_str().unwrap(),
                &["commit", "-qm", "x"],
                GitOptions {
                    timeout: Some(Duration::from_secs(secs)),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert!(failed.reason.starts_with("timed out"), "{failed:?}");
        if let Ok(p) = std::fs::read_to_string(pid) {
            return p.trim().parse().unwrap();
        }
    }
    panic!("the hook never started");
}

#[tokio::test]
async fn git_out_of_time_has_gone_with_its_hook_before_it_is_reported() {
    for deaf in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (git, pid) = slow_hook(dir.path(), deaf);
        let hook = commit_out_of_time(&git, dir.path(), &pid).await;
        assert!(!alive(hook), "the hook ran on (deaf: {deaf})");
        if !deaf {
            // Nothing is in a retry's way.
            assert!(!dir.path().join(".git/index.lock").exists());
            let retried = git
                .run(dir.path().to_str().unwrap(), &["commit", "-qnm", "x"])
                .await
                .unwrap();
            assert!(retried.ok, "{retried:?}");
        }
    }
}

#[tokio::test]
async fn git_whose_caller_stops_waiting_goes_with_its_hook() {
    let dir = tempfile::tempdir().unwrap();
    let (git, _) = slow_hook(dir.path(), true);
    // The hook's `sleep` holds `held` open: its reader sees the end only once that has gone.
    let held = dir.path().join("held");
    fifo(&held);
    huntaway_platform::proc::write_executable(
        dir.path().join(".git/hooks/pre-commit"),
        format!(
            "#!/bin/sh\ntrap '' TERM\nexec 3> {held}\necho up >&3\nsleep 1000\n",
            held = held.display()
        ),
    )
    .unwrap();
    let mut reader = tokio::net::unix::pipe::OpenOptions::new()
        .open_receiver(&held)
        .unwrap();
    let wd = dir.path().to_str().unwrap().to_owned();
    let running = tokio::spawn(async move { git.run(&wd, &["commit", "-qm", "x"]).await });
    reader.readable().await.unwrap();
    let mut up = [0u8; 3];
    tokio::io::AsyncReadExt::read_exact(&mut reader, &mut up)
        .await
        .unwrap();
    running.abort();
    let mut rest = vec![];
    tokio::time::timeout(
        Duration::from_secs(30),
        tokio::io::AsyncReadExt::read_to_end(&mut reader, &mut rest),
    )
    .await
    .expect("the hook ran on")
    .unwrap();
}

//! Starting the app an update installed, and knowing whether it started: the old app starts the new one with
//! `HUNTAWAY_DESKTOP_UPDATE_READY` naming a file, which the new one writes once its first window is open
//! ([`confirm_started`]). If the new one exits first, or 30 seconds pass, it is stopped (its process group: the server
//! it may have started goes too) and the caller puts the old app back.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The file the new app writes once its first window is open.
pub const READY_ENV: &str = "HUNTAWAY_DESKTOP_UPDATE_READY";
/// How long the new app has to open its window.
pub const START_TIMEOUT: Duration = Duration::from_secs(30);

static READY: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Takes `HUNTAWAY_DESKTOP_UPDATE_READY` out of the environment (so the server and agents this app starts don't see
/// it), for [`confirm_started`]. Called first thing in `main`, before any thread starts.
pub fn take_ready_env() {
    let ready = std::env::var_os(READY_ENV).map(PathBuf::from);
    if ready.is_some() {
        // SAFETY: called at the start of main, while this process has one thread.
        unsafe { std::env::remove_var(READY_ENV) };
    }
    let _ = READY.set(ready);
}

/// This app was started by an update and its first window is open: tells the app that started it (once).
pub fn confirm_started() {
    static DONE: OnceLock<()> = OnceLock::new();
    if let Some(Some(file)) = READY.get()
        && DONE.set(()).is_ok()
        && let Err(e) = std::fs::write(file, "started\n")
    {
        eprintln!("couldn't tell the app that started this one that it's up: {e}");
    }
}

/// The new app to start.
#[derive(Debug, Clone)]
pub struct Relaunch {
    pub exe: PathBuf,
    pub args: Vec<String>,
    /// The file it writes once it's up (removed first).
    pub ready: PathBuf,
    pub timeout: Duration,
}

impl Relaunch {
    /// `exe` with `args`, saying it is up through a file in `dir`.
    pub fn new(exe: PathBuf, args: Vec<String>, dir: &Path) -> Relaunch {
        Relaunch {
            exe,
            args,
            ready: dir.join(format!("update-started-{}", std::process::id())),
            timeout: START_TIMEOUT,
        }
    }
}

/// Starts `r.exe` in its own process group and waits until it says it's up: its pid. Otherwise it's stopped, and why.
pub fn relaunch(r: &Relaunch) -> Result<u32, String> {
    let _ = std::fs::remove_file(&r.ready);
    if let Some(dir) = r.ready.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut command = Command::new(&r.exe);
    command
        .args(&r.args)
        .env(READY_ENV, &r.ready)
        .stdin(Stdio::null());
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = spawn(&mut command).map_err(|e| format!("it couldn't be started: {e}"))?;
    let pid = child.id();
    let started = Instant::now();
    let up = || r.ready.is_file();
    let outcome = loop {
        if up() {
            break Ok(pid);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                break if up() {
                    Ok(pid)
                } else {
                    Err(format!("it exited ({status}) before its window opened"))
                };
            }
            Ok(None) => {}
            Err(e) => break Err(e.to_string()),
        }
        if started.elapsed() > r.timeout {
            break Err(format!(
                "its window didn't open in {} seconds",
                r.timeout.as_secs_f64()
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = std::fs::remove_file(&r.ready);
    if outcome.is_err() {
        stop_group(pid, &mut child);
    }
    outcome
}

/// SIGTERM to the process group `pid` leads, SIGKILL after 5 seconds.
fn stop_group(pid: u32, child: &mut std::process::Child) {
    let group = -(pid as libc::pid_t);
    // SAFETY: kill(2) on the process group of the child this started.
    unsafe { libc::kill(group, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // What is left of the group (the leader, or a server it started).
    // SAFETY: as above.
    unsafe { libc::kill(group, libc::SIGKILL) };
    let _ = child.wait();
}

/// `command` started, tried again for a moment while its file is busy (ETXTBSY: just written, and another thread's
/// child, between its fork and exec, still has it open).
pub(crate) fn spawn(command: &mut Command) -> std::io::Result<std::process::Child> {
    let mut tries = 0;
    loop {
        match command.spawn() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 40 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            other => return other,
        }
    }
}

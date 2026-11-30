//! ia-shim, the per-run supervisor (`Shim`, apps/server/src/runs/Shim.ts; docs/plan/07-agents.md; inventory 01,
//! section 5): finding it, starting a run under it, and the signals the server sends a run's process group. The shim
//! detaches the agent from the server, which never holds a pipe to it and never signals the shim. Every signal is
//! guarded by the boot id in `run.json`: after a reboot a recorded pid may be someone else's process.
//!
//! The kills that carry on after the call returns (SIGKILL after a grace, the watches of `orphan` and `reap`) are tasks
//! of this service, aborted when it is dropped (the server stopping), as the TypeScript's `FiberSet` is.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_platform::config::{ServerConfig, expand_tilde, this_checkout};
use huntaway_store::datadir::run::Marker;
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep};

use crate::dir::RunDir;

/// How long a run's agent has after SIGTERM before SIGKILL.
pub const KILL_GRACE: Duration = Duration::from_secs(10);
/// How long a vanished shim's agent has after SIGTERM before SIGKILL (the old `REAP_GRACE`).
pub const ORPHAN_GRACE: Duration = Duration::from_secs(10);
/// How long the shim of a launch given up on may still start its agent.
pub const REAP_WAIT: Duration = Duration::from_secs(60);
/// How long a reaped agent has after SIGTERM before SIGKILL.
pub const REAP_GRACE: Duration = Duration::from_secs(10);
/// How often `spawn` looks for the agent's `pid` or `exit`, and how many times (5 s in all).
const START_POLL: Duration = Duration::from_millis(50);
const START_CHECKS: u32 = 100;

/// What to run (`ProcessSpec`, agents/AgentDriver.ts): the program, its arguments, the environment pairs added to the
/// agent's, and the folder it runs in (`~` expanded).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcessSpec {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: String,
}

/// A run couldn't be started (`ShimFailed`): `reason` is what the TypeScript says.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct ShimFailed {
    pub run: String,
    pub reason: String,
}

/// What `Shim` takes from the server's configuration.
#[derive(Debug, Clone)]
pub struct ShimConfig {
    /// `--shim-bin`/`HUNTAWAY_SHIM_BIN`.
    pub shim_bin: Option<PathBuf>,
    /// The launcher (`HUNTAWAY_EXE`): a release's ia-shim is beside it.
    pub exe: Option<PathBuf>,
    pub home: PathBuf,
    /// Variables the agent's environment must not have (None) or must have (`agentEnv`).
    pub agent_env: Vec<(String, Option<String>)>,
    /// The checkout's Cargo `target/`, where a built ia-shim is looked for.
    pub target_dir: Option<PathBuf>,
}

impl ShimConfig {
    pub fn from_server(config: &ServerConfig) -> ShimConfig {
        ShimConfig {
            shim_bin: config.shim_bin.clone(),
            exe: config.exe.clone(),
            home: config.home.clone(),
            agent_env: config.agent_env(),
            target_dir: config
                .source_dir
                .clone()
                .or_else(this_checkout)
                .map(|c| c.join("target")),
        }
    }
}

type Signal = libc::c_int;

/// `kill(2)`, ignoring failures; true when it was delivered.
fn signal(pid: i32, sig: Signal) -> bool {
    // SAFETY: kill(2) has no memory effects.
    unsafe { libc::kill(pid, sig) == 0 }
}

/// Whether a process (or, with a negative pid, a process group) exists. One we may not signal exists too.
pub fn is_alive(pid: i32) -> bool {
    // SAFETY: as above.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn mtime(path: &Path) -> Option<std::time::SystemTime> {
    let info = std::fs::metadata(path).ok()?;
    info.is_file()
        .then(|| info.modified().unwrap_or(std::time::UNIX_EPOCH))
}

pub struct Shim {
    dir: Arc<RunDir>,
    config: ShimConfig,
    /// The kills that go on after a call returns; aborted when the service goes.
    background: Mutex<JoinSet<()>>,
}

impl Shim {
    pub fn new(dir: Arc<RunDir>, config: ShimConfig) -> Shim {
        Shim {
            dir,
            config,
            background: Mutex::new(JoinSet::new()),
        }
    }

    pub fn dir(&self) -> &Arc<RunDir> {
        &self.dir
    }

    fn in_background(&self, f: impl Future<Output = ()> + Send + 'static) {
        let mut set = self.background.lock().unwrap_or_else(|e| e.into_inner());
        while set.try_join_next().is_some() {}
        set.spawn(f);
    }

    /// Waits for every kill going on in the background (tests).
    pub async fn settled(&self) {
        loop {
            let next = {
                let mut set = self.background.lock().unwrap_or_else(|e| e.into_inner());
                if set.is_empty() {
                    return;
                }
                // Moved out to wait without holding the lock: a task may start another.
                std::mem::take(&mut *set)
            };
            next.join_all().await;
        }
    }

    /// The ia-shim to run agents under: `--shim-bin`, else the newer of the checkout's `target/{release,debug}/ia-shim`,
    /// else `ia-shim` beside the launcher.
    pub fn binary(&self) -> Option<PathBuf> {
        if let Some(bin) = &self.config.shim_bin {
            return Some(bin.clone());
        }
        let mut found: Option<(PathBuf, std::time::SystemTime)> = None;
        if let Some(target) = &self.config.target_dir {
            for profile in ["release", "debug"] {
                let path = target.join(profile).join("ia-shim");
                if let Some(t) = mtime(&path)
                    && found.as_ref().is_none_or(|(_, best)| t > *best)
                {
                    found = Some((path, t));
                }
            }
        }
        if let Some((path, _)) = found {
            return Some(path);
        }
        let exe = self.config.exe.as_ref()?;
        Some(exe.parent().unwrap_or(Path::new("")).join("ia-shim"))
    }

    /// Starts `ia-shim <run dir> -- <program> <args…>` in the spec's folder with the agent's environment (the
    /// server's without its own settings, plus the spec's pairs), and waits up to 5 seconds for the agent to start
    /// (`pid`) or fail (`exit`). The folder must have been written ([`RunDir::prepare`]).
    pub async fn spawn(&self, run: &str, spec: &ProcessSpec) -> Result<(), ShimFailed> {
        let fail = |reason: String| ShimFailed {
            run: run.to_owned(),
            reason,
        };
        let folder = self.dir.folder(run);
        if folder.pids().1.is_some() || folder.exit().is_some() {
            return Err(fail(format!("run {run} was already started")));
        }
        let Some(shim) = self.binary().filter(|b| mtime(b).is_some()) else {
            return Err(fail("ia-shim not found (build it with `cargo build --release -p ia-shim` at the top of the checkout, or give --shim-bin)".into()));
        };
        let cwd = expand_tilde(Path::new(&spec.cwd), &self.config.home);
        if !cwd.is_dir() {
            return Err(fail(format!(
                "working directory {} does not exist",
                cwd.display()
            )));
        }
        let mut command = tokio::process::Command::new(&shim);
        command
            .arg(self.dir.path(run))
            .arg("--")
            .arg(&spec.program)
            .args(&spec.args)
            .current_dir(&cwd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        for (name, value) in &self.config.agent_env {
            match value {
                Some(v) => command.env(name, v),
                None => command.env_remove(name),
            };
        }
        for (name, value) in &spec.env {
            command.env(name, value);
        }
        // The shim forks and its first process exits at once: the agent is its detached child (in a session of its
        // own). This first process is waited for, never signalled.
        let status = command
            .status()
            .await
            .map_err(|e| fail(format!("failed to launch ia-shim: {e}")))?;
        if !status.success() {
            let code = status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "null".into());
            return Err(fail(format!("ia-shim exited with exit status: {code}")));
        }
        for check in 0..START_CHECKS {
            if folder.pids().1.is_some() {
                return Ok(());
            }
            if let Some(exit) = folder.exit() {
                return Err(fail(
                    exit.error
                        .unwrap_or_else(|| "the run exited immediately".into()),
                ));
            }
            if check + 1 < START_CHECKS {
                sleep(START_POLL).await;
            }
        }
        Err(fail("the run did not start within 5s".into()))
    }

    /// Signals the agent's process group: SIGTERM, and SIGKILL 10 seconds later if it hasn't exited. False when there
    /// is nothing to signal: it has exited, has no pid, or the machine rebooted since it started.
    pub fn kill(&self, run: &str) -> bool {
        let folder = self.dir.folder(run);
        // Not after a reboot: its process group is gone, and its id may be another of the user's now.
        if folder.exit().is_some() || self.dir.rebooted(run) {
            return false;
        }
        let Some(agent) = folder.pids().1 else {
            return false;
        };
        signal(-agent, libc::SIGTERM);
        self.in_background(async move {
            sleep(KILL_GRACE).await;
            if folder.exit().is_none() {
                signal(-agent, libc::SIGKILL);
            }
        });
        true
    }

    /// Kills the agent's process group at once (SIGKILL), so Claude Code doesn't stop its background shells as it
    /// exits: they run in sessions of their own, which outlive it (HA-409). False as [`Shim::kill`].
    pub fn kill_agent_only(&self, run: &str) -> bool {
        let folder = self.dir.folder(run);
        if folder.exit().is_some() || self.dir.rebooted(run) {
            return false;
        }
        match folder.pids().1 {
            Some(agent) if agent > 1 => signal(-agent, libc::SIGKILL),
            _ => false,
        }
    }

    pub fn is_alive(&self, pid: i32) -> bool {
        is_alive(pid)
    }

    /// The run's shim is gone without writing `exit`: its pid is dead, or from before a reboot.
    pub fn vanished(&self, run: &str) -> bool {
        let folder = self.dir.folder(run);
        let Some(shim) = folder.pids().0 else {
            return false;
        };
        let gone = !is_alive(shim) || self.dir.rebooted(run);
        gone && folder.exit().is_none()
    }

    /// Stops the agent of a run whose shim vanished (nothing else will: [`Shim::kill`] goes by the exit the shim
    /// would have written). Marked `orphan` until its group has gone, so a restart carries on. Waits until then.
    pub async fn stop_orphan(&self, run: &str) {
        stop_orphan(self.dir.clone(), run.to_owned()).await
    }

    /// [`Shim::stop_orphan`] in the background (the follower's).
    pub fn stop_orphan_in_background(&self, run: &str) {
        self.in_background(stop_orphan(self.dir.clone(), run.to_owned()));
    }

    /// Carries on stopping a run marked `orphan`: SIGTERM, SIGKILL after 10 seconds, until its process group is gone.
    pub async fn watch_orphan(&self, run: &str) {
        watch_orphan(self.dir.clone(), run.to_owned()).await
    }

    /// Makes sure nothing goes on of a run whose launch failed or was stopped (the old `reap`): its input is closed,
    /// and an agent the shim starts after this is stopped. The shim may start once `spec.json` is written; the run is
    /// marked `reap` while it is watched, so a restart carries on. Returns at once: the watch is the service's.
    pub fn reap(&self, run: &str) {
        let folder = self.dir.folder(run);
        close_input(&folder, run);
        if !folder.file("spec.json").exists() || folder.exit().is_some() {
            return;
        }
        if let Err(e) = folder.set_marker(Marker::Reap, true) {
            tracing::error!(module = "runs", "run={run} marking a run to stop: {e}");
        }
        self.in_background(watch_reap(self.dir.clone(), run.to_owned()));
    }

    /// Watches a run marked `reap` until its agent has exited or can no longer start ([`REAP_WAIT`]), stopping it if
    /// it starts.
    pub async fn watch_reap(&self, run: &str) {
        watch_reap(self.dir.clone(), run.to_owned()).await
    }

    /// After a restart: carries on the kill a run's folder is marked for (`orphan`, `reap`), in the background.
    pub fn resume_marked(&self, run: &str) {
        let folder = self.dir.folder(run);
        if folder.marker(Marker::Orphan) {
            self.in_background(watch_orphan(self.dir.clone(), run.to_owned()));
        }
        if !folder.marker(Marker::Reap) {
            return;
        }
        close_input(&folder, run);
        self.in_background(watch_reap(self.dir.clone(), run.to_owned()));
    }
}

fn close_input(folder: &huntaway_store::datadir::run::RunFolder, run: &str) {
    if let Err(e) = folder.close_input() {
        tracing::error!(module = "runs", "run={run} closing the agent's input: {e}");
    }
}

async fn watch_orphan(dir: Arc<RunDir>, run: String) {
    let folder = dir.folder(&run);
    // Read once: the folder may yet go with its task.
    if let Some(agent) = folder.pids().1
        && !dir.rebooted(&run)
    {
        let since = Instant::now();
        let mut sig = libc::SIGTERM;
        // The group, which may outlive its leader (its id isn't given to a new process while it is in use).
        while is_alive(-agent) {
            if sig == libc::SIGTERM || since.elapsed() >= ORPHAN_GRACE {
                signal(-agent, sig);
                sig = libc::SIGKILL;
            }
            sleep(Duration::from_millis(100)).await;
        }
    }
    if let Err(e) = folder.set_marker(Marker::Orphan, false) {
        tracing::warn!(module = "runs", "run={run} unmarking an orphan: {e}");
    }
}

async fn stop_orphan(dir: Arc<RunDir>, run: String) {
    let folder = dir.folder(&run);
    let Some(agent) = folder.pids().1 else { return };
    if !is_alive(agent) || dir.rebooted(&run) {
        return;
    }
    tracing::warn!(
        module = "runs",
        "run={run} stopping an agent whose supervisor (ia-shim) disappeared"
    );
    if let Err(e) = folder.set_marker(Marker::Orphan, true) {
        tracing::error!(module = "runs", "run={run} marking an agent to stop: {e}");
    }
    watch_orphan(dir, run).await
}

async fn watch_reap(dir: Arc<RunDir>, run: String) {
    let folder = dir.folder(&run);
    let since = Instant::now();
    let mut stopping: Option<Instant> = None;
    while folder.exit().is_none() {
        match folder.pids().1 {
            None => {
                if since.elapsed() >= REAP_WAIT {
                    break;
                }
            }
            // One gone without its exit recorded went with a reboot, say, and another process may have its pid since.
            Some(agent) if !is_alive(agent) || dir.rebooted(&run) => break,
            Some(agent) => match stopping {
                None => {
                    tracing::warn!(
                        module = "runs",
                        "run={run} stopping an agent that started after its launch was given up on"
                    );
                    close_input(&folder, &run);
                    signal(-agent, libc::SIGTERM);
                    stopping = Some(Instant::now());
                }
                Some(at) if at.elapsed() >= REAP_GRACE => {
                    signal(-agent, libc::SIGKILL);
                }
                Some(_) => {}
            },
        }
        sleep(Duration::from_millis(if stopping.is_some() {
            100
        } else {
            20
        }))
        .await;
    }
    if let Err(e) = folder.set_marker(Marker::Reap, false) {
        tracing::warn!(module = "runs", "run={run} unmarking a reap: {e}");
    }
}

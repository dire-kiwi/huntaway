//! `ia-shim`, which every agent runs under so that it outlives the server (docs/plan/07-runs.md): starting one, ending
//! one, and cleaning up after one that is gone.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use crate::app::{App, Inner};
use crate::platform::changes::RunExit;
use crate::platform::proc::{alive, proc, signal_group};
use crate::runs::dir::{Dir, Spec};

const KILL_GRACE: Duration = Duration::from_secs(10);
const REAP_WAIT: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(100);

fn binary(app: &Inner) -> Option<String> {
    if app.config.shim_bin.is_some() {
        return app.config.shim_bin.clone();
    }
    let built = ["release", "debug"].iter().filter_map(|profile| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target").join(profile).join("ia-shim");
        Some((path.metadata().ok().filter(std::fs::Metadata::is_file)?.modified().ok()?, path))
    });
    let newest = built.max().map(|(_, path)| path);
    let beside = || Path::new(&app.config.exe).parent().map(|dir| dir.join("ia-shim"));
    newest.or_else(beside).map(|path| path.to_string_lossy().into_owned())
}

/// Starts an agent under its supervisor, and waits until it runs.
pub async fn spawn(app: &Inner, dir: &Dir, spec: &Spec) -> Result<(), String> {
    if dir.agent_pid().is_some() || dir.exit().is_some() {
        return Err(format!("run {} was already started", dir.run));
    }
    let shim = binary(app)
        .filter(|path| Path::new(path).is_file())
        .ok_or("ia-shim not found (build it with `cargo build --release -p ia-shim` at the top of the checkout, or give --shim-bin)")?;
    let cwd = app.config.expand(&spec.cwd);
    if !Path::new(&cwd).is_dir() {
        return Err(format!("working directory {cwd} does not exist"));
    }
    let run = proc(&shim).arg(dir.path.to_string_lossy()).arg("--").arg(&spec.program).args(spec.args.clone()).cwd(cwd);
    let mut command = run.envs(app.config.agent_env()).envs(spec.env.clone()).command();
    let status = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().await;
    match status {
        Err(e) => return Err(format!("failed to launch ia-shim: {e}")),
        Ok(status) if !status.success() => return Err(format!("ia-shim exited with {status}")),
        Ok(_) => {}
    }
    for _ in 0..100 {
        if dir.agent_pid().is_some() {
            return Ok(());
        }
        if let Some(exit) = dir.exit() {
            return Err(exit.error.unwrap_or_else(|| "the run exited immediately".to_owned()));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err("the run did not start within 5s".to_owned())
}

/// The agent's process, while it is this start's and hasn't ended.
fn running(dir: &Dir) -> Option<u32> {
    if dir.exit().is_some() || dir.rebooted() { None } else { dir.agent_pid() }
}

/// Asks the agent and what it started to end, and makes them a while later. Whether there was an agent to ask.
pub fn kill(dir: &Dir) -> bool {
    let Some(agent) = running(dir) else { return false };
    signal_group(agent, libc::SIGTERM);
    let dir = dir.clone();
    tokio::spawn(async move {
        tokio::time::sleep(KILL_GRACE).await;
        if dir.exit().is_none() {
            signal_group(agent, libc::SIGKILL);
        }
    });
    true
}
/// Ends the agent, and leaves what it started in sessions of their own.
pub fn kill_agent_only(dir: &Dir) -> bool {
    running(dir).is_some_and(|agent| signal_group(agent, libc::SIGKILL))
}

/// Whether the supervisor is gone without having said how the agent ended.
pub fn vanished(dir: &Dir) -> bool {
    dir.shim_pid().is_some_and(|shim| !alive(shim) || dir.rebooted()) && dir.exit().is_none()
}

/// Ends an agent whose supervisor is gone.
pub async fn stop_orphan(dir: Dir) {
    let Some(agent) = dir.agent_pid().filter(|pid| alive(*pid)) else { return };
    if dir.rebooted() {
        return;
    }
    crate::warn!("runs", "run={} stopping an agent whose supervisor (ia-shim) disappeared: {agent}", dir.run);
    dir.mark("orphan", true);
    watch_orphan(dir).await;
}
async fn watch_orphan(dir: Dir) {
    if let Some(agent) = dir.agent_pid().filter(|_| !dir.rebooted()) {
        let since = tokio::time::Instant::now();
        let mut signal = libc::SIGTERM;
        while signal_group(agent, 0) {
            if signal == libc::SIGTERM || since.elapsed() >= KILL_GRACE {
                signal_group(agent, signal);
                signal = libc::SIGKILL;
            }
            tokio::time::sleep(LOOK).await;
        }
    }
    dir.mark("orphan", false);
}

/// Ends a run whose launch was given up on: its agent may start yet.
pub fn reap(dir: &Dir) {
    dir.close_input();
    if dir.has("spec.json") && dir.exit().is_none() {
        dir.mark("reap", true);
        tokio::spawn(watch_reap(dir.clone()));
    }
}
async fn watch_reap(dir: Dir) {
    let since = tokio::time::Instant::now();
    let mut stopping: Option<tokio::time::Instant> = None;
    while dir.exit().is_none() {
        match (dir.agent_pid(), stopping) {
            (None, _) if since.elapsed() >= REAP_WAIT => break,
            (None, _) => {}
            (Some(agent), _) if !alive(agent) || dir.rebooted() => break,
            (Some(agent), None) => {
                crate::warn!("runs", "run={} stopping an agent that started after its launch was given up on", dir.run);
                dir.close_input();
                signal_group(agent, libc::SIGTERM);
                stopping = Some(tokio::time::Instant::now());
            }
            (Some(agent), Some(at)) if at.elapsed() >= KILL_GRACE => {
                signal_group(agent, libc::SIGKILL);
            }
            _ => {}
        }
        tokio::time::sleep(if stopping.is_some() { LOOK } else { LOOK / 5 }).await;
    }
    dir.mark("reap", false);
}
/// Goes on with what a server before this one was ending.
pub fn resume_marked(dir: &Dir) {
    if dir.has("orphan") {
        tokio::spawn(watch_orphan(dir.clone()));
    }
    if dir.has("reap") {
        dir.close_input();
        tokio::spawn(watch_reap(dir.clone()));
    }
}

const FOLLOW: Duration = Duration::from_millis(200);
/// How many looks at an output with nothing new go between checks that its supervisor is still there.
const CHECK_EVERY: u32 = 10;

/// Follows an agent's output until it has ended.
pub async fn follow(app: App, run: crate::runs::run::Run) {
    let dir = app.run_dir(&run.id);
    let mut offset = run.out_offset;
    let mut idle = 0;
    let (exit, tail) = loop {
        let chunk = dir.output(offset);
        for (line, end) in &chunk.lines {
            super::output::handle(&app, &run, line, *end).await;
        }
        if chunk.end > offset {
            offset = chunk.end;
            if let Err(e) = app.tx(|t| super::run::save_offset(t, &run.id, offset)) {
                crate::error!("runs", "run={} {e}", run.id);
            }
        }
        if let (Some(exit), true) = (chunk.exit, chunk.drained) {
            break (exit, dir.error_tail());
        }
        if !chunk.lines.is_empty() {
            continue;
        }
        if !dir.exists() {
            break (RunExit { error: Some("the run's folder was removed".into()), ..RunExit::default() }, String::new());
        }
        idle += 1;
        if idle % CHECK_EVERY == 0 && vanished(&dir) {
            tokio::spawn(stop_orphan(dir.clone()));
            let gone = RunExit { error: Some("the run's supervisor (ia-shim) disappeared".into()), ..RunExit::default() };
            match dir.write_exit(&gone) {
                Ok(()) => continue,
                Err(e) => crate::error!("runs", "{e}"),
            }
        }
        tokio::time::sleep(FOLLOW).await;
    };
    super::output::released(&app, &run);
    app.changes.offer(crate::platform::changes::Change::RunExited { run: run.id, task: run.task_id, exit, error_tail: tail });
}

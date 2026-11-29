//! ia-shim for real (the workspace's build), with trivial programs as agents, and the signals the server sends a run's
//! process group. The cases of apps/server/src/runs/Shim.test.ts (the environment case is shim_env.rs).

mod common;

use std::path::PathBuf;

use common::{Options, TestRuns, agent_process, ensure_shim};
use huntaway_platform::changes::RunExitStatus;
use huntaway_runs::follower::SHIM_VANISHED;
use huntaway_runs::shim::{ProcessSpec, is_alive};
use huntaway_runs::{Run, RunKind};
use huntaway_store::datadir::run::{Launch, Marker};

fn with_shim() -> TestRuns {
    let shim = ensure_shim().expect("ia-shim builds (cargo build -p ia-shim)");
    TestRuns::with(Options {
        shim_bin: Some(shim),
        ..Options::default()
    })
}

/// A run's row and folder written for `program`, not yet started; its folder made in the test's.
fn prepared(
    t: &TestRuns,
    program: &str,
    args: &[&str],
    prompt: &str,
    input: bool,
    cwd: Option<&str>,
) -> (Run, ProcessSpec) {
    let task = t.fake_task();
    let run = t.new_run(&task, RunKind::Prompt);
    let work: PathBuf = t.tmp.path().join(format!("work-{}", run.id));
    std::fs::create_dir_all(&work).unwrap();
    let cwd = cwd
        .map(str::to_owned)
        .unwrap_or_else(|| work.to_string_lossy().into_owned());
    let launch = Launch {
        prompt: prompt.into(),
        input,
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        cwd: cwd.clone(),
        ..Launch::default()
    };
    t.dir.prepare(&run.id, &launch).unwrap();
    let spec = ProcessSpec {
        program: program.into(),
        args: launch.args.clone(),
        env: vec![],
        cwd,
    };
    (run, spec)
}

fn exit(code: Option<i32>, signal: Option<i32>) -> RunExitStatus {
    RunExitStatus {
        code,
        signal,
        error: None,
    }
}

#[tokio::test]
async fn relays_the_prompt_and_then_the_input_to_the_agent_and_records_how_it_exited() {
    let mut t = with_shim();
    let (run, spec) = prepared(&t, "cat", &[], "hello\n", true, None);
    t.shim.spawn(&run.id, &spec).await.unwrap();
    let (shim, agent) = t.dir.folder(&run.id).pids();
    assert!(shim.is_some() && agent.is_some());
    t.follower.follow(run.clone());
    assert_eq!(t.line().await, "hello");
    assert!(
        t.dir
            .folder(&run.id)
            .append_input(r#"{"type":"user"}"#)
            .unwrap()
    );
    assert_eq!(t.line().await, r#"{"type":"user"}"#);
    t.dir.folder(&run.id).close_input().unwrap();
    assert_eq!(t.exited().await.2, exit(Some(0), None));
    // Started once.
    let again = t.shim.spawn(&run.id, &spec).await.unwrap_err();
    assert!(again.reason.contains("was already started"), "{again}");
}

#[tokio::test]
async fn fails_a_launch_the_shim_could_not_start_or_that_has_nowhere_to_run() {
    let t = with_shim();
    let (missing, spec) = prepared(&t, "/nonexistent/claude", &[], "", false, None);
    let e = t.shim.spawn(&missing.id, &spec).await.unwrap_err();
    assert!(
        e.reason.contains("failed to start /nonexistent/claude"),
        "{e}"
    );
    let (nowhere, spec) = prepared(&t, "true", &[], "", false, Some("/nonexistent/folder"));
    let e = t.shim.spawn(&nowhere.id, &spec).await.unwrap_err();
    assert_eq!(
        e.reason,
        "working directory /nonexistent/folder does not exist"
    );
}

#[tokio::test]
async fn says_where_to_get_ia_shim_when_there_is_none() {
    let t = TestRuns::new();
    let (run, spec) = prepared(&t, "true", &[], "", false, None);
    let e = t.shim.spawn(&run.id, &spec).await.unwrap_err();
    assert_eq!(
        e.reason,
        "ia-shim not found (build it with `cargo build --release -p ia-shim` at the top of the checkout, or give --shim-bin)"
    );
}

#[tokio::test]
async fn stops_a_run_s_agent_with_sigterm_to_its_process_group() {
    let t = with_shim();
    let (run, spec) = prepared(&t, "sleep", &["30"], "", false, None);
    t.shim.spawn(&run.id, &spec).await.unwrap();
    t.follower.follow(run.clone());
    assert!(t.shim.kill(&run.id));
    assert_eq!(t.exited().await.2, exit(None, Some(15)));
    // Nothing left to stop.
    assert!(!t.shim.kill(&run.id));
}

// HA-341: stopping a run from before a reboot signalled whatever process group now had its agent's pid.
#[tokio::test]
async fn a_run_from_before_a_reboot_isn_t_signalled() {
    let t = with_shim();
    let (other, reaped) = agent_process("echo ready; exec sleep 30").await;
    let agent = t.fake_agent("", None);
    std::fs::write(agent.dir.join("pid"), other.to_string()).unwrap();
    std::fs::write(
        agent.dir.join("run.json"),
        r#"{"boot":"a boot before this one","format":6}"#,
    )
    .unwrap();
    assert!(!t.shim.kill(&agent.run.id));
    assert!(!t.shim.kill_agent_only(&agent.run.id));
    assert!(is_alive(other));
    unsafe { libc::kill(-other, libc::SIGKILL) };
    reaped.await.unwrap();
}

// The old "an agent that outlives its shim is stopped": the follower ends the run and stops its agent.
#[tokio::test(start_paused = true)]
async fn an_agent_that_outlives_its_shim_is_stopped() {
    let t = with_shim();
    let (orphan, reaped) = agent_process("echo ready; exec sleep 60").await;
    let agent = t.fake_agent("", None);
    std::fs::write(agent.dir.join("pid"), orphan.to_string()).unwrap();
    // Its shim was killed (by hand, or by the OOM killer).
    agent.shim_gone();
    t.follower.follow(agent.run.clone());
    let vanished = RunExitStatus {
        code: None,
        signal: None,
        error: Some(SHIM_VANISHED.into()),
    };
    assert_eq!(t.exited().await.2, vanished);
    // Stopped: its process ends.
    reaped.await.unwrap();
    t.shim.settled().await;
    assert!(!t.dir.folder(&agent.run.id).marker(Marker::Orphan));
}

#[tokio::test(start_paused = true)]
async fn an_orphan_that_ignores_sigterm_is_killed_after_its_grace() {
    let t = with_shim();
    let (orphan, reaped) = agent_process("trap '' TERM; echo ready; exec sleep 60").await;
    let agent = t.fake_agent("", None);
    std::fs::write(agent.dir.join("pid"), orphan.to_string()).unwrap();
    let started = tokio::time::Instant::now();
    t.shim.stop_orphan(&agent.run.id).await;
    assert!(started.elapsed() >= huntaway_runs::shim::ORPHAN_GRACE);
    assert!(!t.dir.folder(&agent.run.id).marker(Marker::Orphan));
    assert!(!is_alive(-orphan));
    reaped.await.unwrap();
}

// huntaway's launch.test.ts a_launch_that_fails_leaves_no_agent_behind: given up on (or stopped) before ia-shim had
// started the agent, which it does after.
#[tokio::test(start_paused = true)]
async fn an_agent_the_shim_starts_after_its_launch_was_given_up_on_is_stopped() {
    let t = with_shim();
    let agent = t.fake_agent("", None);
    std::fs::write(agent.dir.join("spec.json"), "{}").unwrap();
    t.shim.reap(&agent.run.id);
    assert!(
        agent.input_closed(),
        "an agent that reads its input as it works isn't left waiting for more"
    );
    assert!(t.dir.folder(&agent.run.id).marker(Marker::Reap));
    let (late, reaped) = agent_process("echo ready; exec sleep 60").await;
    std::fs::write(agent.dir.join("pid"), late.to_string()).unwrap();
    reaped.await.unwrap();
    t.shim.settled().await;
    assert!(!t.dir.folder(&agent.run.id).marker(Marker::Reap));
}

#[tokio::test(start_paused = true)]
async fn a_late_agent_that_ignores_sigterm_is_killed_after_reap_grace_one_that_never_starts_is_given_up_after_reap_wait()
 {
    let t = with_shim();
    let agent = t.fake_agent("", None);
    std::fs::write(agent.dir.join("spec.json"), "{}").unwrap();
    let (late, reaped) = agent_process("trap '' TERM; echo ready; exec sleep 60").await;
    std::fs::write(agent.dir.join("pid"), late.to_string()).unwrap();
    t.dir
        .folder(&agent.run.id)
        .set_marker(Marker::Reap, true)
        .unwrap();
    t.shim.watch_reap(&agent.run.id).await;
    assert!(!is_alive(-late));
    assert!(!t.dir.folder(&agent.run.id).marker(Marker::Reap));
    reaped.await.unwrap();
    // No spec.json: the shim was never asked to start, so there is nothing to watch.
    let never = t.fake_agent("", None);
    t.shim.reap(&never.run.id);
    assert!(!t.dir.folder(&never.run.id).marker(Marker::Reap));
    let slow = t.fake_agent("", None);
    std::fs::write(slow.dir.join("spec.json"), "{}").unwrap();
    let started = tokio::time::Instant::now();
    t.shim.watch_reap(&slow.run.id).await;
    assert!(started.elapsed() >= huntaway_runs::shim::REAP_WAIT);
}

// After a restart, the kills a folder is marked for carry on.
#[tokio::test(start_paused = true)]
async fn a_restart_carries_on_the_kills_a_folder_is_marked_for() {
    let t = with_shim();
    let orphaned = t.fake_agent("", None);
    let (orphan, orphan_reaped) = agent_process("echo ready; exec sleep 60").await;
    std::fs::write(orphaned.dir.join("pid"), orphan.to_string()).unwrap();
    t.dir
        .folder(&orphaned.run.id)
        .set_marker(Marker::Orphan, true)
        .unwrap();
    let reaped_run = t.fake_agent("", None);
    let (late, late_reaped) = agent_process("echo ready; exec sleep 60").await;
    std::fs::write(reaped_run.dir.join("pid"), late.to_string()).unwrap();
    t.dir
        .folder(&reaped_run.run.id)
        .set_marker(Marker::Reap, true)
        .unwrap();
    t.recovery.resume_marked();
    orphan_reaped.await.unwrap();
    late_reaped.await.unwrap();
    t.shim.settled().await;
    assert!(!t.dir.folder(&orphaned.run.id).marker(Marker::Orphan));
    assert!(!t.dir.folder(&reaped_run.run.id).marker(Marker::Reap));
    assert!(reaped_run.input_closed());
}

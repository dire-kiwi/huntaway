//! A run's follower with the fake agent on tokio's paused clock: the lines it hands on, the offset it saves, and when it
//! tells the reactor the run has exited. The cases of apps/server/src/runs/RunFollower.test.ts.

mod common;

use common::{BOOT, TestRuns, said};
use huntaway_platform::changes::RunExitStatus;
use huntaway_runs::follower::{FOLDER_REMOVED, SHIM_VANISHED};
use huntaway_store::datadir::run::RunExit;

fn exit(code: Option<i32>, signal: Option<i32>) -> RunExitStatus {
    RunExitStatus {
        code,
        signal,
        error: None,
    }
}

#[tokio::test(start_paused = true)]
async fn hands_on_each_line_in_order_saves_the_offset_and_tells_of_the_exit_once_everything_is_read()
 {
    let mut t = TestRuns::new();
    let agent = t.fake_agent("", None);
    agent.write(&[&said("one"), &said("two")]);
    t.follower.follow(agent.run.clone());
    assert!(t.follower.is_following(&agent.run.id));
    assert_eq!([t.line().await, t.line().await], [said("one"), said("two")]);
    // More while it waits, then the exit with a last line after it.
    agent.write(&[&said("three")]);
    assert_eq!(t.line().await, said("three"));
    agent.write(&[&said("four")]);
    agent.end(Some(0), None);
    let (run, task, exited, tail) = t.exited().await;
    assert_eq!(
        (run, task, exited, tail),
        (
            agent.run.id.clone(),
            agent.run.task_id.clone(),
            exit(Some(0), None),
            String::new()
        )
    );
    assert_eq!(t.lines_now(), [said("four")]);
    let size = std::fs::metadata(agent.dir.join("out.jsonl"))
        .unwrap()
        .len();
    assert_eq!(
        t.repo.get(&agent.run.id).unwrap().unwrap().out_offset as u64,
        size
    );
    // Told once: the follower has ended.
    assert!(!t.follower.is_following(&agent.run.id));
}

#[tokio::test(start_paused = true)]
async fn a_restarted_server_goes_on_from_the_saved_offset() {
    let mut t = TestRuns::new();
    let before = format!("{}\n{}\n", said("one"), said("two"));
    let agent = t.fake_agent(
        &format!("{before}{}\n", said("three")),
        Some(before.len() as u64),
    );
    agent.end(Some(0), None);
    t.follower.follow(agent.run.clone());
    t.exited().await;
    assert_eq!(t.lines_now(), [said("three")]);
}

#[tokio::test(start_paused = true)]
async fn takes_in_the_last_line_of_an_exited_run_whole_and_quotes_the_end_of_err_log() {
    let mut t = TestRuns::new();
    let agent = t.fake_agent(&format!("{}\n{}", said("one"), said("cut")), None);
    std::fs::write(agent.dir.join("err.log"), "it broke\n").unwrap();
    agent.end(Some(1), None);
    t.follower.follow(agent.run.clone());
    let (_, _, exited, tail) = t.exited().await;
    assert_eq!((exited, tail.as_str()), (exit(Some(1), None), "it broke\n"));
    assert_eq!(t.lines_now(), [said("one"), said("cut")]);
}

#[tokio::test(start_paused = true)]
async fn ends_a_run_whose_shim_vanished_without_writing_its_exit() {
    let mut t = TestRuns::new();
    let agent = t.fake_agent(&format!("{}\n", said("working")), None);
    agent.shim_gone();
    t.follower.follow(agent.run.clone());
    let (_, _, exited, _) = t.exited().await;
    let vanished = RunExitStatus {
        code: None,
        signal: None,
        error: Some(SHIM_VANISHED.into()),
    };
    assert_eq!(exited, vanished);
    // Recorded for a restarted server, as the shim would have.
    assert_eq!(
        t.dir.folder(&agent.run.id).exit(),
        Some(RunExit {
            code: None,
            signal: None,
            error: Some(SHIM_VANISHED.into())
        })
    );
    assert_eq!(t.lines_now(), [said("working")]);
    t.shim.settled().await;
}

#[tokio::test(start_paused = true)]
async fn ends_a_run_whose_folder_was_removed() {
    let mut t = TestRuns::new();
    let agent = t.fake_agent(&format!("{}\n", said("working")), None);
    t.follower.follow(agent.run.clone());
    assert_eq!(t.line().await, said("working"));
    t.dir.remove(&agent.run.id).unwrap();
    let (_, _, exited, tail) = t.exited().await;
    let removed = RunExitStatus {
        code: None,
        signal: None,
        error: Some(FOLDER_REMOVED.into()),
    };
    assert_eq!((exited, tail), (removed, String::new()));
}

#[tokio::test(start_paused = true)]
async fn stopping_the_follower_leaves_the_agent_alone() {
    let mut t = TestRuns::new();
    let agent = t.fake_agent(&format!("{}\n", said("working")), None);
    t.follower.follow(agent.run.clone());
    assert_eq!(t.line().await, said("working"));
    t.follower.stop(&agent.run.id);
    assert!(!t.follower.is_following(&agent.run.id));
    assert_eq!(t.dir.folder(&agent.run.id).exit(), None);
    assert!(!agent.input_closed());
}

#[tokio::test(start_paused = true)]
async fn tells_the_line_handler_when_it_lets_a_run_go_the_run_exited_or_following_it_was_stopped() {
    let mut t = TestRuns::new();
    let ending = t.fake_agent(&format!("{}\n", said("working")), None);
    t.follower.follow(ending.run.clone());
    assert_eq!(t.line().await, said("working"));
    ending.end(Some(0), None);
    t.exited().await;
    assert_eq!(t.released.recv().await.unwrap(), ending.run.id);
    let stopped = t.fake_agent(&format!("{}\n", said("working")), None);
    t.follower.follow(stopped.run.clone());
    assert_eq!(t.line().await, said("working"));
    t.follower.stop(&stopped.run.id);
    assert_eq!(t.released.recv().await.unwrap(), stopped.run.id);
}

#[tokio::test(start_paused = true)]
async fn following_a_run_again_replaces_the_first() {
    let mut t = TestRuns::new();
    let agent = t.fake_agent(&format!("{}\n", said("working")), None);
    t.follower.follow(agent.run.clone());
    assert_eq!(t.line().await, said("working"));
    // From its saved offset now: the line isn't handed on twice.
    let now = t.repo.get(&agent.run.id).unwrap().unwrap();
    t.follower.follow(now);
    assert_eq!(t.released.recv().await.unwrap(), agent.run.id);
    agent.write(&[&said("more")]);
    agent.end(Some(0), None);
    t.exited().await;
    assert_eq!(t.lines_now(), [said("more")]);
    assert!(!t.follower.is_following(&agent.run.id));
}

#[tokio::test]
async fn tells_a_vanished_shim_from_a_live_one() {
    let t = TestRuns::new();
    let agent = t.fake_agent("", None);
    // No shim.pid: not started by a shim this server can check on.
    assert!(!t.shim.vanished(&agent.run.id));
    // Its shim is this process, for the test: alive.
    std::fs::write(agent.dir.join("shim.pid"), std::process::id().to_string()).unwrap();
    assert!(!t.shim.vanished(&agent.run.id));
    // From before a reboot, whatever has its pid now is not its shim.
    std::fs::write(
        agent.dir.join("run.json"),
        r#"{"boot":"a boot before this one","format":6}"#,
    )
    .unwrap();
    assert_ne!(BOOT, "a boot before this one");
    assert!(t.shim.vanished(&agent.run.id));
    agent.shim_gone();
    assert!(t.shim.vanished(&agent.run.id));
    // Once it has its exit, it is over, not vanished.
    agent.end(Some(0), None);
    assert!(!t.shim.vanished(&agent.run.id));
}

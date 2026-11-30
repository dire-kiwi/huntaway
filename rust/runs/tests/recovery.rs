//! What a starting server does with the runs it finds (`Runs.reattach`'s run half): a newer build's run and one never
//! started are given up, any other run that hadn't exited goes on from its saved offset.

mod common;

use common::{TestRuns, said};
use huntaway_runs::RunPhase;
use huntaway_runs::recovery::{Adopted, NEVER_STARTED, STARTED_BY_NEWER};
use huntaway_store::datadir::run::Marker;

#[tokio::test(start_paused = true)]
async fn a_run_a_newer_build_started_is_given_up_and_whatever_it_starts_is_stopped() {
    let t = TestRuns::new();
    let agent = t.fake_agent(&format!("{}\n", said("working")), None);
    std::fs::write(
        agent.dir.join("run.json"),
        r#"{"boot":"this-boot","format":7}"#,
    )
    .unwrap();
    std::fs::write(agent.dir.join("spec.json"), "{}").unwrap();
    let adopted = t.recovery.reattach();
    assert_eq!(
        adopted,
        [Adopted::GivenUp {
            run: agent.run.clone(),
            error: STARTED_BY_NEWER
        }]
    );
    let (run, _, exit, tail) = t.exited().await;
    assert_eq!(
        (run, exit.error.as_deref(), tail.as_str()),
        (agent.run.id.clone(), Some(STARTED_BY_NEWER), "")
    );
    assert!(!t.follower.is_following(&agent.run.id));
    assert!(agent.input_closed());
    assert!(t.dir.folder(&agent.run.id).marker(Marker::Reap));
    // Nothing starts within REAP_WAIT: the watch gives up and the marker goes.
    t.shim.settled().await;
    assert!(!t.dir.folder(&agent.run.id).marker(Marker::Reap));
}

#[tokio::test(start_paused = true)]
async fn a_run_stopped_before_its_agent_started_is_given_up() {
    let t = TestRuns::new();
    let task = t.fake_task();
    let run = t.new_run(&task, huntaway_runs::RunKind::Prompt);
    let folder = t.dir.folder(&run.id);
    t.dir
        .prepare(
            &run.id,
            &huntaway_store::datadir::run::Launch {
                input: true,
                cwd: "/".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!folder.started());
    assert_eq!(
        t.recovery.adopt(&run).unwrap(),
        Some(Adopted::GivenUp {
            run: run.clone(),
            error: NEVER_STARTED
        })
    );
    assert_eq!(t.exited().await.2.error.as_deref(), Some(NEVER_STARTED));
    assert!(folder.input_closed());
    assert!(folder.marker(Marker::Reap));
    t.shim.settled().await;
}

#[tokio::test(start_paused = true)]
async fn a_live_run_goes_on_from_its_saved_offset_and_one_still_preparing_is_set_running() {
    let mut t = TestRuns::new();
    let one = format!("{}\n", said("one"));
    let agent = t.fake_agent(&format!("{one}{}\n", said("two")), Some(one.len() as u64));
    t.repo
        .set_phase(&agent.run.id, RunPhase::Preparing)
        .unwrap();
    // One that has exited is left alone.
    let done = t.fake_agent("", None);
    t.repo.end(&done.run.id, common::AT).unwrap();
    let adopted = t.recovery.reattach();
    let [Adopted::Resumed(now)] = adopted.as_slice() else {
        panic!("{adopted:?}")
    };
    assert_eq!(
        (now.id.as_str(), now.phase),
        (agent.run.id.as_str(), RunPhase::Running)
    );
    assert!(t.follower.is_following(&agent.run.id));
    assert_eq!(t.line().await, said("two"));
    agent.write(&[&said("three")]);
    agent.end(Some(0), None);
    let (run, _, exit, _) = t.exited().await;
    assert_eq!((run, exit.code), (agent.run.id.clone(), Some(0)));
    assert_eq!(t.lines_now(), [said("three")]);
    assert!(!t.follower.is_following(&done.run.id));
}

//! A run's background work on the whole board's services with a scripted agent: the cases of
//! apps/server/src/runs/BackgroundWork.test.ts (HA-187, HA-405, HA-409, HE-95, HE-106). The runs here take input, so a
//! shell that ends by itself between turns gets `BACKGROUND_GRACE` for the turn Claude Code takes on it.
//! `background_wait`'s file is written directly.

mod common;

use std::time::Duration;

use common::board::{Agent, Board};
use huntaway_agents::prompts::Prompts;
use huntaway_platform::changes::RunExitStatus;
use huntaway_protocol::contracts::{BackgroundItemKind, BackgroundWork as Work, Status};
use huntaway_runs::background::{detachable, label_of, may_outlive_turn, parse_background, task};
use huntaway_runs::hooks::Background;
use huntaway_runs::input::Timer;
use huntaway_runs::queue::Outgoing;
use huntaway_runs::{StopState, background};
use huntaway_store::datadir::run::BackgroundTask;
use serde_json::{Value, json};

const AT: &str = "2026-11-12T00:00:00.000Z";

fn shells(ids: &[&str]) -> Value {
    json!({"type": "system", "subtype": "background_tasks_changed",
        "tasks": ids.iter().map(|id| json!({"task_id": id, "task_type": "local_bash", "description": format!("server {id}")})).collect::<Vec<_>>()})
}

fn said(text: &str) -> Value {
    json!({"type": "assistant", "parent_tool_use_id": null, "message": {"content": [{"type": "text", "text": text}]}})
}

fn result() -> Value {
    json!({"type": "result", "subtype": "success", "is_error": false, "total_cost_usd": 0, "num_turns": 1, "session_id": "s1"})
}

fn bash(id: &str, command: &str) -> Value {
    json!({"type": "assistant", "parent_tool_use_id": null,
        "message": {"content": [{"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command, "run_in_background": true}}]}})
}

fn started(task_id: &str, tool_use_id: &str, description: Option<&str>) -> Value {
    let mut v = json!({"type": "system", "subtype": "task_started", "task_id": task_id, "tool_use_id": tool_use_id, "task_type": "local_bash"});
    if let Some(d) = description {
        v["description"] = json!(d);
    }
    v
}

fn work(b: &Board, id: &str) -> Option<Work> {
    b.task(id).background_work
}

/// The `stop_task` requests written to the agent's input.
fn stop_tasks(a: &Agent) -> Vec<Value> {
    a.input()
        .into_iter()
        .filter(|l| l["request"]["subtype"] == "stop_task")
        .collect()
}

/// A shell the Bash tool started in the background.
fn shell(id: &str, command: &str) -> BackgroundTask {
    shell_by(id, command, "Bash")
}

fn shell_by(id: &str, command: &str, tool: &str) -> BackgroundTask {
    task(
        Some(id.into()),
        Some("local_bash".into()),
        None,
        None,
        Some(command.into()),
        Some(tool.into()),
    )
}

fn plain(id: Option<&str>, kind: Option<&str>, description: Option<&str>) -> BackgroundTask {
    BackgroundTask {
        id: id.map(str::to_owned),
        kind: kind.map(str::to_owned),
        description: description.map(str::to_owned),
        since: None,
        command: None,
        tool: None,
    }
}

const KILLED: RunExitStatus = RunExitStatus {
    code: None,
    signal: Some(15),
    error: None,
};

#[tokio::test(start_paused = true)]
async fn a_turn_that_leaves_only_a_shell_going_leaves_the_task_idle_a_message_goes_straight_in() {
    let b = Board::with(false, true);
    let (id, agent) = b.running();
    b.output(
        &agent,
        &[
            bash("tu1", "python3 -m http.server 0"),
            shells(&["b1"]),
            started("b1", "tu1", Some("server b1")),
        ],
    )
    .await;
    let w = work(&b, &id).unwrap();
    // Working on its turn still.
    assert!(!w.idle);
    assert_eq!(
        w.tasks
            .iter()
            .map(|t| (
                t.id.clone(),
                t.kind,
                t.description.clone(),
                t.command.clone(),
                t.waited
            ))
            .collect::<Vec<_>>(),
        vec![(
            Some("b1".into()),
            BackgroundItemKind::Shell,
            Some("server b1".into()),
            Some("python3 -m http.server 0".into()),
            false
        )]
    );
    b.output(&agent, &[result()]).await;
    let w = work(&b, &id).unwrap();
    assert_eq!((w.idle, w.run_id.as_str()), (true, agent.id.as_str()));
    assert!(!agent.input_closed());
    // A message goes straight in, and the task is working again at once.
    let t = b.runs.send(&id, Outgoing::user("is it up?")).await.unwrap();
    assert_eq!(t.queued_message, None);
    b.work.sync(&agent.id);
    assert!(!work(&b, &id).unwrap().idle);
    let steer = t.steering[0].id.clone();
    b.output(
        &agent,
        &[
            json!({"type": "user", "isReplay": true, "uuid": steer, "message": {"role": "user", "content": "is it up?"}}),
            result(),
        ],
    )
    .await;
    assert!(work(&b, &id).unwrap().idle);
    // Once it has ended, nothing is left to show; the run takes its turn on it, or ends after BACKGROUND_GRACE.
    b.output(&agent, &[shells(&[])]).await;
    assert_eq!(work(&b, &id), None);
    assert!(!agent.input_closed());
    tokio::time::sleep(Duration::from_secs(120)).await;
    b.input.settled(&agent.id, Timer::Grace).await;
    assert!(agent.input_closed());
}

#[tokio::test]
async fn a_turn_the_agent_takes_on_its_own_shows_the_task_working_from_its_first_message() {
    let b = Board::with(false, true);
    let (id, agent) = b.running();
    b.output(
        &agent,
        &[
            bash("tu1", "make watch"),
            shells(&["b1"]),
            started("b1", "tu1", Some("server b1")),
            result(),
        ],
    )
    .await;
    assert!(work(&b, &id).unwrap().idle);
    // Claude Code takes a turn on its own (a shell's outcome, say): its first message finds the run between turns.
    b.output(&agent, &[said("The build finished.")]).await;
    assert!(!b.row(&agent).between_turns);
    assert!(!work(&b, &id).unwrap().idle);
    // The list changes with no line the banner hears of; the turn's later messages start nothing, so it isn't shown
    // again until the turn ends.
    let mut all = b.work.tasks(&agent.id);
    all.push(task(
        Some("b2".into()),
        Some("local_bash".into()),
        Some("server b2".into()),
        Some(AT.into()),
        None,
        None,
    ));
    b.work.set_tasks(&agent.id, &all);
    b.output(&agent, &[said("Starting it again.")]).await;
    assert_eq!(
        work(&b, &id)
            .unwrap()
            .tasks
            .iter()
            .map(|t| t.id.clone().unwrap())
            .collect::<Vec<_>>(),
        vec!["b1"]
    );
    b.output(&agent, &[result()]).await;
    let w = work(&b, &id).unwrap();
    assert_eq!(
        (
            w.idle,
            w.tasks
                .iter()
                .map(|t| t.id.clone().unwrap())
                .collect::<Vec<_>>()
        ),
        (true, vec!["b1".to_owned(), "b2".to_owned()])
    );
}

#[tokio::test]
async fn a_subagent_in_the_background_or_a_shell_the_agent_waits_on_keeps_the_task_working() {
    let b = Board::with(false, true);
    let (id, agent) = b.running();
    let mut with_agent = shells(&["b1"]);
    with_agent["tasks"].as_array_mut().unwrap().insert(
        0,
        json!({"task_id": "a1", "task_type": "local_agent", "description": "Explore"}),
    );
    b.output(&agent, &[with_agent, result()]).await;
    let w = work(&b, &id).unwrap();
    assert_eq!(
        (w.idle, w.tasks.iter().map(|t| t.kind).collect::<Vec<_>>()),
        (
            false,
            vec![BackgroundItemKind::Subagent, BackgroundItemKind::Shell]
        )
    );
    let (other, other_agent) = b.running();
    b.output(&other_agent, &[shells(&["b1", "b2"])]).await;
    std::fs::write(other_agent.path.join("background-waited"), r#"["b2"]"#).unwrap();
    b.output(&other_agent, &[result()]).await;
    let w = work(&b, &other).unwrap();
    assert_eq!(
        (w.idle, w.tasks.iter().map(|t| t.waited).collect::<Vec<_>>()),
        (false, vec![false, true])
    );
    // It ended: the dev server left doesn't hold the task.
    b.output(&other_agent, &[shells(&["b1"])]).await;
    assert!(work(&b, &other).unwrap().idle);
}

#[test]
fn files_from_older_builds_keep_their_tasks_of_no_known_type_which_hold_the_task() {
    assert_eq!(
        parse_background(Some("[\"b1\",null]\n"))
            .into_iter()
            .map(|t| t.id)
            .collect::<Vec<_>>(),
        vec![Some("b1".to_owned()), None]
    );
    assert_eq!(parse_background(Some("2")).len(), 2);
    assert_eq!(parse_background(Some("nonsense")), vec![]);
    let long = plain(Some("b"), Some("local_bash"), Some(&"y".repeat(300)));
    assert_eq!(label_of(&long).chars().count(), 160);
}

#[tokio::test]
async fn the_banners_stop_asks_claude_code_to_stop_the_shells_once_none_is_left_the_run_ends() {
    let b = Board::with(false, true);
    let (id, agent) = b.running();
    b.output(&agent, &[shells(&["b1", "b2"]), result()]).await;
    assert_eq!(
        b.runs.stop_background(&id, Some("b2")).await.unwrap(),
        vec!["b2"]
    );
    let sent = stop_tasks(&agent);
    assert_eq!(
        sent.iter()
            .map(|l| l["request"].clone())
            .collect::<Vec<_>>(),
        vec![json!({"subtype": "stop_task", "task_id": "b2"})]
    );
    let rid = sent[0]["request_id"].as_str().unwrap().to_owned();
    // Claude Code stops it and says so; the other goes on, and so does the run.
    b.output(
        &agent,
        &[
            shells(&["b1"]),
            json!({"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}),
        ],
    )
    .await;
    assert!(!agent.input_closed());
    assert_eq!(b.row(&agent).stop, StopState::None);
    // All of them: they get no turn (Claude Code takes none on a task it was told to stop), so the run ends at once.
    b.runs.stop_background(&id, None).await.unwrap();
    b.output(&agent, &[shells(&[])]).await;
    assert!(agent.input_closed());
    assert_eq!(b.row(&agent).stop, StopState::None);
    let refused = b.runs.stop_background(&id, None).await.unwrap_err();
    assert!(
        format!("{:?}", refused.to_rpc()).contains("the agent has no background shells going"),
        "{refused:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_claude_code_that_refuses_to_stop_a_shell_or_doesnt_within_10_s_gets_the_runs_stop() {
    let b = Board::with(false, true);
    let (refused, agent) = b.running();
    b.output(&agent, &[shells(&["b1"]), result()]).await;
    b.runs.stop_background(&refused, None).await.unwrap();
    let rid = stop_tasks(&agent)[0]["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    b.output(
        &agent,
        &[json!({"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": "stop_task is not supported"}})],
    )
    .await;
    // Between turns kept going only by its shells: killed rather than interrupted.
    assert_eq!(b.row(&agent).stop, StopState::Requested);
    assert!(agent.input_closed());

    let (silent, silent_agent) = b.running();
    b.output(&silent_agent, &[shells(&["b1"]), result()]).await;
    b.runs.stop_background(&silent, None).await.unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    b.input.settled(&silent_agent.id, Timer::Shells).await;
    assert_eq!(b.row(&silent_agent).stop, StopState::Requested);
}

#[tokio::test]
async fn what_a_runs_end_stopped_is_noted_once_in_the_next_prompt_after_a_command() {
    let b = Board::with(false, true);
    let (id, agent) = b.running();
    b.output(
        &agent,
        &[
            bash("tu1", "astro   dev\n--port 4331"),
            json!({"type": "system", "subtype": "background_tasks_changed",
                "tasks": [{"task_id": "b1", "task_type": "local_bash", "description": "Start the dev server"}]}),
            started("b1", "tu1", None),
            result(),
        ],
    )
    .await;
    // The user stops the run, whose stop kills it.
    b.runs.stop(&id).await.unwrap();
    b.ended(&agent, KILLED).await;
    assert_eq!(work(&b, &id), None);
    let lost = b.work.take_lost(&id);
    assert_eq!(
        lost.iter()
            .map(|l| (l.kind.clone(), l.label.clone(), l.running))
            .collect::<Vec<_>>(),
        vec![(
            "shell".into(),
            "astro dev --port 4331 (Start the dev server)".into(),
            None
        )]
    );
    let prompts = Prompts::new(b.db.clone(), b.tmp.path(), b.tmp.path(), None);
    let command = prompts
        .start(&id, "/code-review high", lost.clone())
        .unwrap();
    assert!(
        command.starts_with("/code-review high\n\nNote: this background work of yours was stopped"),
        "{command}"
    );
    assert!(command.contains("- shell: astro dev --port 4331 (Start the dev server)"));
    assert!(
        prompts
            .start(&id, "is it up?", lost)
            .unwrap()
            .starts_with("Note: this background work")
    );
    // Once.
    assert!(b.work.take_lost(&id).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_shell_that_ended_during_a_turn_whose_outcome_the_agent_wasnt_given_gets_follow_up_grace()
{
    let b = Board::with(false, true);
    let (_, agent) = b.running();
    b.output(&agent, &[shells(&["b1"]), shells(&[]), result()])
        .await;
    assert!(!agent.input_closed());
    tokio::time::sleep(Duration::from_secs(15)).await;
    b.input.settled(&agent.id, Timer::Grace).await;
    assert!(agent.input_closed());

    let (_, told) = b.running();
    b.output(
        &told,
        &[
            shells(&["b2"]),
            shells(&[]),
            json!({"type": "user", "isReplay": true, "uuid": "n1", "origin": {"kind": "task-notification"},
                "message": {"role": "user", "content": "<task-notification><task-id>b2</task-id></task-notification>"}}),
            result(),
        ],
    )
    .await;
    assert!(told.input_closed());
}

#[test]
fn only_bash_shells_that_arent_tests_builds_or_waits_can_be_left_running() {
    for c in [
        "astro dev --port 4331",
        "cd /home/me/worktrees/22-dex/frontend && npx astro dev --port 4331 > $TMPDIR/astro.log 2>&1",
        "npx vite",
        "pnpm preview",
        "rm -rf .preview && pnpm preview",
        "npm run dev -- --port 5199 --strictPort",
        "pnpm dev > /tmp/dev.log 2>&1",
        "pnpm dev:web",
        "PORT=4000 npm start",
        "pnpm run start",
        "python3 -m http.server 0 --bind 127.0.0.1",
        "bundle exec rails server",
        "pnpm run storybook",
        "exec npx expo start --web --port 8091 > .expo/web.log 2>&1",
        "export GNUPGHOME=/tmp/g KIWIPASS_TOKEN=t\nexec target/release/kiwipass-server --bind 127.0.0.1:7979 --web-dir web/dist > target/tmp/server.log 2>&1",
        "CI=1 exec npx expo start --web --port 8091 > $TMPDIR/expo.log 2>&1",
        "nohup ./bin/api-server --port 0",
        "npx http-server -p 8080",
        "./node_modules/.bin/react-native start",
        "next start -p 3001",
    ] {
        assert!(may_outlive_turn(Some(c), None), "{c}");
    }
    // HE-106: commands that say neither may be left too, as a server once they listen on a port.
    for c in [
        Some("node apps/server/dist/main.js"),
        Some("tail -f /var/log/dev.log"),
        Some("tail -f logs/api-server"),
        Some("astro dev --config test.config.mjs"),
        Some("scripts/test-server.sh --seed"),
        Some("npx serve ./build"),
        Some("npx http-server ./test-fixtures"),
        Some("python3 -m http.server 8000 -d ./build"),
        Some("python3 -m http.server --directory ./build 8000"),
        Some("pnpm -C /home/me/worktrees/120-fix-flaky-tests dev"),
        Some("pnpm -C packages/test-app dev"),
        Some("vite --config ./vite.test.config.ts"),
        Some("vite --root /x/worktrees/12-fix-build"),
        Some("astro dev --config ./test.config.mjs"),
        Some("pnpm --filter web-test dev"),
        Some("pnpm --filter test-app dev"),
        Some("pnpm --filter ci-dashboard dev"),
        Some("pnpm --filter ./apps/web-e2e dev"),
        Some("pnpm dev 2>&1 | tee $TMPDIR/dev-build.log"),
        None,
    ] {
        assert!(may_outlive_turn(c, None), "{c:?}");
    }
    for c in [
        "timeout 1200 pnpm test > $TMPDIR/test.log 2>&1",
        "cd apps/server && timeout 900 pnpm test > $TMPDIR/test.log 2>&1",
        "cd apps/server && pnpm test > $TMPDIR/test.log 2>&1",
        "pnpm test:ui 2>/dev/null | tail -40",
        "cd server && cargo test > /tmp/x.log 2>&1",
        "cargo test --features dev-tools",
        "pnpm --filter server build",
        "make test-rust; make test-go",
        "vite build",
        "pytest -x tests/",
        "until grep -q \"test exit\" $TMPDIR/test.log 2>/dev/null; do sleep 5; done",
        "for i in 1 2 3; do pnpm exec vp test --project browser 2>/dev/null; done",
        "cd /home/me/worktrees/405-background-work-and-dev-servers && pnpm install",
        "node scripts/build.mjs",
        "node scripts/ui-check.mjs --env $TMPDIR/server-env",
        "./run-tests.sh",
        "tsx src/foo.test.ts",
        ". $TMPDIR/ia330-env; scripts/ia-api start TES-1 >/dev/null; scripts/ia-api wait-idle TES-1 --timeout 400 --approve",
        "cd /var/tmp/mobile/server-ts && (npm ci > $TMPDIR/ci-server.log 2>&1; echo server $?)",
        "cargo build --release -p kiwipass-server",
        "nohup timeout 900 pnpm test",
        "cd mobile/android && ./gradlew assembleDebug --no-daemon -q > build-log.txt 2>&1",
    ] {
        assert!(!may_outlive_turn(Some(c), None), "{c}");
    }
    assert!(detachable(&[shell("b1", "pnpm dev")], &[]));
    assert!(!detachable(&[], &[]));
    // One it waits on, a test run beside it, a Monitor, a subagent, one of unknown type.
    assert!(!detachable(&[shell("b1", "pnpm dev")], &["b1".into()]));
    assert!(!detachable(
        &[shell("b1", "pnpm dev"), shell("b2", "pnpm test")],
        &[]
    ));
    assert!(!detachable(
        &[
            shell("b1", "pnpm dev"),
            shell_by("m1", "tail -f server.log", "Monitor")
        ],
        &[]
    ));
    assert!(!detachable(
        &[
            shell("b1", "pnpm dev"),
            plain(Some("a1"), Some("local_agent"), Some("Explore"))
        ],
        &[]
    ));
    assert!(!detachable(
        &[task(
            Some("b1".into()),
            None,
            Some("pnpm dev".into()),
            None,
            Some("pnpm dev".into()),
            Some("Bash".into())
        )],
        &[]
    ));
    // HE-106: ODS-92's preview server, fed its script on stdin, held its task in In progress.
    let described = |command: &str, description: &str| {
        let mut t = shell("b1", command);
        t.description = Some(description.into());
        t
    };
    let email_dev = "node --input-type=module < $TMPDIR/email-dev.mjs > $TMPDIR/email-dev.log 2>&1";
    assert!(detachable(
        &[described(
            email_dev,
            "Restart the email template preview server"
        )],
        &[]
    ));
    assert!(may_outlive_turn(
        Some(email_dev),
        Some("Run the email script")
    ));
    assert!(!may_outlive_turn(
        Some(email_dev),
        Some("Run the e2e tests")
    ));
    assert!(!may_outlive_turn(
        Some(email_dev),
        Some("Wait for the deploy to finish")
    ));
    assert!(!detachable(
        &[described(
            "node scripts/probe.mjs",
            "Check the subscription emails arrive"
        )],
        &[]
    ));
    assert!(!may_outlive_turn(
        Some("pnpm test"),
        Some("Start the dev server")
    ));
    assert!(may_outlive_turn(Some("pnpm dev"), Some("Run the tests")));
}

/// A turn that ends with only a dev server listening ends its run, leaving the server running; the task moves on
/// (HA-409). The agent is a shell in a process group of its own, as ia-shim starts it, whose server runs in a session
/// of its own, as Claude Code's Bash tool starts it.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_turn_that_ends_with_only_a_dev_server_listening_ends_its_run_leaving_the_server() {
    let b = Board::with(false, true);
    // In In progress, of a task that goes to review when its run ends.
    let id = b.task_with(None, "in_progress", true, Some("s1"), None);
    let agent = b.agent(&id, huntaway_runs::RunKind::Prompt, true);
    let fake = common::fake_claude();
    let script = format!(
        "setsid {} __fake_dev_server & echo $! > {}/server.pid; echo ready; exec sleep 1000",
        fake.display(),
        agent.path.display()
    );
    let (pid, reaped) = common::agent_process(&script).await;
    std::fs::write(agent.path.join("pid"), pid.to_string()).unwrap();
    let server: i32 = std::fs::read_to_string(agent.path.join("server.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // The server listens (a real process: waited for up to a minute, as the machine may be loaded).
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !huntaway_runs::dev_servers::shells_listen(pid) {
        assert!(
            std::time::Instant::now() < deadline,
            "the server never listened"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    b.output(
        &agent,
        &[
            bash("tu1", "pnpm dev"),
            shells(&["b1"]),
            started("b1", "tu1", None),
            result(),
        ],
    )
    .await;
    assert!(!agent.input_closed());
    // Once Claude Code has had time to write its session out, the agent is killed outright; the server stays.
    b.input.settled(&agent.id, Timer::Detach).await;
    reaped.await.unwrap();
    // SAFETY: signal 0 only asks whether it is there.
    let alive = unsafe { libc::kill(server, 0) } == 0;
    unsafe { libc::kill(server, libc::SIGKILL) };
    assert!(alive, "the dev server was left running");
    assert_eq!(
        b.work
            .detached(&agent.id)
            .into_iter()
            .map(|t| t.id)
            .collect::<Vec<_>>(),
        vec![Some("b1".to_owned())]
    );
    // Its shim sees it killed; the run ends as a turn's end does, not failed.
    b.ended(
        &agent,
        RunExitStatus {
            code: None,
            signal: Some(9),
            error: None,
        },
    )
    .await;
    let after = b.task(&id);
    assert_eq!(
        (after.status, after.attention_reason, after.background_work),
        (Status::InReview, None, None)
    );
    // The next prompt says what was left running, not that it stopped.
    let lost = b.work.take_lost(&id);
    assert_eq!(
        lost.iter()
            .map(|l| (l.kind.clone(), l.label.clone(), l.running))
            .collect::<Vec<_>>(),
        vec![("shell".into(), "pnpm dev (server b1)".into(), Some(true))]
    );
    let prompts = Prompts::new(b.db.clone(), b.tmp.path(), b.tmp.path(), None);
    let prompt = prompts.start(&id, "is it up?", lost).unwrap();
    assert!(
        prompt.starts_with(
            "Note: this background work of yours was left running when your last run ended"
        ),
        "{prompt}"
    );
    assert!(!prompt.contains("was stopped"));
}

#[tokio::test]
async fn a_test_run_left_going_or_a_stopped_turn_keeps_the_run_as_before() {
    let b = Board::with(false, true);
    let (_, agent) = b.running();
    b.output(
        &agent,
        &[
            bash("tu1", "pnpm test > $TMPDIR/t.log 2>&1"),
            shells(&["b1"]),
            started("b1", "tu1", None),
            result(),
        ],
    )
    .await;
    // Nothing looks: the agent hears when it ends.
    b.input.settled(&agent.id, Timer::Detach).await;
    assert!(!agent.input_closed());
    assert!(b.work.detached(&agent.id).is_empty());
    let _ = background::NOTE_ITEMS;
}

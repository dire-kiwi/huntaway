//! `Runs`, `RunInput`, a Claude run's output and `RunEnds` on the whole board's services, with a scripted agent (a
//! run's row and folder, no process) whose output is handed to the line handler as the follower would hand it: the
//! cases of apps/server/src/runs/Runs.test.ts and RunEnds.test.ts that the Rust host has the areas for. Left out, with
//! their areas: usage limits' waits (`waitForReset`, R3.6), `/output-style`'s listing (R7.2), background work (R3.7),
//! the context meter and idle compaction (R3.6), the merge lane (R5.5).

mod common;

use std::sync::Arc;
use std::sync::atomic::AtomicU16;

use common::{AT, BOOT};
use huntaway_agents::prompts::Prompts;
use huntaway_board::Areas;
use huntaway_platform::changes::{Change, RunExitStatus};
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{NewTask, NewTaskStart, Status, Task};
use huntaway_protocol::thread::Item;
use huntaway_runs::claude::ClaudeOutput;
use huntaway_runs::dir::RunDir;
use huntaway_runs::ends::{RunEnds, RunExited};
use huntaway_runs::follower::RunFollower;
use huntaway_runs::hooks::{NoBackground, TurnHooks};
use huntaway_runs::input::{RunInput, STEER_GRACE, STOP_GRACE, Timer};
use huntaway_runs::launch::{LaunchConfig, LaunchFacts, NoRules};
use huntaway_runs::output::RunOutput;
use huntaway_runs::queue::Outgoing;
use huntaway_runs::recovery::Recovery;
use huntaway_runs::repo::RunRepo;
use huntaway_runs::requests::AgentRequests;
use huntaway_runs::run_hooks::RunHooks;
use huntaway_runs::service::{RefusedReason, Runs, RunsError, RunsParts};
use huntaway_runs::shim::{Shim, ShimConfig};
use huntaway_runs::{NewRun, Run, RunColumns, RunKind, RunPhase, StopState};
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::task::MessageSource;
use huntaway_threads::NoTaskEvents;
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::Threads;
use serde_json::{Value, json};

const OK: RunExitStatus = RunExitStatus {
    code: Some(0),
    signal: None,
    error: None,
};

fn exit(code: i32) -> RunExitStatus {
    RunExitStatus {
        code: Some(code),
        signal: None,
        error: None,
    }
}

/// The board's services with the runs area, on a database in memory and a temp data folder; no reactor takes
/// `Changes`, so a test calls `RunEnds` itself, as the reactor would. No ia-shim: a launch writes its folder, then gives
/// up.
struct Board {
    tmp: tempfile::TempDir,
    db: Arc<Db>,
    areas: Arc<Areas>,
    threads: Arc<Threads>,
    dir: Arc<RunDir>,
    repo: Arc<RunRepo>,
    input: Arc<RunInput>,
    output: Arc<ClaudeOutput>,
    runs: Arc<Runs>,
    ends: RunEnds,
    tasks: std::sync::atomic::AtomicUsize,
}

impl Board {
    fn new(no_agents: bool) -> Board {
        let tmp = tempfile::tempdir().unwrap();
        let db = Arc::new(Db::memory(Arc::new(Events::new())));
        let areas = Arc::new(Areas::new(
            db.clone(),
            DataDir::at(tmp.path()),
            tmp.path().to_path_buf(),
            no_agents,
        ));
        let threads = Arc::new(Threads::new(db.clone(), BOOT, Arc::new(NoTaskEvents)));
        let dir = Arc::new(RunDir::with_boot(
            tmp.path().join("runs"),
            Some(BOOT.into()),
            "0.1.0",
        ));
        let repo = Arc::new(RunRepo::new(db.clone()));
        let shim = Arc::new(Shim::new(
            dir.clone(),
            ShimConfig {
                shim_bin: Some("/nonexistent/ia-shim".into()),
                exe: None,
                home: tmp.path().to_path_buf(),
                agent_env: vec![],
                target_dir: None,
            },
        ));
        let prompts = Arc::new(Prompts::new(db.clone(), tmp.path(), tmp.path(), None));
        let background = Arc::new(NoBackground);
        let changes = areas.changes.clone();
        let input = RunInput::new(
            db.clone(),
            dir.clone(),
            shim.clone(),
            threads.clone(),
            prompts.clone(),
            background.clone(),
            changes.clone(),
        );
        let requests = Arc::new(AgentRequests::new(dir.clone()));
        let turn_hooks = Arc::new(TurnHooks::default());
        let output = Arc::new(ClaudeOutput::new(
            db.clone(),
            dir.clone(),
            threads.clone(),
            Arc::new(NoTaskEvents),
            Arc::new(RunHooks {
                input: input.clone(),
                requests: requests.clone(),
                turn_hooks: turn_hooks.clone(),
                checkpoints: None,
            }),
        ));
        let follower = Arc::new(RunFollower::new(
            dir.clone(),
            repo.clone(),
            shim.clone(),
            changes.clone(),
            output.clone(),
        ));
        let recovery = Arc::new(Recovery::new(
            dir.clone(),
            repo.clone(),
            shim.clone(),
            follower.clone(),
            changes,
        ));
        let facts = Arc::new(LaunchFacts::new(
            db.clone(),
            dir.clone(),
            threads.clone(),
            prompts,
            requests.clone(),
            background.clone(),
            None,
            None,
            Arc::new(NoRules),
            LaunchConfig {
                claude_bin: "claude".into(),
                codex_bin: "codex".into(),
                exe: None,
                home: tmp.path().to_path_buf(),
                data_root: tmp.path().to_path_buf(),
                tmp_dir: tmp.path().to_path_buf(),
                task_tmp_root: Some(tmp.path().join("task-tmp")),
                port: Arc::new(AtomicU16::new(1)),
                token: "token".into(),
                host_name: "host".into(),
            },
        ));
        let runs = Runs::new(RunsParts {
            areas: areas.clone(),
            repo: repo.clone(),
            dir: dir.clone(),
            shim,
            input: input.clone(),
            follower,
            threads: threads.clone(),
            facts,
            requests: requests.clone(),
            background: background.clone(),
            recovery,
        });
        let ends = RunEnds {
            areas: areas.clone(),
            runs: runs.clone(),
            threads: threads.clone(),
            readers: Arc::new(ThreadReaders::new(db.clone())),
            requests,
            background,
            turn_hooks,
            checkpoints: None,
            task_base: None,
            reviews: false,
        };
        Board {
            tmp,
            db,
            areas,
            threads,
            dir,
            repo,
            input,
            output,
            runs,
            ends,
            tasks: Default::default(),
        }
    }

    fn sql(&self, statement: &str) {
        self.db
            .tx(|tx| tx.execute_batch(statement))
            .unwrap_or_else(|e| panic!("{statement}: {e}"));
    }

    /// A project of profile "p", archived or not.
    fn project(&self, archived: bool) -> String {
        self.sql(&format!(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', '{AT}');
             INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at, archived_at)
               VALUES ('pr', 'p', 'Old', 'OLD', '/tmp/x', '/tmp/x/s', '/tmp/x/w', '{AT}', {});",
            if archived { format!("'{AT}'") } else { "NULL".into() }
        ));
        "pr".into()
    }

    /// A task of profile "p", in a project or none, with its columns as given.
    fn task_with(
        &self,
        project: Option<&str>,
        status: &str,
        running: bool,
        session: Option<&str>,
        task_type: Option<&str>,
    ) -> String {
        let n = self
            .tasks
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let id = format!("t-{n}");
        let q = |s: Option<&str>| s.map(|s| format!("'{s}'")).unwrap_or_else(|| "NULL".into());
        self.sql(&format!(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', '{AT}');
             INSERT INTO tasks (id, profile_id, project_id, number, title, status, running, steerable, session_id, task_type,
               last_activity_at, created_at, updated_at)
             VALUES ('{id}', 'p', {}, {}, 'A task', '{status}', {}, {}, {}, {}, '{AT}', '{AT}', '{AT}');",
            q(project),
            n + 1,
            i64::from(running),
            i64::from(running),
            q(session),
            q(task_type),
        ));
        id
    }

    fn new_task(&self, status: &str) -> String {
        self.task_with(None, status, false, None, None)
    }

    /// A run as if ia-shim had started it: a `running` row, its folder with an empty `out.jsonl` and (with `input`)
    /// `input.jsonl`, no process.
    fn agent(&self, task: &str, kind: RunKind, input: bool) -> Agent {
        let run = self
            .repo
            .insert(&NewRun {
                id: uuid::Uuid::new_v4().to_string(),
                task_id: task.into(),
                kind,
                hops: 0,
                created_at: AT.into(),
            })
            .unwrap();
        self.repo.set_phase(&run.id, RunPhase::Running).unwrap();
        let folder = self.dir.folder(&run.id);
        folder.make().unwrap();
        self.dir.write_header(&run.id).unwrap();
        folder.write_prompt("").unwrap();
        std::fs::write(folder.file("out.jsonl"), "").unwrap();
        if input {
            folder.create_input().unwrap();
        }
        Agent {
            id: run.id.clone(),
            task: task.into(),
            path: folder.path.clone(),
        }
    }

    /// A task (in no project, running, session `s1`) with its agent's run going.
    fn running(&self) -> (String, Agent) {
        self.running_with(true)
    }

    fn running_with(&self, input: bool) -> (String, Agent) {
        let task = self.task_with(None, "in_progress", true, Some("s1"), None);
        let agent = self.agent(&task, RunKind::Prompt, input);
        (task, agent)
    }

    fn row(&self, a: &Agent) -> Run {
        self.repo.get(&a.id).unwrap().unwrap()
    }

    /// The agent writes these lines, and the handler applies them as the follower would.
    async fn output(&self, a: &Agent, lines: &[Value]) {
        for line in lines {
            let text = line.to_string();
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(a.path.join("out.jsonl"))
                .unwrap();
            writeln!(f, "{text}").unwrap();
            let end = std::fs::metadata(a.path.join("out.jsonl")).unwrap().len();
            let row = self.row(a);
            self.output.handle(&row, &text, end).await.unwrap();
        }
    }

    async fn send(&self, task: &str, text: &str) -> Result<Task, RunsError> {
        self.runs.send(task, Outgoing::user(text)).await
    }

    fn task(&self, id: &str) -> Task {
        self.db
            .read(|c| huntaway_board::tasks::repo::get(c, id))
            .unwrap()
            .unwrap()
    }

    fn items(&self, task: &str) -> Vec<Item> {
        self.threads
            .stored(task)
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.item)
            .collect()
    }

    fn user_messages(&self, task: &str) -> Vec<(String, bool)> {
        self.items(task)
            .into_iter()
            .filter_map(|i| match i {
                Item::UserMessage(m) => Some((m.text, m.steered == Some(true))),
                _ => None,
            })
            .collect()
    }

    fn notices(&self, task: &str) -> Vec<String> {
        self.items(task)
            .into_iter()
            .filter_map(|i| match i {
                Item::Notice(n) => Some(n.text),
                _ => None,
            })
            .collect()
    }

    fn results(&self, task: &str) -> Vec<Item> {
        self.items(task)
            .into_iter()
            .filter(|i| matches!(i, Item::TurnResult(_)))
            .collect()
    }

    /// The agent's run ended (its exit, as the follower tells it), as the reactor hands it on.
    async fn ended(&self, a: &Agent, exit: RunExitStatus) {
        self.ends
            .ended(&RunExited {
                run: a.id.clone(),
                task: a.task.clone(),
                exit,
                error_tail: String::new(),
            })
            .await;
    }

    fn column(&self, id: &str) -> (bool, Status, Option<String>) {
        let t = self.task(id);
        (t.running, t.status, t.attention_reason)
    }

    fn latest(&self, task: &str) -> Run {
        self.repo.latest(task, None).unwrap().unwrap()
    }
}

struct Agent {
    id: String,
    task: String,
    path: std::path::PathBuf,
}

impl Agent {
    /// What the server has sent it after its prompt, one value per line.
    fn input(&self) -> Vec<Value> {
        std::fs::read_to_string(self.path.join("input.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// The messages written to its input (not the board's control requests).
    fn user_lines(&self) -> Vec<Value> {
        self.input()
            .into_iter()
            .filter(|l| l["type"] == "user")
            .collect()
    }

    fn input_closed(&self) -> bool {
        self.path.join("input.closed").exists()
    }
}

fn replay(id: &str, text: &str) -> Value {
    json!({"type": "user", "isReplay": true, "uuid": id, "message": {"role": "user", "content": text}})
}

fn result(subtype: &str, cost: f64) -> Value {
    json!({"type": "result", "subtype": subtype, "is_error": subtype != "success", "total_cost_usd": cost, "num_turns": 1, "session_id": "s1"})
}

fn refused(r: Result<Task, RunsError>) -> RefusedReason {
    match r {
        Err(RunsError::Refused(r)) => r.reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The one element of a list.
fn only<T: Clone + std::fmt::Debug>(list: &[T]) -> T {
    assert_eq!(list.len(), 1, "{list:?}");
    list[0].clone()
}

// ---- Runs.send ----

#[tokio::test]
async fn steers_a_message_into_the_running_turn_it_enters_the_thread_when_the_agent_takes_it_in() {
    let b = Board::new(false);
    let (id, agent) = b.running();
    let t = b.send(&id, "  also do this  ").await.unwrap();
    assert_eq!(t.queued_message, None);
    let steer = only(&t.steering);
    assert!(steer.written);
    assert_eq!(
        agent.input(),
        vec![
            json!({"type": "user", "uuid": steer.id, "message": {"role": "user", "content": "also do this"}})
        ]
    );
    // Nothing in the thread until the agent takes it in.
    assert!(b.user_messages(&id).is_empty());
    b.output(
        &agent,
        &[
            replay("the prompt's id", "the prompt"),
            replay(&steer.id, "also do this"),
        ],
    )
    .await;
    assert_eq!(b.user_messages(&id), vec![("also do this".into(), true)]);
    assert!(b.task(&id).steering.is_empty());
    assert!(!agent.input_closed());
    // Nothing left waiting, so the turn's end ends the run.
    b.output(&agent, &[result("success", 0.5)]).await;
    assert!(agent.input_closed());
    // A message sent now can't reach this run any more: it waits for the next.
    let t = b.send(&id, "too late").await.unwrap();
    assert_eq!(
        (t.queued_message.as_deref(), t.steering.len()),
        (Some("too late"), 0)
    );
}

#[tokio::test]
async fn a_message_that_misses_the_turn_starts_the_next_each_turns_result_shows_its_own_cost() {
    let b = Board::new(false);
    let (id, agent) = b.running();
    let steer = only(&b.send(&id, "one more thing").await.unwrap().steering);
    // The turn ends before the agent took it in: it starts the next turn instead.
    b.output(&agent, &[result("success", 0.1)]).await;
    assert!(!agent.input_closed());
    b.output(
        &agent,
        &[replay(&steer.id, "one more thing"), result("success", 0.25)],
    )
    .await;
    assert!(agent.input_closed());
    assert_eq!(b.user_messages(&id).len(), 1);
    let costs: Vec<f64> = b
        .results(&id)
        .into_iter()
        .map(|r| match r {
            Item::TurnResult(r) => r
                .metadata
                .and_then(|m| m.get("total_cost_usd").and_then(Value::as_f64))
                .unwrap_or(-1.0),
            _ => -1.0,
        })
        .collect();
    assert_eq!(costs.len(), 2);
    assert!((costs[1] - 0.15).abs() < 1e-9, "{costs:?}");
    assert!((b.task(&id).cost_usd - 0.25).abs() < 1e-9);
}

#[tokio::test(start_paused = true)]
async fn messages_waiting_at_a_turns_end_get_steer_grace_to_start_the_next_turn_then_the_input_is_closed()
 {
    let b = Board::new(false);
    let (id, agent) = b.running();
    b.send(&id, "one more thing").await.unwrap();
    b.output(&agent, &[result("success", 0.1)]).await;
    tokio::time::sleep(std::time::Duration::from_secs(29)).await;
    assert!(!agent.input_closed());
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    b.input.settled(&agent.id, Timer::Steer).await;
    assert!(agent.input_closed());
    assert_eq!(STEER_GRACE, std::time::Duration::from_secs(30));
}

#[tokio::test]
async fn a_message_queued_for_after_the_turn_waits_for_its_end_then_starts_the_next_turn_of_the_same_run()
 {
    let b = Board::new(false);
    let (id, agent) = b.running();
    let t = b
        .runs
        .send(
            &id,
            Outgoing {
                queue: true,
                ..Outgoing::user("and then this")
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (t.queued_message.as_deref(), t.steering.len()),
        (Some("and then this"), 0)
    );
    assert!(agent.input().is_empty());
    // The turn ends: it goes to the agent as a steer, and the input stays open for the turn it starts.
    b.output(&agent, &[result("success", 0.1)]).await;
    let t = b.task(&id);
    let steer = only(&t.steering);
    assert_eq!((t.queued_message, steer.written), (None, true));
    assert_eq!(
        agent.user_lines(),
        vec![
            json!({"type": "user", "uuid": steer.id, "message": {"role": "user", "content": "and then this"}})
        ]
    );
    assert!(!agent.input_closed());
    b.output(
        &agent,
        &[replay(&steer.id, "and then this"), result("success", 0.2)],
    )
    .await;
    assert_eq!(b.user_messages(&id), vec![("and then this".into(), true)]);
    assert!(agent.input_closed());
}

#[tokio::test]
async fn what_is_queued_stays_for_the_next_run_when_the_turn_failed_a_compact_keeps_what_follows_it()
 {
    let b = Board::new(false);
    let (id, agent) = b.running();
    let queued = |text: &str| Outgoing {
        queue: true,
        ..Outgoing::user(text)
    };
    b.runs.send(&id, queued("and then this")).await.unwrap();
    b.output(&agent, &[result("error_during_execution", 0.1)])
        .await;
    let t = b.task(&id);
    assert_eq!(
        (t.queued_message.as_deref(), t.steering.len()),
        (Some("and then this"), 0)
    );
    assert!(agent.input_closed());
    // The messages ahead of a `/compact` start the next turn; it, and what follows it, wait for the run's end.
    let (second, agent) = b.running();
    b.runs.send(&second, queued("first")).await.unwrap();
    b.send(&second, "/compact").await.unwrap();
    b.runs.send(&second, queued("then")).await.unwrap();
    b.output(&agent, &[result("success", 0.1)]).await;
    let u = b.task(&second);
    let texts: Vec<&str> = u.steering.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(
        (u.queued_message.as_deref(), texts),
        (Some("/compact\n\nthen"), vec!["first"])
    );
    assert_eq!(
        agent.user_lines(),
        vec![
            json!({"type": "user", "uuid": u.steering[0].id, "message": {"role": "user", "content": "first"}})
        ]
    );
}

#[tokio::test]
async fn queues_for_runs_that_cant_take_messages_an_older_builds_and_compact() {
    let b = Board::new(false);
    let (id, _) = b.running_with(false);
    let t = b.send(&id, "later").await.unwrap();
    assert_eq!(
        (t.queued_message.as_deref(), t.steering.len()),
        (Some("later"), 0)
    );
    let (id, agent) = b.running();
    let t = b.send(&id, "/compact").await.unwrap();
    assert_eq!(
        (t.queued_message.as_deref(), t.steering.len()),
        (Some("/compact"), 0)
    );
    assert!(agent.input().is_empty());
}

#[tokio::test]
async fn messages_sent_while_a_run_is_prepared_go_once_its_agent_starts() {
    let b = Board::new(false);
    let (id, agent) = b.running_with(false);
    b.repo.set_phase(&agent.id, RunPhase::Preparing).unwrap();
    let t = b.send(&id, "early").await.unwrap();
    assert!(!t.steering[0].written);
    // Once the shim is up.
    b.dir.folder(&agent.id).create_input().unwrap();
    assert!(b.input.write_steers(&id));
    let t = b.task(&id);
    assert!(t.steering[0].written);
    assert_eq!(
        agent.input(),
        vec![
            json!({"type": "user", "uuid": t.steering[0].id, "message": {"role": "user", "content": "early"}})
        ]
    );
}

#[tokio::test]
async fn plan_gives_the_task_the_plan_label_and_waits_for_a_run_that_can_write_the_plan() {
    use huntaway_protocol::contracts::DocumentLabel;
    let b = Board::new(false);
    let (id, agent) = b.running();
    let t = b.send(&id, "/plan  the cache ").await.unwrap();
    assert_eq!(t.labels, vec![DocumentLabel::Plan]);
    assert_eq!(
        (t.queued_message.as_deref(), t.steering.len()),
        (Some("/plan  the cache"), 0)
    );
    assert!(agent.input().is_empty());
    // An ordinary message still goes to it; and a command that only starts the same way isn't it.
    assert_eq!(b.send(&id, "and this").await.unwrap().steering.len(), 1);
    let (other, agent) = b.running();
    b.send(&other, "/planner go").await.unwrap();
    let messages: Vec<Value> = agent
        .input()
        .into_iter()
        .map(|l| l["message"].clone())
        .collect();
    assert_eq!(
        messages,
        vec![json!({"role": "user", "content": "/planner go"})]
    );
    assert!(b.task(&other).labels.is_empty());
}

#[tokio::test]
async fn another_agents_message_leaves_the_question_to_the_user_and_finish_work_the_users_answers_it()
 {
    let b = Board::new(false);
    let (id, agent) = b.running();
    b.repo
        .update(
            &agent.id,
            &RunColumns {
                attention: Some(Some("Which one?".into())),
                finished: Some(true),
                ..RunColumns::default()
            },
        )
        .unwrap();
    let from_agent = only(
        &b.runs
            .send(
                &id,
                Outgoing::new("from another task", MessageSource::Agent),
            )
            .await
            .unwrap()
            .steering,
    );
    assert!(from_agent.from_agent);
    b.output(&agent, &[replay(&from_agent.id, "from another task")])
        .await;
    let row = b.row(&agent);
    assert_eq!(
        (row.attention.as_deref(), row.finished),
        (Some("Which one?"), true)
    );
    let mine = only(&b.send(&id, "the second").await.unwrap().steering);
    b.output(&agent, &[replay(&mine.id, "the second")]).await;
    let row = b.row(&agent);
    assert_eq!((row.attention, row.finished), (None, false));
}

#[tokio::test]
async fn an_archived_projects_agents_dont_start_and_its_messages_arent_queued() {
    let b = Board::new(false);
    let pr = b.project(true);
    let id = b.task_with(Some(&pr), "todo", false, None, None);
    match b.send(&id, "Go").await {
        Err(RunsError::Refused(r)) => {
            assert_eq!(r.reason, RefusedReason::Archived);
            assert!(r.detail.contains("is archived"));
        }
        other => panic!("{other:?}"),
    }
    let t = b.task(&id);
    assert_eq!(
        (t.status, t.waiting, t.queued_message, t.running),
        (Status::Todo, false, None, false)
    );
}

#[tokio::test]
async fn a_task_created_to_start_starts_at_once() {
    let b = Board::new(false);
    let id = b.new_task("todo");
    let input: NewTask =
        serde_json::from_value(json!({"title": "Go", "start": "now please"})).unwrap();
    assert!(matches!(input.start, Some(NewTaskStart::String(_))));
    let t = b.runs.created(b.task(&id), &input).await.unwrap();
    assert!(t.running);
    assert_eq!(b.user_messages(&id), vec![("now please".into(), false)]);
    let quiet = b.new_task("todo");
    let input: NewTask = serde_json::from_value(json!({"title": "Later"})).unwrap();
    assert!(
        !b.runs
            .created(b.task(&quiet), &input)
            .await
            .unwrap()
            .running
    );
}

#[tokio::test]
async fn a_message_to_a_task_whose_dependencies_arent_merged_waits_for_them_queued() {
    let b = Board::new(false);
    let pr = b.project(false);
    let dependency = b.task_with(Some(&pr), "todo", false, None, None);
    let id = b.task_with(Some(&pr), "todo", false, None, None);
    b.sql(&format!(
        "UPDATE tasks SET depends_on = '[\"{dependency}\"]' WHERE id = '{id}'"
    ));
    let t = b.send(&id, "Do the thing").await.unwrap();
    assert_eq!(
        (t.waiting, t.status, t.queued_message.as_deref(), t.running),
        (true, Status::InProgress, Some("Do the thing"), false)
    );
    assert_eq!(
        b.notices(&id),
        vec!["Queued until OLD-1 is merged".to_string()]
    );
    assert!(!b.runs.is_running(&id));
}

#[tokio::test]
async fn a_queued_message_stays_when_its_run_cant_start_no_agents_or_its_registration_fails() {
    {
        let b = Board::new(true);
        let id = b.new_task("todo");
        b.sql(&format!(
            "INSERT INTO task_queue (task_id, text, source, automation_run_id, hops, created_at) VALUES ('{id}', 'First', 'agent', NULL, 0, '{AT}')"
        ));
        assert_eq!(
            refused(b.send(&id, "Second").await),
            RefusedReason::NoAgents
        );
        assert_eq!(b.task(&id).queued_message.as_deref(), Some("First"));
    }
    let b = Board::new(false);
    let id = b.new_task("todo");
    b.sql(&format!(
        "INSERT INTO task_queue (task_id, text, source, automation_run_id, hops, created_at) VALUES ('{id}', 'queued', 'user', NULL, 0, '{AT}');
         CREATE TRIGGER no_start BEFORE UPDATE OF running ON tasks WHEN NEW.running = 1 BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
    ));
    assert!(b.send(&id, "go").await.is_err());
    assert!(!b.runs.is_running(&id));
    let t = b.task(&id);
    assert_eq!(
        (t.running, t.queued_message.as_deref()),
        (false, Some("queued"))
    );
    assert!(b.user_messages(&id).is_empty());
}

#[tokio::test]
async fn takes_back_what_is_queued_giving_the_task_as_it_was() {
    let b = Board::new(false);
    let (id, _) = b.running_with(false);
    b.send(&id, "later").await.unwrap();
    let was = b.runs.drop_queued(&id).await.unwrap();
    assert_eq!(was.queued_message.as_deref(), Some("later"));
    assert_eq!(b.task(&id).queued_message, None);
}

#[tokio::test]
async fn new_starts_a_new_conversation_refused_while_the_agent_runs() {
    let b = Board::new(false);
    let (id, _) = b.running();
    assert_eq!(
        refused(b.send(&id, "/new").await),
        RefusedReason::AgentRunning
    );
    let idle = b.task_with(None, "in_review", false, Some("s9"), None);
    let t = b.send(&idle, "/new").await.unwrap();
    assert_eq!((t.session_id, t.running), (None, false));
    assert_eq!(
        b.notices(&idle),
        vec!["The next message starts a new conversation with the agent".to_string()]
    );
}

#[tokio::test]
async fn output_style_on_an_idle_task_starts_no_run_and_takes_a_style_as_it_is_named() {
    let b = Board::new(false);
    let id = b.task_with(None, "in_review", false, Some("s1"), None);
    let t = b.send(&id, "/output-style Explanatory").await.unwrap();
    assert_eq!(
        (t.output_style.flatten().as_deref(), t.running),
        (Some("Explanatory"), false)
    );
    assert_eq!(
        b.notices(&id),
        vec!["Output style: Explanatory".to_string()]
    );
}

// ---- starting a run ----

#[tokio::test]
async fn registers_the_run_with_its_message_the_task_running_and_a_launch_that_fails_leaves_no_agent_behind()
 {
    let b = Board::new(false);
    let id = b.new_task("todo");
    let t = b.send(&id, "hello").await.unwrap();
    assert_eq!(
        (t.running, t.steerable, t.status, t.run_started_at.is_some()),
        (true, true, Status::InProgress, true)
    );
    assert_eq!(b.user_messages(&id), vec![("hello".into(), false)]);
    let started = b.latest(&id);
    assert_eq!(started.kind, RunKind::Prompt);
    assert!(started.write_no.is_some());
    // This board has no ia-shim: the launch writes the run's folder, then gives up, and reaps it.
    b.runs.launched(&id).await;
    let folder = b.dir.folder(&started.id);
    let spec = folder.spec().unwrap();
    assert!(spec.args.iter().any(|a| a == "--input-format"));
    assert_eq!(spec.args[spec.args.len() - 2], "--mcp-config");
    // Its temp folder (its TMPDIR) is one it may read and write.
    let tmp = spec
        .args
        .windows(2)
        .filter(|w| w[0] == "--add-dir")
        .map(|w| w[1].clone())
        .next_back()
        .unwrap();
    assert!(tmp.contains("task-tmp"), "{tmp}");
    assert!(folder.input_closed());
    assert!(folder.marker(huntaway_store::datadir::run::Marker::Reap));
    // The first prompt of a task is its header, the start instructions and the message, after the initialize line.
    let prompt = std::fs::read_to_string(folder.file("prompt")).unwrap();
    let mut lines = prompt.lines();
    assert!(lines.next().unwrap().contains(r#""subtype":"initialize""#));
    let first = lines.next().unwrap();
    assert!(first.contains("# S-1: A task"), "{first}");
    assert!(first.contains("hello"));
    // Its end is the reactor's: the launch gave up, so it ended with why.
    let change = b.areas.changes.take().await;
    b.areas.changes.done();
    assert!(matches!(change, Change::TaskChanged { .. }), "{change:?}");
    loop {
        match b.areas.changes.take().await {
            Change::RunExited { exit, .. } => {
                assert!(exit.error.unwrap().contains("ia-shim not found"));
                break;
            }
            _ => b.areas.changes.done(),
        }
    }
}

#[tokio::test]
async fn a_stop_while_the_run_is_prepared_gives_its_launch_up() {
    let b = Board::new(false);
    let id = b.new_task("todo");
    b.send(&id, "hello").await.unwrap();
    assert!(b.runs.stop(&id).await.unwrap());
    b.runs.launched(&id).await;
    let stopped = b.latest(&id);
    assert_eq!(
        (stopped.stop, stopped.phase),
        (StopState::Requested, RunPhase::Preparing)
    );
}

#[tokio::test]
async fn compact_starts_a_compaction_which_doesnt_move_the_card_with_no_conversation_theres_nothing_to_compact()
 {
    let b = Board::new(false);
    let id = b.task_with(None, "in_review", false, Some("s1"), None);
    let t = b.send(&id, "/compact keep the notes").await.unwrap();
    assert_eq!(
        (t.status, t.running, t.steerable),
        (Status::InReview, true, false)
    );
    let started = b.latest(&id);
    assert_eq!(started.kind, RunKind::Compact);
    b.runs.launched(&id).await;
    let spec = b.dir.folder(&started.id).spec().unwrap();
    assert!(!spec.args.iter().any(|a| a == "--input-format"));
    let fresh = b.new_task("todo");
    assert_eq!(
        refused(b.send(&fresh, "/compact").await),
        RefusedReason::NoConversation
    );
}

// ---- Runs.stop ----

#[tokio::test]
async fn stop_interrupts_the_turn_the_turn_it_cuts_short_is_marked_interrupted_and_closes_the_input()
 {
    let b = Board::new(false);
    let (id, agent) = b.running();
    assert!(b.runs.stop(&id).await.unwrap());
    let sent = agent.input();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["type"], "control_request");
    assert!(!agent.input_closed());
    b.output(&agent, &[result("error_during_execution", 0.0)])
        .await;
    assert!(agent.input_closed());
    assert_eq!(b.row(&agent).stop, StopState::Interrupted);
    match b.results(&id).last() {
        Some(Item::TurnResult(r)) => assert_eq!(r.interrupted, Some(true)),
        other => panic!("{other:?}"),
    }
    // No run on a task: nothing to stop.
    assert!(!b.runs.stop(&b.new_task("todo")).await.unwrap());
}

#[tokio::test]
async fn a_message_waiting_when_stopped_starts_the_next_turn_which_is_no_longer_stopped() {
    let b = Board::new(false);
    let (id, agent) = b.running();
    let steer = only(&b.send(&id, "do this instead").await.unwrap().steering);
    b.repo
        .update(
            &agent.id,
            &RunColumns {
                attention: Some(Some("a question".into())),
                ..RunColumns::default()
            },
        )
        .unwrap();
    b.runs.stop(&id).await.unwrap();
    // The agent ends the interrupted turn, then starts the next with the message.
    b.output(&agent, &[result("error_during_execution", 0.0)])
        .await;
    assert!(!agent.input_closed());
    b.output(&agent, &[replay(&steer.id, "do this instead")])
        .await;
    let row = b.row(&agent);
    // That turn goes ahead, so the run isn't stopped any more (and the user answered).
    assert_eq!((row.stop, row.attention), (StopState::None, None));
    b.output(&agent, &[result("success", 0.0)]).await;
    assert!(agent.input_closed());
    assert_eq!(b.row(&agent).result_error, None);
}

#[tokio::test]
async fn a_message_taken_in_before_a_stop_doesnt_undo_it() {
    let b = Board::new(false);
    let (id, agent) = b.running();
    let steer = only(&b.send(&id, "and this").await.unwrap().steering);
    b.runs.stop(&id).await.unwrap();
    // Taken in before the interrupt landed: the stop still ends the turn and the run.
    b.output(
        &agent,
        &[
            replay(&steer.id, "and this"),
            result("error_during_execution", 0.0),
        ],
    )
    .await;
    assert_ne!(b.row(&agent).stop, StopState::None);
    assert!(agent.input_closed());
}

#[tokio::test(start_paused = true)]
async fn an_earlier_stops_grace_doesnt_cut_a_later_one_short_an_agent_that_doesnt_end_its_turn_is_stopped()
 {
    use std::time::Duration;
    let b = Board::new(false);
    let (id, agent) = b.running();
    let steer = only(&b.send(&id, "do this instead").await.unwrap().steering);
    b.runs.stop(&id).await.unwrap();
    // The stop ends the turn, and the waiting message starts the next.
    b.output(
        &agent,
        &[
            result("error_during_execution", 0.0),
            replay(&steer.id, "do this instead"),
        ],
    )
    .await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    // Stopped again: the first stop's time is up before this one's.
    b.runs.stop(&id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(7500)).await;
    assert!(!agent.input_closed());
    // This one's isn't, and its turn hasn't ended.
    tokio::time::sleep(Duration::from_secs(5)).await;
    b.input.settled(&agent.id, Timer::Stop).await;
    assert!(agent.input_closed());
    assert_eq!(STOP_GRACE, Duration::from_secs(10));
}

// ---- a Claude run's output ----

#[tokio::test]
async fn records_the_agents_reply_the_session_and_the_turns_end() {
    let b = Board::new(false);
    let id = b.task_with(None, "in_progress", true, None, None);
    let agent = b.agent(&id, RunKind::Prompt, true);
    b.output(
        &agent,
        &[
            json!({"type": "system", "subtype": "init", "session_id": "s7"}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Done it."}]}}),
            json!({"type": "result", "subtype": "success", "is_error": false, "total_cost_usd": 0.3, "num_turns": 1, "session_id": "s7", "result": "Done it."}),
        ],
    )
    .await;
    let t = b.task(&id);
    assert_eq!(t.session_id.as_deref(), Some("s7"));
    assert!((t.cost_usd - 0.3).abs() < 1e-9);
    let row = b.row(&agent);
    assert_eq!(
        (row.session_id.as_deref(), row.saw_result, row.between_turns),
        (Some("s7"), true, true)
    );
    assert!(agent.input_closed());
}

#[tokio::test]
async fn a_request_nobody_answers_is_refused_at_once_so_the_agent_isnt_left_waiting() {
    let b = Board::new(false);
    let (_, agent) = b.running();
    b.output(
        &agent,
        &[json!({"type": "control_request", "request_id": "r1", "request": {"subtype": "hook_callback"}})],
    )
    .await;
    assert_eq!(
        agent.input(),
        vec![
            json!({"type": "control_response", "response": {"subtype": "error", "request_id": "r1", "error": "the board doesn't handle \"hook_callback\" requests"}})
        ]
    );
    // A permission prompt with no permissions area is answered so too (R4.2's `Permissions` takes them).
    b.output(
        &agent,
        &[json!({"type": "control_request", "request_id": "r2", "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "ls"}}})],
    )
    .await;
    assert_eq!(
        agent.input()[1],
        json!({"type": "control_response", "response": {"subtype": "error", "request_id": "r2", "error": "the board doesn't handle \"can_use_tool\" requests"}})
    );
}

#[tokio::test]
async fn claude_code_refusing_the_boards_tools_is_said_in_the_thread() {
    let b = Board::new(false);
    let (id, agent) = b.running();
    let line = json!({"type": "control_response", "response": {"subtype": "error", "request_id": format!("huntaway-init-{}", agent.id), "error": "no such server"}});
    b.output(&agent, &[line]).await;
    assert_eq!(
        b.notices(&id),
        vec!["Claude Code didn't take the board's tools (no such server), so this run goes on without them.".to_string()]
    );
}

// ---- the end of a run ----

#[tokio::test]
async fn an_ended_runs_task_goes_to_its_column_review_stopped_failed_a_question() {
    let b = Board::new(false);
    let (ok, agent) = b.running();
    b.output(&agent, &[result("success", 0.0)]).await;
    b.ended(&agent, OK).await;
    assert_eq!(b.column(&ok), (false, Status::InReview, None));
    assert_eq!(b.row(&agent).phase, RunPhase::Exited);

    let (stopped, agent) = b.running();
    b.runs.stop(&stopped).await.unwrap();
    b.output(&agent, &[result("error_during_execution", 0.0)])
        .await;
    b.ended(&agent, OK).await;
    assert_eq!(
        b.column(&stopped),
        (
            false,
            Status::NeedsAttention,
            Some("Stopped by user".into())
        )
    );
    assert_eq!(b.notices(&stopped), vec!["Run stopped".to_string()]);

    let (failed, agent) = b.running();
    b.ended(&agent, exit(1)).await;
    assert_eq!(
        b.column(&failed),
        (
            false,
            Status::NeedsAttention,
            Some("Run failed: the agent exited with code 1".into())
        )
    );

    let (asked, agent) = b.running();
    b.repo
        .update(
            &agent.id,
            &RunColumns {
                attention: Some(Some("Which one?".into())),
                ..RunColumns::default()
            },
        )
        .unwrap();
    b.output(&agent, &[result("success", 0.0)]).await;
    b.ended(&agent, OK).await;
    assert_eq!(
        b.column(&asked),
        (false, Status::NeedsAttention, Some("Which one?".into()))
    );
    // Ended twice (a restart read its exit again): left as it is.
    b.ended(&agent, OK).await;
    assert!(b.notices(&asked).is_empty());
}

#[tokio::test]
async fn the_assistant_waits_for_the_next_message_a_compaction_leaves_the_card_where_it_was() {
    let b = Board::new(false);
    let assistant = b.task_with(None, "in_progress", true, Some("s1"), Some("assistant"));
    let agent = b.agent(&assistant, RunKind::Prompt, true);
    b.output(&agent, &[result("success", 0.0)]).await;
    b.ended(&agent, OK).await;
    assert_eq!(b.task(&assistant).status, Status::Todo);
    let compacted = b.task_with(None, "in_review", true, Some("s1"), None);
    let agent = b.agent(&compacted, RunKind::Compact, false);
    b.ended(&agent, exit(1)).await;
    assert_eq!(b.column(&compacted), (false, Status::InReview, None));
    assert_eq!(b.notices(&compacted), vec!["Compacting failed".to_string()]);
}

#[tokio::test]
async fn messages_the_agent_never_took_in_go_to_the_next_run_ahead_of_what_was_queued_since() {
    let b = Board::new(false);
    let (id, agent) = b.running();
    b.send(&id, "first").await.unwrap();
    b.runs
        .send(&id, Outgoing::new("second", MessageSource::Agent))
        .await
        .unwrap();
    // Closed meanwhile (the agent exited), so this one is queued behind them.
    b.input.close_input(&agent.id);
    b.send(&id, "third").await.unwrap();
    // Out of usage, what is queued stays queued for when the limit resets: here, so as to see the queue.
    b.sql(&format!(
        "UPDATE tasks SET limit_reset_at = '2999-01-01T00:00:00.000Z' WHERE id = '{id}'"
    ));
    b.ended(&agent, exit(1)).await;
    let t = b.task(&id);
    assert!(t.steering.is_empty());
    assert_eq!(
        t.queued_message.as_deref(),
        Some("first\n\nsecond\n\nthird")
    );
    let sources: Vec<MessageSource> =
        b.db.read(|c| huntaway_store::rows::task::queued(c, &id))
            .unwrap()
            .into_iter()
            .map(|q| q.source)
            .collect();
    assert_eq!(
        sources,
        vec![
            MessageSource::User,
            MessageSource::Agent,
            MessageSource::User
        ]
    );
}

#[tokio::test]
async fn a_message_queued_during_a_run_is_sent_as_it_ends_the_task_goes_on_running() {
    let b = Board::new(false);
    let (id, agent) = b.running_with(false);
    b.send(&id, "and then this").await.unwrap();
    b.output(&agent, &[result("success", 0.0)]).await;
    b.ended(&agent, OK).await;
    let t = b.task(&id);
    assert_eq!(
        (t.running, t.status, t.queued_message),
        (true, Status::InProgress, None)
    );
    let latest = b.latest(&id);
    assert!(latest.id != agent.id && latest.phase != RunPhase::Exited);
}

#[tokio::test]
async fn a_message_queued_during_a_run_waits_for_dependencies_the_task_gained_meanwhile() {
    let b = Board::new(false);
    let pr = b.project(false);
    let dependency = b.task_with(Some(&pr), "todo", false, None, None);
    let id = b.task_with(Some(&pr), "in_progress", true, Some("s1"), None);
    let agent = b.agent(&id, RunKind::Prompt, false);
    b.sql(&format!(
        "UPDATE tasks SET depends_on = '[\"{dependency}\"]' WHERE id = '{id}'"
    ));
    b.send(&id, "and then this").await.unwrap();
    b.ended(&agent, OK).await;
    let t = b.task(&id);
    assert_eq!(
        (t.running, t.waiting, t.status, t.queued_message.as_deref()),
        (false, true, Status::InProgress, Some("and then this"))
    );
    assert!(!b.runs.is_running(&id));
}

#[tokio::test]
async fn a_run_that_ends_after_a_later_one_started_leaves_the_tasks_column_to_that_one() {
    let b = Board::new(false);
    let (id, agent) = b.running();
    let later = b.agent(&id, RunKind::Prompt, true);
    b.ended(&agent, exit(1)).await;
    assert_eq!(b.column(&id), (true, Status::InProgress, None));
    b.output(&later, &[result("success", 0.0)]).await;
    b.ended(&later, OK).await;
    assert_eq!(b.column(&id), (false, Status::InReview, None));
}

#[tokio::test]
async fn an_unfinished_todo_list_keeps_the_task_in_progress_and_asks_its_agent_once_then_it_needs_attention()
 {
    let b = Board::new(false);
    let (id, agent) = b.running();
    b.sql(&format!(
        r#"UPDATE tasks SET todos = '[{{"text":"one","status":"completed"}},{{"text":"two","status":"pending"}}]' WHERE id = '{id}'"#
    ));
    b.output(&agent, &[result("success", 0.0)]).await;
    b.ended(&agent, OK).await;
    let t = b.task(&id);
    // Asked: a message from the board starts a run.
    assert_eq!((t.running, t.status), (true, Status::InProgress));
    let asked = b.user_messages(&id);
    assert!(
        asked
            .last()
            .unwrap()
            .0
            .starts_with("Your todo list still has unfinished items")
    );
    // That run's launch had no ia-shim, so it failed: Needs attention for that, which outranks the list.
    let latest = b.latest(&id);
    b.runs.launched(&id).await;
    b.ends
        .ended(&RunExited {
            run: latest.id,
            task: id.clone(),
            exit: OK,
            error_tail: String::new(),
        })
        .await;
    assert_eq!(b.task(&id).status, Status::NeedsAttention);
}

// ---- after a restart ----

#[tokio::test]
async fn a_run_that_never_started_and_a_task_running_with_no_run_end_on_a_restart() {
    let b = Board::new(false);
    // Registered, its folder never written: it ends with why.
    let never = b.task_with(None, "in_progress", true, Some("s1"), None);
    let run = b
        .repo
        .insert(&NewRun {
            id: uuid::Uuid::new_v4().to_string(),
            task_id: never.clone(),
            kind: RunKind::Prompt,
            hops: 0,
            created_at: AT.into(),
        })
        .unwrap();
    // Running, with no run: its last ended as the server stopped.
    let idle = b.task_with(None, "in_progress", true, Some("s1"), None);
    b.runs.reattach().await;
    let mut ended = None;
    while ended.is_none() {
        match b.areas.changes.take().await {
            Change::RunExited { run: r, exit, .. } if r == run.id => ended = exit.error,
            _ => {}
        }
        b.areas.changes.done();
    }
    assert_eq!(
        ended.as_deref(),
        Some("Interrupted by a server restart before the agent started")
    );
    assert_eq!(
        b.column(&idle),
        (
            false,
            Status::NeedsAttention,
            Some("Interrupted by server restart".into())
        )
    );
    assert_eq!(
        b.notices(&idle),
        vec!["Run interrupted by server restart".to_string()]
    );
}

#[tokio::test]
async fn a_task_whose_dependencies_are_merged_starts_one_in_an_archived_project_waits_on() {
    let b = Board::new(false);
    let pr = b.project(false);
    let dependency = b.task_with(Some(&pr), "done", false, None, None);
    let id = b.task_with(Some(&pr), "in_progress", false, None, None);
    b.sql(&format!(
        "UPDATE tasks SET depends_on = '[\"{dependency}\"]', waiting = 1 WHERE id = '{id}';
         UPDATE tasks SET resolution = 'done' WHERE id = '{dependency}';
         INSERT INTO task_queue (task_id, text, source, automation_run_id, hops, created_at) VALUES ('{id}', 'go on', 'user', NULL, 0, '{AT}');"
    ));
    b.runs.start_unblocked(None).await;
    let t = b.task(&id);
    assert_eq!(
        (t.waiting, t.running, t.queued_message),
        (false, true, None)
    );
    assert!(
        b.notices(&id).contains(
            &"Nothing it depends on is left to merge, so its agent is starting".to_string()
        )
    );
    // Two passes that find the same task start it once.
    b.runs.start_unblocked(None).await;
    assert_eq!(b.user_messages(&id).len(), 1);
}

/// The `tmp` and `dir` fields are kept for the tests' folders' lifetime.
#[allow(dead_code)]
fn keep(b: &Board) -> (&tempfile::TempDir, &Arc<RunDir>) {
    (&b.tmp, &b.dir)
}

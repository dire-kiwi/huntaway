//! The board's services with the runs area (runs.rs's and background.rs's `Board`), with a scripted agent.
#![allow(dead_code)]

use std::sync::Arc;
use std::sync::atomic::AtomicU16;

use super::{AT, BOOT};
use huntaway_agents::context_meter::ContextMeter;
use huntaway_agents::prompts::Prompts;
use huntaway_board::Areas;
use huntaway_platform::changes::RunExitStatus;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{Status, Task};
use huntaway_protocol::thread::Item;
use huntaway_runs::background::BackgroundWork;
use huntaway_runs::claude::ClaudeOutput;
use huntaway_runs::dir::RunDir;
use huntaway_runs::ends::{RunEnds, RunExited};
use huntaway_runs::follower::RunFollower;
use huntaway_runs::hooks::{Background, NoBackground, TurnHooks};
use huntaway_runs::input::RunInput;
use huntaway_runs::launch::{LaunchConfig, LaunchFacts, NoRules};
use huntaway_runs::output::RunOutput;
use huntaway_runs::queue::Outgoing;
use huntaway_runs::recovery::Recovery;
use huntaway_runs::repo::RunRepo;
use huntaway_runs::requests::AgentRequests;
use huntaway_runs::run_hooks::RunHooks;
use huntaway_runs::service::{Runs, RunsError, RunsParts};
use huntaway_runs::shim::{Shim, ShimConfig};
use huntaway_runs::{NewRun, Run, RunKind, RunPhase};
use huntaway_store::datadir::DataDir;
use huntaway_threads::NoTaskEvents;
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::Threads;
use serde_json::Value;

/// The board's services with the runs area, on a database in memory and a temp data folder; no reactor takes
/// `Changes`, so a test calls `RunEnds` itself, as the reactor would. No ia-shim: a launch writes its folder, then gives
/// up.
pub struct Board {
    pub tmp: tempfile::TempDir,
    pub db: Arc<Db>,
    pub areas: Arc<Areas>,
    pub threads: Arc<Threads>,
    pub dir: Arc<RunDir>,
    pub repo: Arc<RunRepo>,
    pub input: Arc<RunInput>,
    pub output: Arc<ClaudeOutput>,
    pub runs: Arc<Runs>,
    pub ends: RunEnds,
    pub tasks: std::sync::atomic::AtomicUsize,
    pub work: Arc<BackgroundWork>,
    pub meter: Option<Arc<ContextMeter>>,
}

impl Board {
    pub fn new(no_agents: bool) -> Board {
        Board::with(no_agents, false)
    }

    /// With its background work and context meter (`full`), as the server has them.
    pub fn with(no_agents: bool, full: bool) -> Board {
        Board::make(no_agents, full, None)
    }

    /// With agents on real processes: `shim` (ia-shim) running this crate's fake-claude.
    pub fn with_agents(shim: std::path::PathBuf) -> Board {
        Board::make(false, false, Some(shim))
    }

    fn make(no_agents: bool, full: bool, shim_bin: Option<std::path::PathBuf>) -> Board {
        let claude_bin = match shim_bin {
            Some(_) => super::fake_claude().to_string_lossy().into_owned(),
            None => "claude".into(),
        };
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
                shim_bin: Some(shim_bin.unwrap_or_else(|| "/nonexistent/ia-shim".into())),
                exe: None,
                home: tmp.path().to_path_buf(),
                agent_env: vec![],
                target_dir: None,
            },
        ));
        let prompts = Arc::new(Prompts::new(db.clone(), tmp.path(), tmp.path(), None));
        let work = BackgroundWork::new(db.clone(), dir.clone());
        let background: Arc<dyn Background> = if full {
            work.clone()
        } else {
            Arc::new(NoBackground)
        };
        let meter =
            full.then(|| ContextMeter::new(db.clone(), Arc::new(ThreadReaders::new(db.clone()))));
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
                usage: None,
                meter: meter.clone(),
                background: background.clone(),
                db: db.clone(),
                dir: dir.clone(),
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
                claude_bin,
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
            usage: None,
            titles: None,
            meter: meter.clone(),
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
            tokens: None,
            dev_servers: None,
            find_pull_request: None,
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
            work,
            meter,
        }
    }

    pub fn sql(&self, statement: &str) {
        self.db
            .tx(|tx| tx.execute_batch(statement))
            .unwrap_or_else(|e| panic!("{statement}: {e}"));
    }

    /// A project of profile "p", archived or not.
    pub fn project(&self, archived: bool) -> String {
        self.sql(&format!(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', '{AT}');
             INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at, archived_at)
               VALUES ('pr', 'p', 'Old', 'OLD', '/tmp/x', '/tmp/x/s', '/tmp/x/w', '{AT}', {});",
            if archived { format!("'{AT}'") } else { "NULL".into() }
        ));
        "pr".into()
    }

    /// A task of profile "p", in a project or none, with its columns as given.
    pub fn task_with(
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

    pub fn new_task(&self, status: &str) -> String {
        self.task_with(None, status, false, None, None)
    }

    /// A run as if ia-shim had started it: a `running` row, its folder with an empty `out.jsonl` and (with `input`)
    /// `input.jsonl`, no process.
    pub fn agent(&self, task: &str, kind: RunKind, input: bool) -> Agent {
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
    pub fn running(&self) -> (String, Agent) {
        self.running_with(true)
    }

    pub fn running_with(&self, input: bool) -> (String, Agent) {
        let task = self.task_with(None, "in_progress", true, Some("s1"), None);
        let agent = self.agent(&task, RunKind::Prompt, input);
        (task, agent)
    }

    pub fn row(&self, a: &Agent) -> Run {
        self.repo.get(&a.id).unwrap().unwrap()
    }

    /// The agent writes these lines, and the handler applies them as the follower would.
    pub async fn output(&self, a: &Agent, lines: &[Value]) {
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

    pub async fn send(&self, task: &str, text: &str) -> Result<Task, RunsError> {
        self.runs.send(task, Outgoing::user(text)).await
    }

    pub fn task(&self, id: &str) -> Task {
        self.db
            .read(|c| huntaway_board::tasks::repo::get(c, id))
            .unwrap()
            .unwrap()
    }

    pub fn items(&self, task: &str) -> Vec<Item> {
        self.threads
            .stored(task)
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.item)
            .collect()
    }

    pub fn user_messages(&self, task: &str) -> Vec<(String, bool)> {
        self.items(task)
            .into_iter()
            .filter_map(|i| match i {
                Item::UserMessage(m) => Some((m.text, m.steered == Some(true))),
                _ => None,
            })
            .collect()
    }

    pub fn notices(&self, task: &str) -> Vec<String> {
        self.items(task)
            .into_iter()
            .filter_map(|i| match i {
                Item::Notice(n) => Some(n.text),
                _ => None,
            })
            .collect()
    }

    pub fn results(&self, task: &str) -> Vec<Item> {
        self.items(task)
            .into_iter()
            .filter(|i| matches!(i, Item::TurnResult(_)))
            .collect()
    }

    /// The agent's run ended (its exit, as the follower tells it), as the reactor hands it on.
    pub async fn ended(&self, a: &Agent, exit: RunExitStatus) {
        self.ends
            .ended(&RunExited {
                run: a.id.clone(),
                task: a.task.clone(),
                exit,
                error_tail: String::new(),
            })
            .await;
    }

    pub fn column(&self, id: &str) -> (bool, Status, Option<String>) {
        let t = self.task(id);
        (t.running, t.status, t.attention_reason)
    }

    pub fn latest(&self, task: &str) -> Run {
        self.repo.latest(task, None).unwrap().unwrap()
    }
}

pub struct Agent {
    pub id: String,
    pub task: String,
    pub path: std::path::PathBuf,
}

impl Agent {
    /// What the server has sent it after its prompt, one value per line.
    pub fn input(&self) -> Vec<Value> {
        std::fs::read_to_string(self.path.join("input.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// The messages written to its input (not the board's control requests).
    pub fn user_lines(&self) -> Vec<Value> {
        self.input()
            .into_iter()
            .filter(|l| l["type"] == "user")
            .collect()
    }

    pub fn input_closed(&self) -> bool {
        self.path.join("input.closed").exists()
    }
}

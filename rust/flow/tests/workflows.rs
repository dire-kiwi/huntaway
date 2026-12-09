//! Workflows on the board's services (apps/server/src/workflows/*.test.ts and tests/board.ts): what starts a run, how
//! it goes on, its agent steps, its A/B tests, its values, its columns, and the Review tab moved into one. The board
//! has no ia-shim, so a run the engine starts registers (its prompt is in its thread) and then fails to launch, which
//! ends an agent step as failed through the reactor; a step that does its work is a scripted agent (a run's row and
//! folder, no process), its lines handed to `ClaudeOutput` and its end to `RunEnds`. The reactor is the test's own:
//! the server's workflow steps (`on_status` for a move, `step_ended`, `release`, `work_done`, `supersede`).
//!
//! A run of the task's agent ends through `RunEnds` (`agent_finishes`), which reads the workflows' facts through the
//! board's `WorkflowFacts` seam, as the prompts and the merge request do.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU16;
use std::sync::{Arc, Mutex};

use huntaway_agents::prompts::Prompts;
use huntaway_board::Areas;
use huntaway_flow::merge::gate::MergeGate;
use huntaway_flow::merge::merges::Merges;
use huntaway_flow::review::reviews::{Reviews, outcome_of};
use huntaway_flow::review::summaries::Summaries;
use huntaway_flow::workflows::graph::RunState;
use huntaway_flow::workflows::read::read_graph;
use huntaway_flow::workflows::store;
use huntaway_flow::workflows::{WorkflowEngine, WorkflowParts, Workflows};
use huntaway_git::board::{Board, DeleteRefused, Level, Reads, TaskColumns, TaskNotFound};
use huntaway_git::github::gh::{Gh, GhConfig};
use huntaway_git::github_access::{BoxFut, NoGitHub};
use huntaway_git::{Git, TaskBase};
use huntaway_platform::changes::{Actor, Change, RunExitStatus, WorkflowDue};
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{
    NewWorkflow, Status, Task, TaskPatch, Workflow, WorkflowNodeRun, WorkflowNodeState,
    WorkflowPatch, WorkflowRunSource, WorkflowRunState,
};
use huntaway_protocol::thread::Item;
use huntaway_runs::claude::ClaudeOutput;
use huntaway_runs::dir::RunDir;
use huntaway_runs::ends::{RunEnds, RunExited};
use huntaway_runs::follower::RunFollower;
use huntaway_runs::hooks::{NoBackground, TurnHooks};
use huntaway_runs::input::RunInput;
use huntaway_runs::launch::{LaunchConfig, LaunchFacts, NoRules};
use huntaway_runs::output::RunOutput;
use huntaway_runs::recovery::Recovery;
use huntaway_runs::repo::RunRepo;
use huntaway_runs::requests::AgentRequests;
use huntaway_runs::run_hooks::RunHooks;
use huntaway_runs::service::{Runs, RunsParts};
use huntaway_runs::shim::{Shim, ShimConfig};
use huntaway_runs::{NewRun, Run, RunKind, RunPhase};
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::task::TaskRow;
use huntaway_store::rows::workflow as rows;
use huntaway_threads::NoTaskEvents;
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::Threads;
use indexmap::IndexMap;
use serde_json::{Value, json};
use tempfile::TempDir;

const AT: &str = "2026-11-12T00:00:00.000Z";
const BOOT: &str = "this-boot";
const TASK: &str = "t1";
const PROJECT: &str = "pr";

struct NoBoard;

impl Board for NoBoard {
    fn change<'a>(
        &'a self,
        id: &'a str,
        _: TaskColumns,
        _: Actor,
    ) -> BoxFut<'a, Result<TaskRow, TaskNotFound>> {
        Box::pin(async move { Err(TaskNotFound { id: id.to_owned() }) })
    }
    fn notice(&self, _: &str, _: Level, _: &str, _: Option<&str>) {}
    fn delete_project(&self, _: &str) -> Result<(), DeleteRefused> {
        Ok(())
    }
    fn delete_profile(&self, _: &str) -> Result<(), DeleteRefused> {
        Ok(())
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A run as if ia-shim had started it, on `task`: a `running` row and its folder, no process.
struct Agent {
    id: String,
    task: String,
    path: PathBuf,
}

#[derive(Default)]
struct Setup {
    status: Option<&'static str>,
    /// The project's columns, as SQL.
    project: Vec<(&'static str, String)>,
    /// The task's columns, as SQL.
    task: Vec<(&'static str, String)>,
    elsewhere: bool,
}

type Held = Arc<Mutex<Vec<Change>>>;

struct World {
    tmp: TempDir,
    db: Arc<Db>,
    areas: Arc<Areas>,
    threads: Arc<Threads>,
    runs: Arc<Runs>,
    run_repo: Arc<RunRepo>,
    dir: Arc<RunDir>,
    output: Arc<ClaudeOutput>,
    ends: Arc<RunEnds>,
    engine: Arc<WorkflowEngine>,
    workflows: Arc<Workflows>,
    held: Held,
    prompts: Arc<Prompts>,
    gate: Arc<MergeGate>,
    merges: Arc<Merges>,
    scripted: Arc<Mutex<HashSet<String>>>,
    _reactor: tokio::task::JoinHandle<()>,
}

impl World {
    fn new() -> World {
        World::build(None, vec![])
    }

    /// With gh (`gh_bin`, the fake GitHub's) for `open_pr`, and `env` over the agents' environment.
    fn build(gh_bin: Option<String>, env: Vec<(String, Option<String>)>) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let db = Arc::new(Db::memory(Arc::new(Events::new())));
        let areas = Arc::new(Areas::new(
            db.clone(),
            DataDir::at(tmp.path()),
            tmp.path().to_path_buf(),
            false,
        ));
        let threads = Arc::new(Threads::new(db.clone(), BOOT, Arc::new(NoTaskEvents)));
        let dir = Arc::new(RunDir::with_boot(
            tmp.path().join("runs"),
            Some(BOOT.into()),
            "0.1.0",
        ));
        let run_repo = Arc::new(RunRepo::new(db.clone()));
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
        prompts.set_areas(areas.clone());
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
                usage: None,
                meter: None,
                background: background.clone(),
                db: db.clone(),
                dir: dir.clone(),
            }),
        ));
        let follower = Arc::new(RunFollower::new(
            dir.clone(),
            run_repo.clone(),
            shim.clone(),
            changes.clone(),
            output.clone(),
        ));
        let recovery = Arc::new(Recovery::new(
            dir.clone(),
            run_repo.clone(),
            shim.clone(),
            follower.clone(),
            changes,
        ));
        let facts = Arc::new(LaunchFacts::new(
            db.clone(),
            dir.clone(),
            threads.clone(),
            prompts.clone(),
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
            repo: run_repo.clone(),
            dir: dir.clone(),
            shim,
            input,
            follower,
            threads: threads.clone(),
            facts: facts.clone(),
            requests: requests.clone(),
            background: background.clone(),
            recovery,
            usage: None,
            titles: None,
            meter: None,
        });
        let readers = Arc::new(ThreadReaders::new(db.clone()));
        let ends = Arc::new(RunEnds {
            areas: areas.clone(),
            runs: runs.clone(),
            threads: threads.clone(),
            readers: readers.clone(),
            requests,
            background,
            turn_hooks,
            checkpoints: None,
            task_base: None,
            reviews: true,
            tokens: None,
            dev_servers: None,
            find_pull_request: None,
        });
        let mut agent_env: Vec<(String, Option<String>)> = vec![
            ("GIT_CONFIG_GLOBAL".into(), Some("/dev/null".into())),
            ("GIT_CONFIG_NOSYSTEM".into(), Some("1".into())),
        ];
        agent_env.extend(env);
        let gh = gh_bin.map(|bin| {
            Arc::new(Gh::new(
                GhConfig {
                    gh_bin: bin,
                    path: std::env::var("PATH").unwrap_or_default(),
                    cache_dir: tmp.path().join("cache"),
                    data_dir: tmp.path().join("data"),
                    exe: None,
                    home: tmp.path().join("home").to_string_lossy().into_owned(),
                    agent_env: agent_env.clone(),
                },
                Git::new(agent_env.clone()),
            ))
        });
        let base = Arc::new(TaskBase::new(
            Git::new(agent_env),
            Arc::new(NoGitHub),
            Reads::new(db.clone()),
            Arc::new(NoBoard),
            tmp.path().join("home").to_string_lossy().into_owned(),
            Some("/dev/null".into()),
        ));
        let summaries = Arc::new(Summaries {
            areas: areas.clone(),
            runs: runs.clone(),
            facts: facts.clone(),
            base: base.clone(),
            threads: threads.clone(),
            readers: readers.clone(),
            meter: None,
        });
        let reviews = Arc::new(Reviews {
            areas: areas.clone(),
            runs: runs.clone(),
            facts: facts.clone(),
            base: base.clone(),
            threads: threads.clone(),
            readers: readers.clone(),
            meter: None,
            summaries,
        });
        let gate = Arc::new(MergeGate {
            areas: areas.clone(),
            runs: runs.clone(),
            base: base.clone(),
            threads: threads.clone(),
            readers: readers.clone(),
        });
        let merges = Arc::new(Merges {
            areas: areas.clone(),
            runs: runs.clone(),
            gate: gate.clone(),
            base: base.clone(),
            threads: threads.clone(),
        });
        let engine = WorkflowEngine::new(WorkflowParts {
            areas: areas.clone(),
            runs: runs.clone(),
            facts,
            base,
            gh,
            threads: threads.clone(),
            readers,
            reviews: reviews.clone(),
            meter: None,
        });
        let workflows = Arc::new(Workflows {
            engine: engine.clone(),
            permissions: None,
        });
        // A launch here fails at once (no ia-shim): its end is held until `settle` hands it on, as though the launch
        // took a while. The scripted agents' ends are the tests' own.
        let held: Held = Arc::new(Mutex::new(vec![]));
        let scripted: Arc<Mutex<HashSet<String>>> = Arc::default();
        let reactor = tokio::spawn({
            let (areas, ends, reviews, engine, merges) = (
                areas.clone(),
                ends.clone(),
                reviews.clone(),
                engine.clone(),
                merges.clone(),
            );
            let (held, scripted) = (held.clone(), scripted.clone());
            async move {
                loop {
                    let change = areas.changes.take().await;
                    if let Change::RunExited { run, .. } = &change
                        && !scripted.lock().unwrap().contains(run)
                    {
                        held.lock().unwrap().push(change);
                    } else {
                        react(&ends, &reviews, &engine, &merges, change).await;
                    }
                    areas.changes.done();
                }
            }
        });
        World {
            tmp,
            db,
            areas,
            threads,
            runs,
            run_repo,
            dir,
            output,
            ends,
            engine,
            workflows,
            held,
            prompts,
            gate,
            merges,
            scripted,
            _reactor: reactor,
        }
    }

    fn release(&self) {
        let held: Vec<Change> = std::mem::take(&mut *self.held.lock().unwrap());
        for change in held {
            if let Change::RunExited { run, .. } = &change {
                self.scripted.lock().unwrap().insert(run.clone());
            }
            self.areas.changes.offer(change);
        }
    }

    fn sql(&self, statement: &str) {
        self.db
            .tx(|tx| tx.execute_batch(statement))
            .unwrap_or_else(|e| panic!("{statement}: {e}"));
    }

    /// Project X ("pr", profile "p", using workflows) and its task X-1 ("t1", "Fix the thing") in `status` (In review),
    /// whose worktree is a repository at a commit of its own on `ia/x-1`, branched from `main`. The worktree's folder.
    fn workable(&self, setup: Setup) -> PathBuf {
        let dir = self.tmp.path().join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&dir, &["checkout", "-q", "-b", "ia/x-1"]);
        if !setup.elsewhere {
            git(&dir, &["commit", "-q", "--allow-empty", "-m", "work"]);
        }
        let d = dir.display();
        let (mut pcols, mut pvals) = (String::new(), String::new());
        let mut project: BTreeMap<&str, String> = BTreeMap::new();
        project.insert("use_workflows", "1".into());
        project.insert("is_git", "1".into());
        for (c, v) in &setup.project {
            project.insert(c, v.clone());
        }
        for (c, v) in &project {
            pcols += &format!(", {c}");
            pvals += &format!(", {v}");
        }
        let (mut tcols, mut tvals) = (String::new(), String::new());
        for (c, v) in &setup.task {
            tcols += &format!(", {c}");
            tvals += &format!(", {v}");
        }
        self.sql(&format!(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', '{AT}');
             INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, base_branch, created_at{pcols})
               VALUES ('{PROJECT}', 'p', 'x', 'X', '{d}', '{d}/.s', '{d}/.w', 'main', '{AT}'{pvals});
             INSERT INTO tasks (id, profile_id, project_id, number, title, description, status, use_worktree, worktree_state,
               worktree_path, branch, last_activity_at, created_at, updated_at{tcols})
             VALUES ('{TASK}', 'p', '{PROJECT}', 1, 'Fix the thing', 'Make it work.', '{}', 1, 'ready', '{d}', 'ia/x-1',
               '{AT}', '{AT}', '{AT}'{tvals});",
            setup.status.unwrap_or("in_review")
        ));
        dir
    }

    fn set_project(&self, columns: &str) {
        self.sql(&format!(
            "UPDATE projects SET {columns} WHERE id = '{PROJECT}'"
        ));
    }

    fn set_task(&self, id: &str, columns: &str) {
        self.sql(&format!("UPDATE tasks SET {columns} WHERE id = '{id}'"));
    }

    /// A workflow of the project made from `graph` as an agent gives it.
    fn make(&self, graph: Value, name: &str, enabled: bool) -> Workflow {
        let g = read_graph(&graph).unwrap_or_else(|e| panic!("{e}"));
        self.workflows
            .create(&NewWorkflow {
                project_id: PROJECT.into(),
                name: name.into(),
                graph: g,
                enabled: Some(enabled),
            })
            .unwrap_or_else(|e| panic!("{e:?}"))
    }

    fn review(&self, graph: Value) -> Workflow {
        self.make(graph, "Review", true)
    }

    async fn update(&self, w: &Workflow, graph: Option<Value>, enabled: Option<bool>) {
        self.workflows
            .update(
                &w.id,
                &WorkflowPatch {
                    name: None,
                    graph: graph.map(|g| read_graph(&g).unwrap()),
                    enabled,
                },
            )
            .await
            .unwrap();
    }

    fn task(&self, id: &str) -> Task {
        self.db
            .read(|c| huntaway_board::tasks::repo::get(c, id))
            .unwrap()
            .unwrap_or_else(|| panic!("task {id} is gone"))
    }

    /// The workflow's runs on the task, newest first.
    fn runs_of(&self, w: &Workflow) -> Vec<RunState> {
        self.db
            .read(|c| store::runs_of_task(c, TASK))
            .unwrap()
            .into_iter()
            .filter(|r| r.workflow_id == w.id)
            .collect()
    }

    fn latest(&self, w: &Workflow) -> RunState {
        self.runs_of(w).into_iter().next().expect("no run")
    }

    fn items(&self, id: &str) -> Vec<Item> {
        self.threads
            .stored(id)
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.item)
            .collect()
    }

    fn notices(&self, id: &str) -> Vec<String> {
        self.items(id)
            .into_iter()
            .filter_map(|i| match i {
                Item::Notice(n) => Some(n.text),
                _ => None,
            })
            .collect()
    }

    /// The messages the thread was sent, in order.
    fn sent(&self, id: &str) -> Vec<String> {
        self.items(id)
            .into_iter()
            .filter_map(|i| match i {
                Item::UserMessage(m) => Some(m.text),
                _ => None,
            })
            .collect()
    }

    fn last_sent(&self, id: &str) -> String {
        self.sent(id).pop().unwrap_or_default()
    }

    /// Waits until what was started has started or given up, the engine's background work is done, and the reactor
    /// has handled what followed: a few times round, as each can start more of the others.
    async fn settle(&self) {
        for _ in 0..6 {
            self.areas.changes.idle().await;
            self.engine.idle().await;
            self.release();
            self.areas.changes.idle().await;
            let ids: Vec<String> = self
                .db
                .read(|c| -> rusqlite::Result<Vec<String>> {
                    let mut st = c.prepare("SELECT id FROM tasks")?;
                    let rows = st.query_map([], |r| r.get(0))?;
                    rows.collect()
                })
                .unwrap();
            for id in ids {
                self.runs.launched(&id).await;
            }
            self.areas.changes.idle().await;
            self.engine.idle().await;
        }
    }

    /// A run of `w` set up by hand on the task: `nodes` as given (the others pending), running, source manual.
    fn run_by_hand(
        &self,
        w: &Workflow,
        nodes: Value,
        over: impl FnOnce(&mut RunState),
    ) -> RunState {
        let given: IndexMap<String, WorkflowNodeRun> = serde_json::from_value(nodes).unwrap();
        let mut all = IndexMap::new();
        for n in &w.graph.nodes {
            if huntaway_flow::workflows::graph::is_data(n) {
                continue;
            }
            let r = given.get(n.id()).cloned().unwrap_or_else(|| {
                huntaway_flow::workflows::graph::node_run(WorkflowNodeState::Pending)
            });
            all.insert(n.id().to_owned(), r);
        }
        let count = self
            .db
            .read(|c| store::runs_of_task(c, TASK))
            .unwrap()
            .len();
        let mut run = RunState {
            id: format!("r{}", count + 1),
            workflow_id: w.id.clone(),
            task_id: TASK.into(),
            source: WorkflowRunSource::Manual,
            state: WorkflowRunState::Running,
            head: None,
            task_run: None,
            graph: w.graph.clone(),
            nodes: all,
            rounds: IndexMap::new(),
            detail: None,
            created_at: AT.into(),
            updated_at: AT.into(),
            finished_at: None,
        };
        over(&mut run);
        self.db
            .tx(|tx| rows::insert_run(tx, &store::run_row(&run)))
            .unwrap();
        run
    }

    /// A workflow step's thread under the task, as the engine makes it.
    fn step_thread(&self, id: &str, title: &str) -> String {
        self.db
            .tx(|tx| {
                huntaway_store::rows::review::insert_thread(
                    tx,
                    id,
                    &huntaway_store::rows::review::NewThread {
                        profile_id: "p".into(),
                        project_id: PROJECT.into(),
                        parent_id: TASK.into(),
                        task_type: Some("workflow".into()),
                        title: title.into(),
                        description: String::new(),
                        model: None,
                        effort: None,
                        claude_config_id: None,
                    },
                    AT,
                )
            })
            .unwrap();
        id.to_owned()
    }

    /// A run on `task` as a scripted agent (`fakeAgent`).
    fn agent(&self, task: &str, kind: RunKind) -> Agent {
        let run = self
            .run_repo
            .insert(&NewRun {
                id: uuid::Uuid::new_v4().to_string(),
                task_id: task.into(),
                kind,
                hops: 0,
                created_at: AT.into(),
            })
            .unwrap();
        self.run_repo.set_phase(&run.id, RunPhase::Running).unwrap();
        self.scripted.lock().unwrap().insert(run.id.clone());
        let folder = self.dir.folder(&run.id);
        folder.make().unwrap();
        self.dir.write_header(&run.id).unwrap();
        folder.write_prompt("").unwrap();
        std::fs::write(folder.file("out.jsonl"), "").unwrap();
        folder.create_input().unwrap();
        Agent {
            id: run.id.clone(),
            task: task.into(),
            path: folder.path.clone(),
        }
    }

    fn step_agent(&self, thread: &str) -> Agent {
        self.agent(thread, RunKind::Review)
    }

    fn row(&self, a: &Agent) -> Run {
        self.run_repo.get(&a.id).unwrap().unwrap()
    }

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

    /// The agent's run ends (a turn ended: fine, after saying `text` if given), as the follower ends it; then what
    /// follows.
    async fn ends(&self, a: &Agent, text: Option<&str>) {
        if let Some(t) = text {
            self.output(a, &[said(t)]).await;
        }
        self.output(a, &[result()]).await;
        self.ends
            .ended(&RunExited {
                run: a.id.clone(),
                task: a.task.clone(),
                exit: RunExitStatus {
                    code: Some(0),
                    signal: None,
                    error: None,
                },
                error_tail: String::new(),
            })
            .await;
        self.settle().await;
    }

    /// A run of the task's agent ends, its work done (with `finish_work` if `finished`), the task in In progress before
    /// (`agentFinishes`): through `RunEnds`, which reads the workflows' facts.
    async fn agent_finishes(&self, finished: bool) -> Agent {
        self.agent_finishes_with(finished, None).await
    }

    /// The same with the task's todo list `todos` (as JSON).
    async fn agent_finishes_with(&self, finished: bool, todos: Option<Value>) -> Agent {
        let todos = todos
            .map(|t| format!(", todos = {}", quote(&t.to_string())))
            .unwrap_or_default();
        self.set_task(TASK, &format!("status = 'in_progress', running = 1{todos}"));
        let agent = self.agent(TASK, RunKind::Prompt);
        if finished {
            self.sql(&format!(
                "UPDATE runs SET finished = 1 WHERE id = '{}'",
                agent.id
            ));
        }
        self.ends(&agent, None).await;
        agent
    }

    /// The user moves the task to `status`; then what follows.
    async fn move_to(&self, status: &str) {
        let patch: TaskPatch = serde_json::from_value(json!({ "status": status })).unwrap();
        self.areas
            .tasks_update(TASK, &patch, &Actor::User)
            .await
            .unwrap();
        self.settle().await;
    }

    async fn run(&self, w: &Workflow) -> huntaway_protocol::contracts::WorkflowRun {
        self.engine
            .run(&w.id, TASK)
            .await
            .unwrap_or_else(|e| panic!("{e:?}"))
    }

    async fn submit(
        &self,
        thread: &str,
        a: &Agent,
        verdict: &str,
        summary: Option<&str>,
        issues: &[&str],
    ) {
        let issues: Vec<String> = issues.iter().map(|s| s.to_string()).collect();
        self.engine
            .submit(&self.task(thread), &a.id, verdict, summary, &issues)
            .await
            .unwrap();
    }
}

async fn react(
    ends: &RunEnds,
    reviews: &Reviews,
    engine: &Arc<WorkflowEngine>,
    merges: &Merges,
    change: Change,
) {
    match change {
        Change::RunExited {
            run,
            task,
            exit,
            error_tail,
        } => {
            ends.ended(&RunExited {
                run,
                task,
                exit,
                error_tail,
            })
            .await
        }
        Change::ReviewFinished {
            thread,
            run,
            outcome,
            attention,
        } => {
            let _ = reviews
                .finished(&thread, &run, &outcome_of(&outcome), attention.as_deref())
                .await;
            engine
                .step_ended(&thread, &run, &outcome, attention.as_deref())
                .await
                .unwrap();
        }
        Change::PromptStarted { task, .. } => {
            reviews.supersede(&task).await;
            engine.supersede(&task).await.unwrap();
        }
        Change::WorkflowWorkDone {
            task,
            due,
            merge_finished,
        } => engine
            .work_done(&task, due.as_ref(), merge_finished)
            .await
            .unwrap(),
        Change::WorkflowRunSettled { run, why, .. } => {
            engine.release(&run, why.as_deref()).await.unwrap()
        }
        Change::TaskChanged {
            before,
            after,
            cause,
            ..
        } => {
            // The merge queue moves on (the server's reactor, before the workflows' step).
            merges
                .task_changed(before.as_deref(), after.as_deref())
                .await;
            let Some(a) = after else { return };
            if before.as_ref().map(|b| b.status) != Some(a.status) {
                engine
                    .on_status(before.as_deref(), Some(&a), &cause)
                    .await
                    .unwrap();
            }
        }
        _ => {}
    }
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn result() -> Value {
    json!({ "type": "result", "subtype": "success", "is_error": false, "total_cost_usd": 0, "num_turns": 1, "session_id": "s1" })
}

fn said(text: &str) -> Value {
    json!({ "type": "assistant", "message": { "id": "m1", "role": "assistant", "content": [{ "type": "text", "text": text }] }, "session_id": "s1" })
}

/// Each node's state (and port, if it has one) in a run.
fn states(run: &RunState) -> BTreeMap<String, String> {
    run.nodes
        .iter()
        .map(|(id, r)| {
            let s = r.state.as_str().to_owned();
            (
                id.clone(),
                match &r.port {
                    Some(p) => format!("{s}:{p}"),
                    None => s,
                },
            )
        })
        .collect()
}

fn st(run: &RunState, id: &str) -> WorkflowNodeState {
    huntaway_flow::workflows::graph::run_node(&run.nodes, id).state
}

fn port(run: &RunState, id: &str) -> Option<String> {
    run.nodes.get(id).and_then(|r| r.port.clone())
}

fn review_graph() -> Value {
    json!({
        "nodes": [
            { "id": "start", "kind": "trigger", "on": "status", "status": "in_review" },
            { "id": "changed", "kind": "condition", "check": "changed" },
            { "id": "review", "kind": "agent", "name": "Reviewer", "output": "verdict", "tab": "Review" },
            { "id": "fix", "kind": "send_to_task", "max_rounds": 1 },
            { "id": "summary", "kind": "agent", "name": "Summary", "output": "text", "tab": "Summary", "prompt": "Summarise {{task.key}}." },
        ],
        "edges": [
            { "from": "start", "port": "out", "to": "changed" },
            { "from": "changed", "port": "yes", "to": "review" },
            { "from": "review", "port": "issues", "to": "fix" },
            { "from": "review", "port": "pass", "to": "summary" },
        ],
    })
}

// ---------- triggers.test.ts ----------

#[tokio::test]
async fn a_workflow_starts_when_its_task_enters_its_column_and_not_when_its_off() {
    let w = World::new();
    w.workable(Setup {
        status: Some("backlog"),
        ..Default::default()
    });
    let first = w.review(json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "status", "status": "in_review" },
            { "id": "m", "kind": "set_status", "status": "todo" },
        ],
        "edges": [{ "from": "t", "port": "out", "to": "m" }],
    }));
    let second = w.make(
        json!({
            "nodes": [
                { "id": "t", "kind": "trigger", "on": "status", "status": "todo" },
                { "id": "m", "kind": "set_status", "status": "backlog" },
            ],
            "edges": [{ "from": "t", "port": "out", "to": "m" }],
        }),
        "Second",
        false,
    );
    w.move_to("in_review").await;
    assert_eq!(w.task(TASK).status, Status::Todo);
    assert_eq!(w.latest(&first).state, WorkflowRunState::Done);
    assert!(w.runs_of(&second).is_empty());
    // Moving it back into In review by hand starts the first again.
    w.move_to("in_review").await;
    assert_eq!(w.task(TASK).status, Status::Todo);
    assert_eq!(w.runs_of(&first).len(), 2);
    // Deleting a workflow takes its runs with it.
    w.workflows.delete(&first.id).await.unwrap();
    assert!(w.runs_of(&first).is_empty());
}

#[tokio::test]
async fn a_finished_workflow_holds_the_task_in_progress_and_moves_it_on() {
    let w = World::new();
    w.workable(Setup {
        status: Some("in_progress"),
        ..Default::default()
    });
    // Without one, the agent's finished run goes to In review.
    w.agent_finishes(false).await;
    assert_eq!(w.task(TASK).status, Status::InReview);
    let wf = w.review(json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "finished" },
            { "id": "c", "kind": "condition", "check": "label", "value": "plan" },
            { "id": "m", "kind": "set_status", "status": "backlog" },
        ],
        "edges": [
            { "from": "t", "port": "out", "to": "c" },
            { "from": "c", "port": "no", "to": "m" },
        ],
    }));
    w.agent_finishes(false).await;
    assert_eq!(w.task(TASK).status, Status::Backlog);
    let run = w.latest(&wf);
    assert_eq!(
        (run.source, run.state),
        (WorkflowRunSource::Finished, WorkflowRunState::Done)
    );
    assert_eq!(
        states(&run),
        BTreeMap::from([
            ("t".into(), "done:done".into()),
            ("c".into(), "done:no".into()),
            ("m".into(), "done".into()),
        ])
    );
    // Off, it leaves the agent's run to go to In review as before.
    w.update(&wf, None, Some(false)).await;
    w.agent_finishes(false).await;
    assert_eq!(w.task(TASK).status, Status::InReview);
    // Its In progress node doesn't start when the task enters In progress, only when its agent's work is done.
    w.update(&wf, None, Some(true)).await;
    w.set_task(TASK, "status = 'todo'");
    w.move_to("in_progress").await;
    assert_eq!(w.latest(&wf).id, run.id);
}

#[tokio::test]
async fn a_finished_run_that_leaves_the_task_where_it_was_moves_it_on() {
    let w = World::new();
    w.workable(Setup {
        status: Some("in_progress"),
        ..Default::default()
    });
    // An agent step that can't start (no ia-shim here), with nothing after its failure: Needs attention, saying why.
    let wf = w.review(json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "finished" },
            { "id": "a", "kind": "agent", "name": "Notes" },
            { "id": "m", "kind": "set_status", "status": "in_review" },
        ],
        "edges": [
            { "from": "t", "port": "out", "to": "a" },
            { "from": "a", "port": "done", "to": "m" },
        ],
    }));
    w.agent_finishes(false).await;
    let t = w.task(TASK);
    assert_eq!(t.status, Status::NeedsAttention);
    let reason = t.attention_reason.unwrap_or_default();
    assert!(
        reason.starts_with("The workflow \"Review\" failed at Notes: "),
        "{reason}"
    );
    // One that ends without a move, and without failing: In review, as without it.
    w.update(
        &wf,
        Some(json!({
            "nodes": [
                { "id": "t", "kind": "column", "status": "in_progress", "prompt": "" },
                { "id": "c", "kind": "condition", "check": "has_pr" },
            ],
            "edges": [{ "from": "t", "port": "done", "to": "c" }],
        })),
        None,
    )
    .await;
    w.agent_finishes(false).await;
    let t = w.task(TASK);
    assert_eq!((t.status, t.attention_reason), (Status::InReview, None));
}

#[tokio::test]
async fn a_project_that_doesnt_use_workflows_keeps_the_boards_handling_and_runs_them_only_by_hand()
{
    let w = World::new();
    w.workable(Setup {
        status: Some("backlog"),
        project: vec![("use_workflows", "0".into())],
        ..Default::default()
    });
    let wf = w.review(json!({
        "nodes": [
            { "id": "ci", "kind": "column", "status": "in_review", "prompt": "Check it." },
            { "id": "out", "kind": "column", "status": "backlog" },
        ],
        "edges": [{ "from": "ci", "port": "done", "to": "out" }],
    }));
    let t = w.task(TASK);
    assert_eq!(w.engine.merge_instructions(&t).unwrap(), None);
    assert!(!w.engine.board_opens_pr(&t).unwrap());
    assert_eq!(w.engine.finish_due(&t).unwrap(), None);
    // Entering a column starts nothing.
    w.move_to("todo").await;
    w.move_to("in_review").await;
    assert!(w.runs_of(&wf).is_empty());
    // By hand it runs.
    let run = w.run(&wf).await;
    assert_eq!(run.source, WorkflowRunSource::Manual);
    assert_eq!(run.workflow_name.as_deref(), Some("Review"));
}

#[tokio::test]
async fn a_task_held_for_a_run_that_doesnt_start_goes_to_review() {
    let w = World::new();
    w.workable(Setup {
        status: Some("in_progress"),
        ..Default::default()
    });
    let wf = w.review(json!({
        "nodes": [
            { "id": "work", "kind": "column", "status": "in_progress" },
            { "id": "c", "kind": "condition", "check": "has_pr" },
        ],
        "edges": [{ "from": "work", "port": "done", "to": "c" }],
    }));
    w.agent_finishes(false).await;
    assert_eq!(w.task(TASK).status, Status::InReview);
    assert_eq!(w.runs_of(&wf).len(), 1);
    // Held again for the same run of the agent (as when a restart settles its column again): it doesn't run twice.
    w.set_task(TASK, "status = 'in_progress'");
    w.engine
        .work_done(
            TASK,
            Some(&WorkflowDue {
                workflow_id: wf.id.clone(),
                node: "work".into(),
                run_id: None,
            }),
            false,
        )
        .await
        .unwrap();
    w.settle().await;
    assert_eq!(w.runs_of(&wf).len(), 1);
    assert_eq!(w.task(TASK).status, Status::InReview);
}

#[tokio::test]
async fn a_stopped_finished_run_moves_the_task_on_unless_its_agent_started_again() {
    let w = World::new();
    w.workable(Setup {
        status: Some("in_progress"),
        ..Default::default()
    });
    let wf = w.review(json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "finished" },
            { "id": "a", "kind": "agent", "name": "Notes" },
            { "id": "m", "kind": "set_status", "status": "in_review" },
        ],
        "edges": [
            { "from": "t", "port": "out", "to": "a" },
            { "from": "a", "port": "done", "to": "m" },
        ],
    }));
    let thread = w.step_thread("notes", "Notes (Review) of X-1");
    w.step_agent(&thread);
    let steps = json!({
        "t": { "state": "done", "port": "done", "start": true },
        "a": { "state": "running", "thread_id": thread, "after_run": "" },
    });
    w.run_by_hand(&wf, steps.clone(), |r| {
        r.source = WorkflowRunSource::Finished
    });
    // Its agent starts again: the task is that run's, and stays where it is.
    let again = w.agent(TASK, RunKind::Prompt);
    w.engine.supersede(TASK).await.unwrap();
    w.settle().await;
    assert_eq!(w.latest(&wf).state, WorkflowRunState::Stopped);
    assert_eq!(w.task(TASK).status, Status::InProgress);
    // Stopped by the user once that run has ended: Needs attention.
    w.sql(&format!(
        "UPDATE runs SET status = 'exited' WHERE task_id = '{TASK}'"
    ));
    let run = w.run_by_hand(&wf, steps, |r| {
        r.source = WorkflowRunSource::Finished;
        r.task_run = Some(again.id.clone());
    });
    assert!(w.engine.stop_task(TASK).await.unwrap());
    w.settle().await;
    assert_eq!(w.latest(&wf).id, run.id);
    let t = w.task(TASK);
    assert_eq!(t.status, Status::NeedsAttention);
    let reason = t.attention_reason.unwrap_or_default();
    assert!(
        reason.starts_with("The workflow \"Review\" was stopped before it moved the task"),
        "{reason}"
    );
}

fn finish_then_backlog() -> Value {
    json!({
        "nodes": [
            { "id": "work", "kind": "column", "status": "in_progress", "done_when": "finish" },
            { "id": "out", "kind": "column", "status": "backlog" },
        ],
        "edges": [{ "from": "work", "port": "done", "to": "out" }],
    })
}

fn pending(text: &str) -> Option<Value> {
    Some(json!([{ "text": text, "status": "pending" }]))
}

#[tokio::test]
async fn an_unfinished_todo_list_holds_the_task_from_its_workflow() {
    let w = World::new();
    w.workable(Setup {
        status: Some("in_progress"),
        ..Default::default()
    });
    let wf = w.review(finish_then_backlog());
    // Its agent is asked to finish the list (that run fails to launch here), and the workflow doesn't start.
    w.agent_finishes_with(true, pending("Add tests")).await;
    assert!(w.runs_of(&wf).is_empty());
    // Complete, it goes on.
    w.agent_finishes_with(true, Some(json!([]))).await;
    let t = w.task(TASK);
    assert_eq!(t.status, Status::Backlog);
    assert_eq!(t.project_id.as_deref(), Some(PROJECT));
}

// A merge approved or denied on its card didn't start the workflows of the column that moved the task to.
#[tokio::test]
async fn deciding_a_merge_starts_the_workflows_of_the_column_it_moves_the_task_to() {
    let w = World::new();
    w.workable(Setup {
        status: Some("needs_attention"),
        task: vec![
            ("merging", "1".into()),
            ("merge_approval", "'pending'".into()),
        ],
        ..Default::default()
    });
    let wf = w.review(json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "status", "status": "in_review" },
            { "id": "c", "kind": "condition", "check": "has_pr" },
        ],
        "edges": [{ "from": "t", "port": "out", "to": "c" }],
    }));
    // Its summary run has ended, and the card waits for the user's answer.
    let after = w
        .gate
        .decide(TASK, false)
        .await
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(after.status, Status::InReview);
    w.settle().await;
    assert_eq!(w.latest(&wf).state, WorkflowRunState::Done);
}

// finish_work belongs to the run that called it, so the agent asked to finish its list after saying its work is done
// is asked to say so again, in that run.
#[tokio::test]
async fn a_task_held_for_its_todo_list_is_asked_to_say_its_work_is_done_again() {
    let w = World::new();
    w.workable(Setup {
        status: Some("in_progress"),
        ..Default::default()
    });
    w.review(finish_then_backlog());
    // It says its work is done with an item unfinished: it's held, and asked to finish the list, then to say so.
    w.agent_finishes_with(true, pending("Add tests")).await;
    let asked = w.last_sent(TASK);
    assert!(
        asked.starts_with("Your todo list still has unfinished items"),
        "{asked}"
    );
    assert!(asked.contains("call `finish_work`"), "{asked}");
    assert!(
        asked.contains("The board then moves the task to Backlog"),
        "{asked}"
    );
    // That run's launch fails here; the agent's next run finishes the list and says so: the workflow takes it on.
    w.agent_finishes_with(true, Some(json!([]))).await;
    assert_eq!(w.task(TASK).status, Status::Backlog);
}

// The same for a column other than In progress whose prompt waits for finish_work: the reminder ends with that
// column's note, and the run that finishes the list and says so moves the task on.
#[tokio::test]
async fn a_task_held_for_its_todo_list_in_another_column_is_asked_for_that_columns_finish_work() {
    let w = World::new();
    w.workable(Setup {
        status: Some("todo"),
        task: vec![("session_id", "'sess'".into())],
        ..Default::default()
    });
    let wf = w.review(json!({
        "nodes": [
            { "id": "ci", "kind": "column", "status": "in_review", "prompt": "Check the CI.", "done_when": "finish" },
            { "id": "out", "kind": "column", "status": "backlog" },
        ],
        "edges": [{ "from": "ci", "port": "done", "to": "out" }],
    }));
    w.move_to("in_review").await;
    let note = "call `finish_work`, then end your turn with a summary of what you did. A turn that ends without it leaves the task in Needs attention. The board then moves the task to Backlog.";
    let asked = w.last_sent(TASK);
    assert!(asked.contains(note), "{asked}");
    assert!(asked.starts_with("Check the CI."), "{asked}");
    // The prompt's launch fails here: the workflow still waits.
    assert_eq!(w.latest(&wf).state, WorkflowRunState::Running);
    // It says its work is done with an item unfinished: held, and asked to finish the list, then to say so.
    w.agent_finishes_with(true, pending("Fix CI")).await;
    let asked = w.last_sent(TASK);
    assert!(
        asked.starts_with("Your todo list still has unfinished items"),
        "{asked}"
    );
    assert!(asked.contains(note), "{asked}");
    assert_eq!(w.latest(&wf).state, WorkflowRunState::Running);
    // The next run finishes the list and says so: the workflow takes it on.
    w.agent_finishes_with(true, Some(json!([]))).await;
    assert_eq!(w.task(TASK).status, Status::Backlog);
    assert_eq!(w.latest(&wf).state, WorkflowRunState::Done);
}

// ---------- advance.test.ts ----------

#[tokio::test]
async fn the_agent_working_again_stops_the_run_and_its_steps() {
    let w = World::new();
    w.workable(Setup::default());
    let wf = w.review(review_graph());
    let thread = w.step_thread("rv", "Reviewer (Review) of X-1");
    let agent = w.step_agent(&thread);
    let run = w.run_by_hand(
        &wf,
        json!({
            "start": { "state": "done", "port": "done", "start": true },
            "changed": { "state": "done", "port": "yes" },
            "review": { "state": "running", "thread_id": thread, "after_run": "" },
        }),
        |_| {},
    );
    w.engine.supersede(TASK).await.unwrap();
    w.settle().await;
    let stopped = w.latest(&wf);
    assert_eq!(stopped.id, run.id);
    assert_eq!(stopped.state, WorkflowRunState::Stopped);
    assert_eq!(
        (
            st(&stopped, "review"),
            st(&stopped, "fix"),
            st(&stopped, "summary")
        ),
        (
            WorkflowNodeState::Stopped,
            WorkflowNodeState::Skipped,
            WorkflowNodeState::Skipped
        )
    );
    // Its late verdict and end don't count.
    let refused = w
        .engine
        .submit(&w.task(&thread), &agent.id, "pass", None, &[])
        .await;
    assert!(refused.is_err());
    w.ends(&agent, None).await;
    let stopped = w.latest(&wf);
    assert_eq!(
        (stopped.state, st(&stopped, "review")),
        (WorkflowRunState::Stopped, WorkflowNodeState::Stopped)
    );
    // A stopped run doesn't count as one that finished: the next one reviews (whose reviewer can't start here).
    w.set_task(TASK, "status = 'todo'");
    w.move_to("in_review").await;
    let again = w.latest(&wf);
    assert_ne!(again.id, run.id);
    assert_eq!(
        (port(&again, "changed").as_deref(), st(&again, "review")),
        (Some("yes"), WorkflowNodeState::Failed)
    );
    // The user's Stop stops a run going on, and then there's none.
    w.run_by_hand(
        &wf,
        json!({
            "start": { "state": "done", "port": "done", "start": true },
            "changed": { "state": "done", "port": "yes" },
            "review": { "state": "running" },
        }),
        |_| {},
    );
    assert!(w.engine.stop_task(TASK).await.unwrap());
    assert!(!w.engine.stop_task(TASK).await.unwrap());
    assert_eq!(w.latest(&wf).state, WorkflowRunState::Stopped);
}

#[tokio::test]
async fn a_restart_fails_the_steps_the_board_was_running_and_goes_on() {
    let w = World::new();
    w.workable(Setup::default());
    let wf = w.review(json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "manual" },
            { "id": "m", "kind": "set_status", "status": "todo" },
            { "id": "after", "kind": "set_status", "status": "backlog" },
            { "id": "if_failed", "kind": "set_status", "status": "needs_attention" },
        ],
        "edges": [
            { "from": "t", "port": "out", "to": "m" },
            { "from": "m", "port": "out", "to": "after" },
        ],
    }));
    w.run_by_hand(
        &wf,
        json!({ "t": { "state": "done", "port": "out", "start": true }, "m": { "state": "running" } }),
        |_| {},
    );
    w.engine.resume().await.unwrap();
    w.settle().await;
    let done = w.latest(&wf);
    assert_eq!(done.state, WorkflowRunState::Done);
    assert_eq!(
        (st(&done, "m"), port(&done, "m").as_deref()),
        (WorkflowNodeState::Failed, Some("failed"))
    );
    assert!(
        done.nodes["m"]
            .text
            .as_deref()
            .unwrap_or("")
            .contains("Interrupted")
    );
    assert_eq!(
        (st(&done, "after"), st(&done, "if_failed")),
        (WorkflowNodeState::Skipped, WorkflowNodeState::Skipped)
    );
    assert_eq!(
        w.task(TASK).status,
        Status::InReview,
        "the interrupted move isn't made"
    );
}

#[tokio::test]
async fn a_run_carries_its_rounds_and_the_wire_leaves_out_its_task_run() {
    let w = World::new();
    w.workable(Setup::default());
    let wf = w.review(json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "manual" },
            { "id": "m", "kind": "set_status", "status": "todo" },
        ],
        "edges": [{ "from": "t", "port": "out", "to": "m" }],
    }));
    let run = w.run(&wf).await;
    assert_eq!(run.workflow_name.as_deref(), Some("Review"));
    assert!(run.rounds.is_empty());
    let v = serde_json::to_value(&run).unwrap();
    assert!(v.get("task_run").is_none(), "task_run is the engine's");
    w.settle().await;
}

#[tokio::test]
async fn a_restart_fails_agent_steps_whose_agent_never_started_and_leaves_those_running() {
    let w = World::new();
    w.workable(Setup::default());
    let wf = w.review(json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "manual" },
            { "id": "a", "kind": "agent", "name": "A", "output": "text" },
            { "id": "b", "kind": "agent", "name": "B", "output": "text" },
            { "id": "c", "kind": "agent", "name": "C", "output": "text" },
        ],
        "edges": [
            { "from": "t", "port": "out", "to": "a" },
            { "from": "t", "port": "out", "to": "b" },
            { "from": "t", "port": "out", "to": "c" },
        ],
    }));
    let working = w.step_thread("working", "C (Review) of X-1");
    let idle = w.step_thread("idle", "B (Review) of X-1");
    let agent = w.step_agent(&working);
    w.run_by_hand(
        &wf,
        json!({
            "t": { "state": "done", "port": "out", "start": true },
            "a": { "state": "running" },
            "b": { "state": "running", "thread_id": idle, "after_run": "" },
            "c": { "state": "running", "thread_id": working, "after_run": "" },
        }),
        |_| {},
    );
    w.engine.resume().await.unwrap();
    w.settle().await;
    let r = w.latest(&wf);
    assert_eq!(
        r.state,
        WorkflowRunState::Running,
        "c's agent is still working"
    );
    assert_eq!(
        (st(&r, "a"), st(&r, "b"), st(&r, "c")),
        (
            WorkflowNodeState::Failed,
            WorkflowNodeState::Failed,
            WorkflowNodeState::Running
        )
    );
    assert!(
        r.nodes["a"]
            .text
            .as_deref()
            .unwrap_or("")
            .contains("Interrupted")
    );
    // Once c's agent is gone too (a second restart), the run ends.
    w.sql(&format!(
        "UPDATE runs SET status = 'exited' WHERE id = '{}'",
        agent.id
    ));
    w.engine.resume().await.unwrap();
    w.settle().await;
    let r = w.latest(&wf);
    assert_eq!(
        (r.state, st(&r, "c")),
        (WorkflowRunState::Done, WorkflowNodeState::Failed)
    );
}

#[tokio::test]
async fn a_workflow_that_moves_a_task_from_column_to_column_and_back_stops_after_a_few_runs() {
    let w = World::new();
    w.workable(Setup {
        status: Some("backlog"),
        ..Default::default()
    });
    let wf = w.review(json!({
        "nodes": [
            { "id": "review", "kind": "column", "status": "in_review" },
            { "id": "todo", "kind": "column", "status": "todo" },
        ],
        "edges": [
            { "from": "review", "port": "done", "to": "todo" },
            { "from": "todo", "port": "done", "to": "review" },
        ],
    }));
    let warned = |w: &World| {
        w.notices(TASK)
            .iter()
            .filter(|n| n.contains("times in a row") && n.contains("moved the task"))
            .count()
    };
    w.move_to("in_review").await;
    assert_eq!(warned(&w), 1, "it says why it stopped");
    let chain = huntaway_flow::workflows::engine::MAX_CHAIN as usize;
    assert_eq!(
        w.runs_of(&wf).len(),
        chain,
        "runs in a row, counting the first"
    );
    assert_eq!(w.latest(&wf).state, WorkflowRunState::Done);
    // Moving the task by hand starts a chain of its own.
    let next = if w.task(TASK).status == Status::Todo {
        "in_review"
    } else {
        "todo"
    };
    w.move_to(next).await;
    assert_eq!(w.runs_of(&wf).len(), 2 * chain);
    assert_eq!(warned(&w), 2);
}

// ---------- agentSteps.test.ts ----------

fn running(thread: &str) -> Value {
    json!({ "state": "running", "thread_id": thread, "after_run": "" })
}

fn thread_of(run: &RunState, id: &str) -> String {
    run.nodes[id].thread_id.clone().expect("a thread")
}

#[tokio::test]
async fn a_review_workflow_sends_its_issues_then_summarises_once_it_passes() {
    let w = World::new();
    let dir = w.workable(Setup::default());
    let wf = w.review(review_graph());
    let head = git(&dir, &["rev-parse", "HEAD"]);
    let by_hand = |w: &World, nodes: Value, over: &dyn Fn(&mut RunState)| {
        let task_run =
            w.db.read(|c| huntaway_store::rows::review::latest_run(c, TASK))
                .unwrap();
        let mut all = json!({
            "start": { "state": "done", "port": "done", "start": true },
            "changed": { "state": "done", "port": "yes" },
        });
        for (k, v) in nodes.as_object().unwrap() {
            all[k] = v.clone();
        }
        let head = head.clone();
        w.run_by_hand(&wf, all, |r| {
            r.source = WorkflowRunSource::Status;
            r.head = Some(head);
            r.task_run = task_run;
            over(r);
        })
    };

    // Round 1: the review starts in a thread of the task's own, with its prompt.
    let run = w.run(&wf).await;
    assert_eq!(
        (
            run.nodes["changed"].port.as_deref(),
            run.nodes["review"].state
        ),
        (Some("yes"), WorkflowNodeState::Running)
    );
    let reviewer = run.nodes["review"].thread_id.clone().unwrap();
    let thread = w.task(&reviewer);
    assert_eq!(
        (thread.kind, thread.task_type, thread.parent_id.as_deref()),
        (
            huntaway_protocol::contracts::TaskKind::Review,
            Some(huntaway_protocol::contracts::TaskType::Workflow),
            Some(TASK)
        )
    );
    let asked = w.last_sent(&reviewer);
    assert!(
        asked.contains("You are \"Reviewer\", a step of the workflow \"Review\", for task X-1")
            && asked.contains("call `submit_review` once"),
        "{asked}"
    );
    // Its agent can't start here: the step failed.
    w.settle().await;
    assert_eq!(st(&w.latest(&wf), "review"), WorkflowNodeState::Failed);

    // The review (by hand) finds an issue, which goes to the task's agent.
    let first = by_hand(&w, json!({ "review": running(&reviewer) }), &|_| {});
    let agent = w.step_agent(&reviewer);
    w.submit(
        &reviewer,
        &agent,
        "needs_fixes",
        Some("One bug."),
        &["the bug"],
    )
    .await;
    w.ends(&agent, None).await;
    let done = w.latest(&wf);
    assert_eq!(
        (
            done.id.clone(),
            done.state,
            port(&done, "fix"),
            st(&done, "summary"),
            done.rounds.get("fix").copied()
        ),
        (
            first.id.clone(),
            WorkflowRunState::Done,
            Some("sent".into()),
            WorkflowNodeState::Skipped,
            Some(1)
        )
    );
    let fixes = w.last_sent(TASK);
    assert!(
        fixes.contains("The workflow \"Review\" found a serious issue")
            && fixes.contains("1. the bug"),
        "{fixes}"
    );

    // The agent's run (which the send started) ended: round 2, as the task enters In review again.
    w.set_task(TASK, "status = 'todo', running = 0");
    w.move_to("in_review").await;
    let done = w.latest(&wf);
    assert_eq!(
        (done.source, port(&done, "changed").as_deref()),
        (WorkflowRunSource::Status, Some("yes")),
        "the agent worked since, so it changed"
    );
    assert_eq!(
        thread_of(&done, "review"),
        reviewer,
        "the step keeps its thread"
    );
    let asked = w.last_sent(&reviewer);
    assert!(
        asked.contains("Check that they're fixed:\n\n- the bug"),
        "{asked}"
    );
    // It finds the issue again, and with no rounds left the task is left for the user.
    by_hand(&w, json!({ "review": running(&reviewer) }), &|r| {
        r.rounds.insert("fix".into(), 1);
    });
    let agent = w.step_agent(&reviewer);
    w.submit(&reviewer, &agent, "needs_fixes", None, &["the bug"])
        .await;
    w.ends(&agent, None).await;
    assert_eq!(port(&w.latest(&wf), "fix").as_deref(), Some("exhausted"));
    let t = w.task(TASK);
    assert_eq!(t.status, Status::NeedsAttention);
    assert!(
        t.attention_reason
            .unwrap_or_default()
            .contains("after a round of fixes")
    );

    // Run by hand, with fresh rounds: it passes, and the summary is written.
    w.set_task(TASK, "status = 'in_review'");
    let run = w.run(&wf).await;
    assert!(run.rounds.is_empty());
    w.settle().await;
    by_hand(&w, json!({ "review": running(&reviewer) }), &|r| {
        r.source = WorkflowRunSource::Manual
    });
    let agent = w.step_agent(&reviewer);
    w.submit(&reviewer, &agent, "pass", Some("Good."), &[])
        .await;
    w.ends(&agent, None).await;
    let summarizer = thread_of(&w.latest(&wf), "summary");
    let asked = w.last_sent(&summarizer);
    assert!(
        asked.contains("Summarise X-1.")
            && asked.contains("The step \"Reviewer\" before you said:\n\n> Good.")
            && !asked.contains("submit_review"),
        "{asked}"
    );
    // The summary (by hand) can't submit a verdict: it writes its output.
    by_hand(
        &w,
        json!({
            "review": { "state": "done", "port": "pass", "verdict": "pass", "text": "Good." },
            "summary": running(&summarizer),
        }),
        &|_| {},
    );
    let writer = w.step_agent(&summarizer);
    let refused = w
        .engine
        .submit(&w.task(&summarizer), &writer.id, "pass", None, &[])
        .await
        .unwrap_err();
    assert!(refused.text().contains("reports with its last message"));
    w.ends(&writer, Some("It fixes the thing.")).await;
    let done = w.latest(&wf);
    assert_eq!(done.state, WorkflowRunState::Done);
    assert_eq!(
        done.nodes["summary"].text.as_deref(),
        Some("It fixes the thing.")
    );
    assert_eq!(done.nodes["review"].text.as_deref(), Some("Good."));
    assert_eq!(st(&done, "fix"), WorkflowNodeState::Skipped);

    // Nothing changed since: entering In review again doesn't review it again.
    w.set_task(TASK, "status = 'todo', running = 0");
    w.move_to("in_review").await;
    let done = w.latest(&wf);
    assert_eq!(
        (
            done.state,
            port(&done, "changed").as_deref(),
            st(&done, "review")
        ),
        (
            WorkflowRunState::Done,
            Some("no"),
            WorkflowNodeState::Skipped
        )
    );
}

#[tokio::test]
async fn an_agent_step_gets_only_the_output_of_the_steps_before_it() {
    let g = read_graph(&json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "manual" },
            { "id": "a", "kind": "agent", "name": "A" },
            { "id": "side", "kind": "agent", "name": "Aside" },
            { "id": "c", "kind": "condition", "check": "has_pr" },
            { "id": "b", "kind": "agent", "name": "B" },
        ],
        "edges": [
            { "from": "t", "port": "out", "to": "a" },
            { "from": "t", "port": "out", "to": "side" },
            { "from": "a", "port": "done", "to": "c" },
            { "from": "c", "port": "no", "to": "b" },
        ],
    }))
    .unwrap();
    let ids: Vec<&str> = huntaway_flow::workflows::graph::upstream(&g, "b")
        .iter()
        .map(|n| n.id.as_str())
        .collect();
    assert_eq!(ids, ["a"]);

    let w = World::new();
    w.workable(Setup::default());
    let wf = w.review(json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "manual" },
            { "id": "summary", "kind": "agent", "name": "Summary", "prompt": "Summarise it." },
            { "id": "post", "kind": "agent", "name": "Post", "prompt": "Turn it into a post.", "skills": ["tldr"], "input_only": true, "disabled_mcp_servers": ["docs"] },
        ],
        "edges": [
            { "from": "t", "port": "out", "to": "summary" },
            { "from": "summary", "port": "done", "to": "post" },
        ],
    }));
    let run = w.run(&wf).await;
    let summary = run.nodes["summary"].thread_id.clone().unwrap();
    assert!(
        w.last_sent(&summary)
            .contains("checked out in your working directory")
    );
    w.settle().await;
    w.run_by_hand(
        &wf,
        json!({ "t": { "state": "done", "port": "out", "start": true }, "summary": running(&summary) }),
        |_| {},
    );
    let agent = w.step_agent(&summary);
    w.ends(&agent, Some("It fixes the thing.")).await;
    let post = thread_of(&w.latest(&wf), "post");
    let asked = w.last_sent(&post);
    assert!(
        asked.contains("The step \"Summary\" before you said:\n\n> It fixes the thing."),
        "{asked}"
    );
    assert!(
        asked.contains("Turn it into a post.") && asked.contains("`/tldr`"),
        "{asked}"
    );
    assert!(
        !asked.contains("checked out in your working directory")
            && !asked.contains("Make it work."),
        "an input-only step isn't told about the work"
    );
    let off = |thread: &str| -> String {
        w.db.read(|c| -> rusqlite::Result<String> {
            use rusqlite::OptionalExtension;
            Ok(c.query_row(
                "SELECT disabled_mcp_servers FROM thread_tools WHERE task_id = ?1",
                [thread],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_else(|| "[]".into()))
        })
        .unwrap()
    };
    assert_eq!(
        (off(&post), off(&summary)),
        ("[\"docs\"]".into(), "[]".into())
    );
}

fn keeping(keep: bool) -> Value {
    json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "manual" },
            { "id": "review", "kind": "agent", "name": "Reviewer", "output": "text", "keep_conversation": keep },
        ],
        "edges": [{ "from": "t", "port": "out", "to": "review" }],
    })
}

#[tokio::test]
async fn an_agent_step_can_keep_its_conversation_from_one_run_to_the_next() {
    let w = World::new();
    w.workable(Setup::default());
    let wf = w.review(keeping(true));
    let run = w.run(&wf).await;
    let thread = run.nodes["review"].thread_id.clone().unwrap();
    assert!(
        !w.last_sent(&thread)
            .contains("goes on from your conversation")
    );
    w.settle().await;
    w.set_task(&thread, "session_id = 's1'");
    w.run_by_hand(
        &wf,
        json!({ "t": { "state": "done", "port": "out", "start": true }, "review": running(&thread) }),
        |_| {},
    );
    let agent = w.step_agent(&thread);
    w.ends(&agent, Some("Looks fine.")).await;
    assert_eq!(
        w.latest(&wf).nodes["review"].text.as_deref(),
        Some("Looks fine.")
    );
    let run = w.run(&wf).await;
    assert_eq!(
        run.nodes["review"].thread_id.as_deref(),
        Some(thread.as_str())
    );
    assert_eq!(w.task(&thread).session_id.as_deref(), Some("s1"));
    assert!(
        w.last_sent(&thread)
            .contains("This goes on from your conversation the last time this step ran")
    );
    w.settle().await;
    // Without it, each run is a fresh conversation.
    w.update(&wf, Some(keeping(false)), None).await;
    let run = w.run(&wf).await;
    assert_eq!(
        run.nodes["review"].thread_id.as_deref(),
        Some(thread.as_str())
    );
    assert_eq!(w.task(&thread).session_id, None, "a fresh conversation");
    assert!(
        !w.last_sent(&thread)
            .contains("goes on from your conversation")
    );
}

// ---------- splits.test.ts ----------

fn ab_graph(split: Value, paths: usize) -> Value {
    let mut ab = json!({ "id": "ab", "kind": "split" });
    for (k, x) in split.as_object().unwrap() {
        ab[k] = x.clone();
    }
    let mut nodes = vec![json!({ "id": "t", "kind": "trigger", "on": "manual" }), ab];
    let mut edges = vec![json!({ "from": "t", "port": "out", "to": "ab" })];
    for p in "abcdefgh"[..paths].chars() {
        nodes.push(json!({ "id": format!("on_{p}"), "kind": "condition", "check": "has_pr" }));
        edges.push(json!({ "from": "ab", "port": p.to_string(), "to": format!("on_{p}") }));
    }
    json!({ "nodes": nodes, "edges": edges })
}

#[tokio::test]
async fn an_ab_test_takes_a_path_by_weight_and_keeps_the_task_on_it() {
    let w = World::new();
    w.workable(Setup::default());
    let wf = w.review(ab_graph(json!({ "weights": [25, 75] }), 2));
    let dice = Arc::new(Mutex::new(0.0f64));
    let d = dice.clone();
    w.engine.set_random(move || *d.lock().unwrap());
    let run = |x: f64| {
        *dice.lock().unwrap() = x;
        w.run(&wf)
    };
    let r = run(0.3).await;
    assert_eq!(
        (
            r.state,
            r.nodes["ab"].port.as_deref(),
            r.nodes["ab"].text.as_deref()
        ),
        (WorkflowRunState::Done, Some("b"), Some("B"))
    );
    assert_eq!(
        (r.nodes["on_a"].state, r.nodes["on_b"].state),
        (WorkflowNodeState::Skipped, WorkflowNodeState::Done)
    );
    assert!(
        w.notices(TASK)
            .iter()
            .any(|t| t.contains("took path B of its A/B test ab (75% likely)")),
        "it says which path it took"
    );
    assert_eq!(run(0.1).await.nodes["ab"].port.as_deref(), Some("b"));
    w.update(&wf, Some(ab_graph(json!({ "weights": [25, 0] }), 2)), None)
        .await;
    assert_eq!(run(0.99).await.nodes["ab"].port.as_deref(), Some("a"));
    w.update(
        &wf,
        Some(ab_graph(
            json!({ "weights": [50, 50], "each_run": true }),
            2,
        )),
        None,
    )
    .await;
    assert_eq!(run(0.7).await.nodes["ab"].port.as_deref(), Some("b"));
    assert_eq!(run(0.2).await.nodes["ab"].port.as_deref(), Some("a"));
    w.update(
        &wf,
        Some(ab_graph(
            json!({ "weights": [10, 0, 10], "each_run": true }),
            3,
        )),
        None,
    )
    .await;
    assert_eq!(run(0.999).await.nodes["ab"].port.as_deref(), Some("c"));
    assert_eq!(run(0.5).await.nodes["ab"].port.as_deref(), Some("c"));
}

// ---------- values.test.ts ----------

fn wired(next: bool) -> Value {
    let mut edges = vec![
        json!({ "from": "work", "port": "done", "to": "review" }),
        json!({ "from": "review", "port": "done", "to": "reviewer" }),
        json!({ "from": "task", "port": "title", "to": "compose", "input": "title" }),
        json!({ "from": "base", "port": "text", "to": "join", "input": "in1" }),
        json!({ "from": "rules", "port": "text", "to": "join", "input": "in2" }),
        json!({ "from": "plan", "port": "text", "to": "join", "input": "in3" }),
        json!({ "from": "planned", "port": "text", "to": "plan", "input": "yes" }),
        json!({ "from": "join", "port": "text", "to": "compose", "input": "body" }),
        json!({ "from": "reviewer", "port": "issues", "to": "compose", "input": "issues" }),
    ];
    if next {
        edges.push(json!({ "from": "work", "port": "next", "to": "compose", "input": "note" }));
    }
    edges.push(json!({ "from": "compose", "port": "text", "to": "work", "input": "prompt" }));
    json!({
        "nodes": [
            { "id": "work", "kind": "column", "status": "in_progress" },
            { "id": "review", "kind": "column", "status": "in_review" },
            { "id": "reviewer", "kind": "agent", "name": "Reviewer", "output": "verdict" },
            { "id": "task", "kind": "task" },
            { "id": "rules", "kind": "text", "text": "Rules for {{task.key}}." },
            { "id": "base", "kind": "project_prompt", "which": "start" },
            { "id": "plan", "kind": "switch", "check": "label", "value": "plan" },
            { "id": "planned", "kind": "text", "text": "Follow the plan." },
            { "id": "join", "kind": "join", "separator": "\\n", "count": 3 },
            { "id": "compose", "kind": "compose", "template": "# {{title}}\n\n{{body}}\n\nFix: {{issues}}{{note}}" },
        ],
        "edges": edges,
    })
}

#[tokio::test]
async fn a_prompt_built_from_wires_takes_the_task_the_last_review_and_the_note_where_its_put() {
    let w = World::new();
    w.workable(Setup::default());
    w.set_task(TASK, "labels = '[\"plan\"]'");
    let wf = w.review(wired(false));
    // The last review found an issue.
    w.run_by_hand(
        &wf,
        json!({
            "review": { "state": "done", "port": "done", "start": true },
            "reviewer": { "state": "done", "port": "issues", "issues": ["It crashes."] },
        }),
        |r| r.state = WorkflowRunState::Done,
    );
    let start = |w: &World| w.engine.start_instructions(&w.task(TASK)).unwrap();
    let note = "When you're done, end your turn with a summary of what you did. The board then moves the task to In review.";
    assert_eq!(
        start(&w).as_deref(),
        Some(format!("# Fix the thing\n\nStart working on this task.\nRules for X-1.\nFollow the plan.\n\nFix: 1. It crashes.{{{{note}}}}\n\n{note}").as_str())
    );
    // With `next` wired, the note is where it's put, and only there.
    w.update(&wf, Some(wired(true)), None).await;
    assert_eq!(
        start(&w).as_deref(),
        Some(format!("# Fix the thing\n\nStart working on this task.\nRules for X-1.\nFollow the plan.\n\nFix: 1. It crashes.{note}").as_str())
    );
    // Without the label, the switch gives its no, which isn't wired: that line goes.
    w.set_task(TASK, "labels = '[]'");
    assert!(!start(&w).unwrap_or_default().contains("Follow the plan."));
}

#[tokio::test]
async fn a_send_takes_its_wired_text() {
    let w = World::new();
    w.workable(Setup {
        task: vec![("session_id", "'sess'".into())],
        ..Default::default()
    });
    let wf = w.review(json!({
        "nodes": [
            { "id": "start", "kind": "trigger", "on": "manual" },
            { "id": "send", "kind": "send_to_task", "message": "unused", "max_rounds": 2 },
            { "id": "msg", "kind": "compose", "template": "Hello {{who}}, about {{task.key}}." },
            { "id": "who", "kind": "task" },
        ],
        "edges": [
            { "from": "start", "port": "out", "to": "send" },
            { "from": "who", "port": "title", "to": "msg", "input": "who" },
            { "from": "msg", "port": "text", "to": "send", "input": "message" },
        ],
    }));
    let run = w.run(&wf).await;
    let mut keys: Vec<&String> = run.nodes.keys().collect();
    keys.sort();
    assert_eq!(run.state, WorkflowRunState::Done);
    assert_eq!(keys, ["send", "start"]);
    assert_eq!(w.last_sent(TASK), "Hello Fix the thing, about X-1.");
    assert_eq!(port(&w.latest(&wf), "send").as_deref(), Some("sent"));
}

// ---------- reviewSettings.test.ts ----------

/// The reactor's `ProjectChanged` step: a project that starts using workflows has its reviews moved into one.
async fn use_workflows(w: &World, on: bool, more: &str) {
    let before =
        w.db.read(|c| huntaway_store::rows::project::get(c, PROJECT))
            .unwrap()
            .unwrap();
    w.set_project(&format!("use_workflows = {}{more}", on as i64));
    let after =
        w.db.read(|c| huntaway_store::rows::project::get(c, PROJECT))
            .unwrap()
            .unwrap();
    if after.use_workflows && !before.use_workflows {
        w.workflows.move_review_settings(&after).unwrap();
    }
    w.settle().await;
}

fn own(w: &World) -> Vec<Workflow> {
    w.workflows.list(PROJECT).unwrap()
}

fn agent_of<'a>(wf: &'a Workflow, id: &str) -> &'a huntaway_protocol::contracts::AgentNode {
    match wf.graph.nodes.iter().find(|n| n.id() == id) {
        Some(huntaway_protocol::contracts::WorkflowNode::Agent(a)) => a,
        _ => panic!("not an agent step: {id}"),
    }
}

#[tokio::test]
async fn turning_use_workflows_on_moves_the_review_tabs_reviews_into_a_workflow() {
    let w = World::new();
    w.workable(Setup {
        project: vec![("use_workflows", "0".into())],
        ..Default::default()
    });
    w.sql(&format!(
        "INSERT INTO agent_configs (id, name, config_dir, agent, created_at) VALUES ('cfg', 'Other', '/other', 'claude', '{AT}');
         UPDATE profiles SET claude_config_ids = '[\"cfg\"]', summarizers = {} WHERE id = 'p';",
        quote(&json!([{ "claude_config_id": null, "model": "haiku", "effort": null, "name": "Short", "skills": ["brief"] }]).to_string())
    ));
    w.set_project(&format!(
        "auto_review = 1, auto_summary = 1, review_rounds = 3, reviewers = {}",
        quote(
            &json!([
                { "claude_config_id": "cfg", "model": null, "effort": "high", "prompt": "Look for races." },
                { "claude_config_id": "gone", "model": "opus", "effort": null },
            ])
            .to_string()
        )
    ));
    use_workflows(&w, true, "").await;
    let all = own(&w);
    assert_eq!(all.len(), 1);
    let wf = &all[0];
    assert_eq!(
        (wf.name.as_str(), wf.enabled),
        ("Review and summarise", true)
    );
    let v = serde_json::to_value(&wf.graph).unwrap();
    let node = |id: &str| -> Value {
        v["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == id)
            .cloned()
            .unwrap()
    };
    assert_eq!(
        (
            node("start")["kind"].clone(),
            node("start")["status"].clone()
        ),
        (json!("column"), json!("in_review"))
    );
    assert_eq!(node("changed")["check"], json!("changed"));
    let r1 = agent_of(wf, "reviewer1");
    assert_eq!(
        (
            r1.claude_config_id.as_deref(),
            r1.effort.as_deref(),
            r1.prompt.as_str()
        ),
        (Some("cfg"), Some("high"), "Look for races.")
    );
    assert_eq!(
        r1.output,
        huntaway_protocol::contracts::WorkflowOutput::Verdict
    );
    let r2 = agent_of(wf, "reviewer2");
    assert_eq!(
        (r2.claude_config_id.as_deref(), r2.model.as_deref()),
        (None, Some("opus"))
    );
    assert_eq!(node("fix")["max_rounds"], json!(3));
    let s = agent_of(wf, "summary");
    assert_eq!(
        (
            s.name.as_str(),
            s.model.as_deref(),
            s.skills.clone(),
            s.join
        ),
        (
            "Short",
            Some("haiku"),
            Some(vec!["brief".to_owned()]),
            Some(huntaway_protocol::contracts::WorkflowJoin::All)
        )
    );
    let has = |from: &str, p: &str, to: &str| {
        wf.graph
            .edges
            .iter()
            .any(|e| e.from == from && e.port == p && e.to == to)
    };
    assert!(
        has("start", "done", "changed")
            && has("changed", "yes", "reviewer1")
            && has("changed", "yes", "reviewer2")
    );
    assert!(has("reviewer1", "issues", "fix") && has("reviewer2", "pass", "summary"));
    // It has one: off and on again moves nothing more.
    use_workflows(&w, false, "").await;
    use_workflows(&w, true, "").await;
    assert_eq!(own(&w).len(), 1);
    // Nor with the automatic reviews off.
    use_workflows(&w, false, ", auto_review = 0").await;
    w.workflows.delete(&wf.id).await.unwrap();
    use_workflows(&w, true, "").await;
    assert_eq!(own(&w).len(), 0);
    // Without summaries, it's only the review.
    use_workflows(
        &w,
        false,
        ", auto_review = 1, auto_summary = 0, reviewers = '[]'",
    )
    .await;
    use_workflows(&w, true, "").await;
    let r = own(&w);
    assert_eq!(r[0].name, "Review");
    let mut ids: Vec<&str> = r[0].graph.nodes.iter().map(|n| n.id()).collect();
    ids.sort();
    assert_eq!(ids, ["changed", "fix", "reviewer", "start"]);
}

#[tokio::test]
async fn moving_reviews_keeps_what_an_agent_step_can_have() {
    let w = World::new();
    w.workable(Setup {
        project: vec![("use_workflows", "0".into())],
        ..Default::default()
    });
    let skills: Vec<String> = (1..=12).map(|i| format!("/skill{i}")).collect();
    w.set_project(&format!(
        "auto_review = 1, auto_summary = 0, reviewers = {}",
        quote(
            &json!([{ "claude_config_id": null, "model": "--dangerous flag", "effort": "turbo", "skills": skills, "prompt": "é".repeat(15_000) }])
                .to_string()
        )
    ));
    use_workflows(&w, true, "").await;
    let all = own(&w);
    let r = agent_of(&all[0], "reviewer");
    let want: Vec<String> = skills[..10].iter().map(|s| s[1..].to_owned()).collect();
    assert_eq!(r.skills.clone(), Some(want));
    assert_eq!((r.effort.as_deref(), r.model.as_deref()), (None, None));
    assert!(r.prompt.len() <= 20_000 && r.prompt.chars().count() == 10_000);
}

// ---------- columns.test.ts ----------

/// A whole task's way across the board, as column nodes: work, a pull request, review, merge.
fn lifecycle(work: Value) -> Value {
    let mut w = json!({ "id": "work", "kind": "column", "status": "in_progress", "prompt": "Build {{task.title}}." });
    for (k, x) in work.as_object().unwrap() {
        w[k] = x.clone();
    }
    json!({
        "nodes": [
            w,
            { "id": "pr", "kind": "open_pr" },
            { "id": "review", "kind": "column", "status": "in_review" },
            { "id": "reviewer", "kind": "agent", "name": "Reviewer", "output": "verdict" },
            { "id": "merge", "kind": "column", "status": "ready_for_merge", "prompt": "Squash it into {{task.key}}." },
        ],
        "edges": [
            { "from": "work", "port": "done", "to": "pr" },
            { "from": "pr", "port": "opened", "to": "review" },
            { "from": "pr", "port": "exists", "to": "review" },
            { "from": "review", "port": "done", "to": "reviewer" },
            { "from": "reviewer", "port": "issues", "to": "work" },
            { "from": "reviewer", "port": "pass", "to": "merge" },
        ],
    })
}

fn sess() -> Setup {
    Setup {
        status: Some("todo"),
        task: vec![("session_id", "'sess'".into())],
        ..Default::default()
    }
}

#[tokio::test]
async fn an_edge_into_a_column_moves_the_task_and_the_next_run_starts_from_there() {
    let w = World::new();
    w.workable(Setup {
        status: Some("backlog"),
        ..Default::default()
    });
    let wf = w.review(json!({
        "nodes": [
            { "id": "todo", "kind": "column", "status": "todo" },
            { "id": "review", "kind": "column", "status": "in_review" },
            { "id": "has_pr", "kind": "condition", "check": "has_pr" },
        ],
        "edges": [
            { "from": "todo", "port": "done", "to": "review" },
            { "from": "review", "port": "done", "to": "has_pr" },
        ],
    }));
    w.move_to("todo").await;
    assert_eq!(w.task(TASK).status, Status::InReview);
    let runs = w.runs_of(&wf);
    assert_eq!(runs.len(), 2);
    let (second, first) = (&runs[0], &runs[1]);
    assert_eq!(first.nodes["todo"].start, Some(true));
    assert_eq!(
        (
            st(first, "review"),
            port(first, "review"),
            st(first, "has_pr")
        ),
        (WorkflowNodeState::Done, None, WorkflowNodeState::Skipped)
    );
    assert_eq!(
        (
            second.nodes["review"].start,
            port(second, "has_pr").as_deref(),
            st(second, "todo")
        ),
        (Some(true), Some("no"), WorkflowNodeState::Skipped)
    );
    assert_eq!(
        (first.state, second.state),
        (WorkflowRunState::Done, WorkflowRunState::Done)
    );
}

#[tokio::test]
async fn a_columns_prompt_is_the_start_prompt_and_says_what_the_board_does_next() {
    // Through the reader the engine registered with the board (`engine.facts`), as the prompts read it.
    let w = World::new();
    w.workable(Setup::default());
    let facts = w.areas.workflow_facts().expect("the engine's reader");
    let t = w.task(TASK);
    assert_eq!(facts.start_instructions(&t), None);
    let first = w.prompts.start(TASK, "", vec![]).unwrap();
    assert!(!first.contains("Build Fix the thing."), "{first}");
    let wf = w.review(lifecycle(json!({})));
    let text = facts.start_instructions(&t).unwrap_or_default();
    assert!(text.starts_with("Build Fix the thing."), "{text}");
    assert!(text.contains("end your turn with a summary of what you did. The board then pushes your branch and opens its pull request"), "{text}");
    assert!(text.contains("and moves the task to In review."), "{text}");
    assert!(facts.board_opens_pr(&t), "the agent isn't told to open it");
    assert_eq!(
        facts.merge_instructions(&t).as_deref(),
        Some("Squash it into X-1.")
    );
    // The task's first prompt is the column's.
    let first = w.prompts.start(TASK, "", vec![]).unwrap();
    assert!(first.contains(&text), "{first}");
    // A blank prompt is the project's start prompt; waiting for finish_work says how.
    w.update(
        &wf,
        Some(lifecycle(json!({ "prompt": "", "done_when": "finish" }))),
        None,
    )
    .await;
    let blank = facts.start_instructions(&t).unwrap_or_default();
    assert!(
        blank.starts_with("Start working on this task.\n\nWhen the work you were asked for here is complete, call `finish_work`"),
        "{blank}"
    );
    // Off, it's the project's again.
    w.update(&wf, None, Some(false)).await;
    let t = w.task(TASK);
    assert_eq!(facts.start_instructions(&t), None);
    assert_eq!(facts.merge_instructions(&t), None);
    assert!(!facts.board_opens_pr(&t));
}

#[tokio::test]
async fn a_finish_work_column_needs_attention_when_the_agent_doesnt_say_its_work_is_done() {
    let w = World::new();
    w.workable(Setup {
        status: Some("in_progress"),
        ..Default::default()
    });
    let wf = w.review(json!({
        "nodes": [
            { "id": "work", "kind": "column", "status": "in_progress", "done_when": "finish" },
            { "id": "out", "kind": "column", "status": "backlog" },
        ],
        "edges": [{ "from": "work", "port": "done", "to": "out" }],
    }));
    w.agent_finishes(false).await;
    let t = w.task(TASK);
    assert_eq!(
        (t.status, t.attention_reason.as_deref()),
        (
            Status::NeedsAttention,
            Some(
                "The agent ended its turn without saying its work in In progress is done (with finish_work)"
            )
        )
    );
    assert!(w.runs_of(&wf).is_empty());
    w.agent_finishes(true).await;
    assert_eq!(w.task(TASK).status, Status::Backlog);
}

#[tokio::test]
async fn a_column_with_a_prompt_sends_it_and_waits_for_the_agents_work_there() {
    let w = World::new();
    w.workable(sess());
    let wf = w.review(json!({
        "nodes": [
            { "id": "ci", "kind": "column", "status": "in_review", "prompt": "Check the CI of {{branch}}." },
            { "id": "out", "kind": "column", "status": "backlog" },
        ],
        "edges": [{ "from": "ci", "port": "done", "to": "out" }],
    }));
    w.move_to("in_review").await;
    let waiting = w.latest(&wf);
    assert_eq!(
        (waiting.state, st(&waiting, "ci")),
        (WorkflowRunState::Running, WorkflowNodeState::Running)
    );
    assert_eq!(
        w.last_sent(TASK),
        "Check the CI of ia/x-1.\n\nWhen you're done, end your turn with a summary of what you did. The board then moves the task to Backlog."
    );
    assert_eq!(w.task(TASK).status, Status::NeedsAttention);
    // The agent's work is done: the run goes on from the column.
    w.agent_finishes(false).await;
    assert_eq!(w.task(TASK).status, Status::Backlog);
    let run = w.latest(&wf);
    assert_eq!(run.id, waiting.id);
    assert_eq!(
        (
            run.state,
            run.source,
            port(&run, "ci").as_deref(),
            st(&run, "out")
        ),
        (
            WorkflowRunState::Done,
            WorkflowRunSource::Finished,
            Some("done"),
            WorkflowNodeState::Done
        )
    );
    // Moved out of the column it waits at, it stops waiting.
    w.set_task(TASK, "status = 'todo'");
    w.move_to("in_review").await;
    let again = w.latest(&wf);
    assert_eq!(again.state, WorkflowRunState::Running);
    w.move_to("todo").await;
    let stopped = w.latest(&wf);
    assert_eq!(
        (stopped.id, stopped.state, stopped.detail.as_deref()),
        (
            again.id,
            WorkflowRunState::Stopped,
            Some("Stopped because the task left In review.")
        )
    );
}

#[tokio::test]
async fn a_column_whose_work_ends_with_nothing_after_it_goes_to_review_without_starting_again() {
    let w = World::new();
    w.workable(sess());
    let wf = w.review(json!({ "nodes": [{ "id": "ci", "kind": "column", "status": "in_review", "prompt": "Check the CI." }], "edges": [] }));
    w.move_to("in_review").await;
    assert_eq!(w.latest(&wf).state, WorkflowRunState::Running);
    w.agent_finishes(false).await;
    assert_eq!(w.task(TASK).status, Status::InReview);
    let runs: Vec<WorkflowRunState> = w.runs_of(&wf).iter().map(|r| r.state).collect();
    assert_eq!(runs, [WorkflowRunState::Done]);
    assert_eq!(
        w.sent(TASK)
            .iter()
            .filter(|m| m.starts_with("Check the CI."))
            .count(),
        1
    );
}

#[tokio::test]
async fn an_edge_into_in_progress_gives_the_agent_the_issues_found_or_the_columns_prompt() {
    let w = World::new();
    w.workable(Setup {
        task: vec![("session_id", "'sess'".into())],
        ..Default::default()
    });
    let wf = w.review(json!({
        "nodes": [
            { "id": "review", "kind": "column", "status": "in_review" },
            { "id": "has_pr", "kind": "condition", "check": "has_pr" },
            { "id": "work", "kind": "column", "status": "in_progress", "prompt": "Open a PR for {{task.key}} after all." },
        ],
        "edges": [
            { "from": "review", "port": "done", "to": "has_pr" },
            { "from": "has_pr", "port": "no", "to": "work" },
        ],
    }));
    let run = w.run(&wf).await;
    assert_eq!(
        (
            run.state,
            run.nodes["work"].state,
            run.rounds.get("work").copied()
        ),
        (WorkflowRunState::Done, WorkflowNodeState::Done, Some(1))
    );
    let message = w.last_sent(TASK);
    assert!(
        message.starts_with("Open a PR for X-1 after all."),
        "{message}"
    );
    w.settle().await;
    let t = w.task(TASK);
    assert_eq!(t.status, Status::NeedsAttention);
    let reason = t.attention_reason.unwrap_or_default();
    assert!(reason.starts_with("Run failed"), "{reason}");
}

#[tokio::test]
async fn a_column_with_nothing_after_it_runs_nothing_and_tabs_keep_each_steps_last_output() {
    let w = World::new();
    w.workable(Setup::default());
    let wf = w.review(json!({
        "nodes": [
            { "id": "review", "kind": "column", "status": "in_review" },
            { "id": "reviewer", "kind": "agent", "name": "Reviewer", "output": "verdict", "tab": "Review" },
            { "id": "attention", "kind": "column", "status": "needs_attention" },
        ],
        "edges": [
            { "from": "review", "port": "done", "to": "reviewer" },
            { "from": "reviewer", "port": "failed", "to": "attention" },
        ],
    }));
    w.move_to("needs_attention").await;
    assert!(w.runs_of(&wf).is_empty());
    let reviewed = w.run_by_hand(
        &wf,
        json!({
            "review": { "state": "done", "port": "done", "start": true },
            "reviewer": { "state": "done", "port": "pass", "text": "Looks good." },
        }),
        |r| {
            r.state = WorkflowRunState::Done;
            r.created_at = "2026-11-07T00:00:01.000Z".into();
        },
    );
    let skipped = w.run_by_hand(
        &wf,
        json!({
            "review": { "state": "done", "port": "done", "start": true },
            "reviewer": { "state": "skipped" },
        }),
        |r| {
            r.state = WorkflowRunState::Done;
            r.created_at = "2026-11-07T00:00:02.000Z".into();
        },
    );
    let latest: Vec<String> = w
        .engine
        .latest_runs(TASK)
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(latest, std::slice::from_ref(&skipped.id));
    let tabs: Vec<String> = w
        .engine
        .runs_of_task(TASK)
        .unwrap()
        .runs
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(tabs, [skipped.id, reviewed.id]);
}

#[tokio::test]
async fn rounds_of_review_and_fixes_through_in_progress_end_once_theyre_used_up() {
    let w = World::new();
    w.workable(sess());
    let wf = w.review(json!({
        "nodes": [
            { "id": "work", "kind": "column", "status": "in_progress" },
            { "id": "review", "kind": "column", "status": "in_review" },
            { "id": "changed", "kind": "condition", "check": "changed" },
            { "id": "has_pr", "kind": "condition", "check": "has_pr" },
            { "id": "fix", "kind": "send_to_task", "message": "Open its pull request.", "max_rounds": 1 },
        ],
        "edges": [
            { "from": "work", "port": "done", "to": "review" },
            { "from": "review", "port": "done", "to": "changed" },
            { "from": "changed", "port": "yes", "to": "has_pr" },
            { "from": "has_pr", "port": "no", "to": "fix" },
        ],
    }));
    w.move_to("in_review").await;
    let r1 = w.latest(&wf);
    assert_eq!(
        (port(&r1, "fix").as_deref(), r1.rounds.get("fix").copied()),
        (Some("sent"), Some(1))
    );
    w.agent_finishes(false).await;
    let runs = w.runs_of(&wf);
    assert_eq!(runs.len(), 3);
    let (r3, r2) = (&runs[0], &runs[1]);
    assert_eq!(
        (
            r2.source,
            r2.state,
            st(r2, "fix"),
            r2.rounds.get("fix").copied()
        ),
        (
            WorkflowRunSource::Finished,
            WorkflowRunState::Done,
            WorkflowNodeState::Skipped,
            Some(1)
        ),
        "the round is kept past In review"
    );
    assert_eq!(
        (
            r3.source,
            port(r3, "changed").as_deref(),
            port(r3, "fix").as_deref()
        ),
        (WorkflowRunSource::Status, Some("yes"), Some("exhausted"))
    );
    let t = w.task(TASK);
    assert_eq!(t.status, Status::NeedsAttention);
    assert!(
        t.attention_reason
            .unwrap_or_default()
            .contains("is out of rounds")
    );
}

#[tokio::test]
async fn finish_work_is_asked_of_the_runs_that_are_told_about_it() {
    let w = World::new();
    w.workable(Setup {
        status: Some("in_progress"),
        task: vec![("task_type", "'scratch'".into())],
        ..Default::default()
    });
    let wf = w.review(json!({
        "nodes": [
            { "id": "work", "kind": "column", "status": "in_progress", "done_when": "finish" },
            { "id": "pr", "kind": "open_pr" },
            { "id": "start", "kind": "trigger", "on": "manual" },
            { "id": "fix", "kind": "send_to_task", "message": "Fix the thing again.", "max_rounds": 2 },
        ],
        "edges": [
            { "from": "work", "port": "done", "to": "pr" },
            { "from": "start", "port": "out", "to": "fix" },
        ],
    }));
    // A scratch task isn't told to call finish_work, so it isn't held to it: the workflow takes it on (whose pull
    // request fails here, with no GitHub remote).
    w.agent_finishes(false).await;
    let t = w.task(TASK);
    assert_eq!(t.status, Status::NeedsAttention);
    let reason = t.attention_reason.unwrap_or_default();
    assert!(
        reason.starts_with("The workflow \"Review\" failed at Open a pull request"),
        "{reason}"
    );
    // A code task's fix message ends saying how to finish, as its start prompt did.
    w.set_task(
        TASK,
        "task_type = NULL, session_id = 'sess', status = 'in_review', attention_reason = NULL",
    );
    w.run(&wf).await;
    let message = w.last_sent(TASK);
    assert!(
        message.starts_with("Fix the thing again.\n\nWhen the work you were asked for here is complete, call `finish_work`"),
        "{message}"
    );
    assert!(message.contains("The board then pushes your branch and opens its pull request"));
    w.settle().await;
    assert!(w.engine.board_opens_pr(&w.task(TASK)).unwrap());
    w.set_task(TASK, "merging = 1");
    assert!(!w.engine.board_opens_pr(&w.task(TASK)).unwrap());
    w.set_task(TASK, "merging = 0, remerge = 1");
    assert!(!w.engine.board_opens_pr(&w.task(TASK)).unwrap());
}

#[tokio::test]
async fn a_line_back_into_in_progress_ends_in_needs_attention_once_its_rounds_are_used_up() {
    let w = World::new();
    w.workable(sess());
    let wf = w.review(json!({
        "nodes": [
            { "id": "work", "kind": "column", "status": "in_progress", "prompt": "Work on {{task.key}}." },
            { "id": "review", "kind": "column", "status": "in_review" },
            { "id": "c", "kind": "condition", "check": "has_pr" },
        ],
        "edges": [
            { "from": "work", "port": "done", "to": "review" },
            { "from": "review", "port": "done", "to": "c" },
            { "from": "c", "port": "no", "to": "work" },
        ],
    }));
    let rounds = huntaway_protocol::contracts::COLUMN_ROUNDS;
    w.move_to("in_review").await;
    let mut run = w.latest(&wf);
    for round in 1..=rounds {
        assert_eq!(
            (
                run.source,
                st(&run, "work"),
                run.rounds.get("work").copied()
            ),
            (
                WorkflowRunSource::Status,
                WorkflowNodeState::Done,
                Some(round)
            ),
            "round {round}"
        );
        let message = w.last_sent(TASK);
        assert!(message.starts_with("Work on X-1."), "{message}");
        w.agent_finishes(false).await;
        run = w.latest(&wf);
    }
    assert_eq!(st(&run, "work"), WorkflowNodeState::Failed);
    let t = w.task(TASK);
    assert_eq!(t.status, Status::NeedsAttention);
    assert!(
        t.attention_reason
            .unwrap_or_default()
            .contains(&format!("gave the agent its work {rounds} times in a row"))
    );
    assert_eq!(w.runs_of(&wf).len() as i64, 2 * rounds + 1, "no more runs");
    // A run that goes another way gives the rounds back.
    w.set_task(TASK, "pr_url = 'https://github.com/o/r/pull/1'");
    w.move_to("in_review").await;
    let run = w.latest(&wf);
    assert_eq!(
        (port(&run, "c").as_deref(), run.rounds.is_empty()),
        (Some("yes"), true)
    );
}

#[tokio::test]
async fn a_line_into_a_blank_in_progress_gives_a_started_task_the_start_prompt_again() {
    let w = World::new();
    w.workable(sess());
    w.set_project("start_prompt = 'Read the CONTRIBUTING file first.'");
    let wf = w.review(json!({
        "nodes": [
            { "id": "work", "kind": "column", "status": "in_progress" },
            { "id": "review", "kind": "column", "status": "in_review" },
            { "id": "c", "kind": "condition", "check": "has_pr" },
        ],
        "edges": [
            { "from": "work", "port": "done", "to": "review" },
            { "from": "review", "port": "done", "to": "c" },
            { "from": "c", "port": "no", "to": "work" },
        ],
    }));
    w.move_to("in_review").await;
    let run = w.latest(&wf);
    assert_eq!(
        (run.state, st(&run, "work"), run.rounds.get("work").copied()),
        (WorkflowRunState::Done, WorkflowNodeState::Done, Some(1))
    );
    let message = w.last_sent(TASK);
    assert!(
        message.starts_with("Read the CONTRIBUTING file first.\n\nWhen you're done"),
        "{message}"
    );
    assert!(message.contains("moves the task to In review"));
}

// ---------- merge.test.ts ----------

fn to_done() -> Value {
    json!({
        "nodes": [
            { "id": "merge", "kind": "column", "status": "ready_for_merge" },
            { "id": "done", "kind": "column", "status": "done" },
        ],
        "edges": [{ "from": "merge", "port": "done", "to": "done" }],
    })
}

fn four_columns(edges: Value) -> Value {
    json!({
        "nodes": [
            { "id": "review", "kind": "column", "status": "in_review" },
            { "id": "merge", "kind": "column", "status": "ready_for_merge" },
            { "id": "c", "kind": "condition", "check": "has_pr" },
            { "id": "done", "kind": "column", "status": "done" },
        ],
        "edges": edges,
    })
}

impl World {
    /// The agent of `id`, merging in Ready for merge, ends its run, having said it's merged with `finish_work` if
    /// `said` (`mergeEnds`): through `RunEnds`, which reads the workflows' `merges_to_done`.
    async fn merge_ends_of(&self, id: &str, said: bool) {
        self.set_task(id, "status = 'ready_for_merge', merging = 1, running = 1");
        let agent = self.agent(id, RunKind::Prompt);
        if said {
            self.sql(&format!(
                "UPDATE runs SET finished = 1 WHERE id = '{}'",
                agent.id
            ));
        }
        self.ends(&agent, None).await;
    }

    async fn merge_ends(&self, said: bool) {
        self.merge_ends_of(TASK, said).await;
    }
}

#[tokio::test]
async fn a_merge_goes_on_from_ready_for_merge() {
    let w = World::new();
    w.workable(Setup::default());
    let wf = w.review(json!({
        "nodes": [
            { "id": "merge", "kind": "column", "status": "ready_for_merge" },
            { "id": "c", "kind": "condition", "check": "has_pr" },
        ],
        "edges": [{ "from": "merge", "port": "done", "to": "c" }],
    }));
    let update = |patch: Value| {
        let patch: TaskPatch = serde_json::from_value(patch).unwrap();
        let areas = w.areas.clone();
        async move {
            areas
                .tasks_update(TASK, &patch, &Actor::User)
                .await
                .unwrap()
        }
    };
    // Moved to Done without being merged: nothing.
    update(json!({ "status": "done", "resolution": "wont_fix" })).await;
    w.settle().await;
    assert!(w.runs_of(&wf).is_empty());
    update(json!({ "status": "in_review" })).await;
    update(json!({ "status": "done", "resolution": "done" })).await;
    w.settle().await;
    let run = w.latest(&wf);
    assert_eq!(
        (run.source, run.state, port(&run, "c").as_deref()),
        (
            WorkflowRunSource::Merged,
            WorkflowRunState::Done,
            Some("no")
        )
    );
}

#[tokio::test]
async fn a_merge_the_agent_says_is_done_is_moved_to_done_by_the_workflow() {
    let w = World::new();
    w.workable(Setup::default());
    // Only Ready for merge's done, and what comes after it, go into Done.
    for edges in [
        json!([{ "from": "review", "port": "done", "to": "done" }]),
        json!([
            { "from": "review", "port": "done", "to": "c" },
            { "from": "c", "port": "yes", "to": "done" },
        ]),
        json!([
            { "from": "review", "port": "done", "to": "c" },
            { "from": "merge", "port": "done", "to": "c" },
            { "from": "c", "port": "no", "to": "done" },
        ]),
    ] {
        let refused = w
            .workflows
            .create(&NewWorkflow {
                project_id: PROJECT.into(),
                name: "Review".into(),
                graph: read_graph(&four_columns(edges)).unwrap(),
                enabled: Some(true),
            })
            .unwrap_err();
        assert!(
            refused.text().contains("only Ready for merge's done"),
            "{refused:?}"
        );
    }
    // Without a line into Done, the agent sets it done itself, as before.
    let wf = w.review(four_columns(
        json!([{ "from": "merge", "port": "done", "to": "c" }]),
    ));
    assert_eq!(w.engine.merge_finish(&w.task(TASK)).unwrap(), None);
    w.update(
        &wf,
        Some(four_columns(json!([
            { "from": "merge", "port": "done", "to": "c" },
            { "from": "c", "port": "no", "to": "done" },
        ]))),
        None,
    )
    .await;
    let finish = w
        .engine
        .merge_finish(&w.task(TASK))
        .unwrap()
        .unwrap_or_default();
    assert!(
        finish.starts_with("Once it is merged, call `finish_work`, then end your turn with a summary of what you did: the board then moves the task to Done."),
        "{finish}"
    );
    // It says so: out of the merge queue, and the workflow moves it to Done.
    w.merge_ends(true).await;
    let t = w.task(TASK);
    assert_eq!((t.status, t.merging), (Status::Done, false));
    assert!(huntaway_board::tasks::checks::merged(&t));
    let merged: Vec<WorkflowRunState> = w
        .runs_of(&wf)
        .iter()
        .filter(|r| r.source == WorkflowRunSource::Merged)
        .map(|r| r.state)
        .collect();
    assert_eq!(merged, [WorkflowRunState::Done], "once for the merge");
    // It doesn't: Needs attention, saying how it should have.
    w.set_task(TASK, "resolution = NULL, done_at = NULL");
    w.merge_ends(false).await;
    let t = w.task(TASK);
    assert_eq!(
        (t.status, t.attention_reason.as_deref()),
        (
            Status::NeedsAttention,
            Some("The agent finished without saying the task is merged (with finish_work)")
        )
    );
    // Run by hand on a task waiting to merge, the step into Done fails: only the run after a merge moves a task there.
    w.set_task(
        TASK,
        "status = 'ready_for_merge', merging = 1, attention_reason = NULL, resolution = NULL, done_at = NULL",
    );
    let by_hand = w.run(&wf).await;
    w.settle().await;
    let ran = w.latest(&wf);
    assert_eq!(ran.id, by_hand.id);
    assert_eq!(
        (st(&ran, "done"), ran.nodes["done"].text.as_deref()),
        (
            WorkflowNodeState::Failed,
            Some("only the run after a merge can move the task to Done")
        )
    );
    let t = w.task(TASK);
    assert_eq!((t.status, t.merging), (Status::ReadyForMerge, true));
    // With the workflow off, finish_work alone isn't a merge: the board's own merge wants the task set done.
    w.update(&wf, None, Some(false)).await;
    w.merge_ends(true).await;
    assert_eq!(
        w.task(TASK).attention_reason.as_deref(),
        Some("The agent finished without marking the task merged"),
        "without the workflow it's the board's merge"
    );
}

// The merge slot came free as the agent said its task was merged, before the workflow moved it to Done, so a task
// stacked on it, next in the queue, was told to merge onto the merged task's branch.
#[tokio::test]
async fn a_merge_its_workflow_moves_to_done_holds_the_slot_until_it_does() {
    let w = World::new();
    let dir = w.workable(Setup::default());
    w.review(to_done());
    let d = dir.display();
    w.sql(&format!(
        "INSERT INTO tasks (id, profile_id, project_id, number, title, description, status, use_worktree, worktree_state,
           worktree_path, branch, base_branch, start_from, merging, position, last_activity_at, created_at, updated_at)
         VALUES ('t2', 'p', '{PROJECT}', 2, 'Stacked on it', '', 'ready_for_merge', 1, 'ready', '{d}', 'ia/x-2', 'ia/x-1',
           '{{\"type\":\"task\",\"task_id\":\"{TASK}\"}}', 1, 1e9, '{AT}', '{AT}', '{AT}')"
    ));
    // A, merged but not moved yet, holds the slot: B isn't asked to merge until the workflow has moved A to Done, and
    // then merges where A went, as A is merged.
    w.merge_ends(true).await;
    assert_eq!(w.task(TASK).status, Status::Done);
    let asked = w.sent("t2");
    assert_eq!(asked.len(), 1, "{}", asked.join("\n---\n"));
    assert!(
        asked[0].contains("which is merged already, so merge it into `main`"),
        "{}",
        asked[0]
    );
    assert!(!asked[0].contains("isn't merged yet"), "{}", asked[0]);
}

// Any task in Ready for merge out of the queue held the merge slot, so one made straight in that column stopped every
// later merge in its project. Then: a workflow's Ready for merge prompt is the merge request's, with how to finish.
#[tokio::test]
async fn a_task_made_in_ready_for_merge_doesnt_hold_the_merge_slot() {
    let w = World::new();
    w.workable(Setup::default());
    let made: huntaway_protocol::contracts::NewTask = serde_json::from_value(
        json!({ "project_id": PROJECT, "title": "Made there", "status": "ready_for_merge" }),
    )
    .unwrap();
    let a = w.areas.tasks_create(&made, &Actor::User).await.unwrap();
    assert_eq!((a.status, a.merging), (Status::ReadyForMerge, false));
    // B queued to merge behind it: it's asked to merge.
    w.set_task(TASK, "status = 'ready_for_merge', merging = 1");
    w.merges.reconcile_lane(Some(PROJECT)).await;
    w.settle().await;
    let asked = w.sent(TASK).first().cloned().unwrap_or_default();
    assert!(
        asked.starts_with("The user moved this task to \"Ready for merge\""),
        "{asked}"
    );
    assert!(!asked.contains("call `finish_work`"), "{asked}");
    // A workflow's Ready for merge prompt is the request's, with how to say it's merged when it moves it to Done.
    w.review(json!({
        "nodes": [
            { "id": "merge", "kind": "column", "status": "ready_for_merge", "prompt": "Squash it into {{task.key}}." },
            { "id": "done", "kind": "column", "status": "done" },
        ],
        "edges": [{ "from": "merge", "port": "done", "to": "done" }],
    }));
    w.set_task(
        TASK,
        "status = 'in_review', merging = 0, running = 0, attention_reason = NULL",
    );
    w.set_task(TASK, "status = 'ready_for_merge', merging = 1");
    w.merges.reconcile_lane(Some(PROJECT)).await;
    w.settle().await;
    let asked = w.last_sent(TASK);
    assert!(asked.contains("Squash it into X-1."), "{asked}");
    assert!(
        asked.contains("Once it is merged, call `finish_work`"),
        "{asked}"
    );
}

#[tokio::test]
async fn a_merge_handed_to_its_workflow_is_picked_up_again_on_a_restart() {
    let w = World::new();
    w.workable(Setup::default());
    let wf = w.review(to_done());
    // As the end of the merge run leaves it: its run said it's merged, and it's out of the queue.
    let handed = |w: &World| {
        let agent = w.agent(TASK, RunKind::Prompt);
        w.sql(&format!(
            "UPDATE runs SET status = 'exited', finished = 1 WHERE id = '{}';
             UPDATE tasks SET status = 'ready_for_merge', merging = 0, running = 0, attention_reason = NULL,
               resolution = NULL, done_at = NULL WHERE id = '{TASK}'",
            agent.id
        ));
    };
    handed(&w);
    w.engine.resume().await.unwrap();
    w.settle().await;
    let t = w.task(TASK);
    assert_eq!(t.status, Status::Done);
    assert!(huntaway_board::tasks::checks::merged(&t));
    // With its workflow gone meanwhile, nothing would move it: it needs the user.
    w.workflows.delete(&wf.id).await.unwrap();
    handed(&w);
    w.engine.resume().await.unwrap();
    w.settle().await;
    let t = w.task(TASK);
    assert_eq!(
        (t.status, t.attention_reason.as_deref()),
        (
            Status::NeedsAttention,
            Some(
                "The agent said the task is merged, but no workflow that's on moves it to Done now"
            )
        )
    );
}

// ---------- pullRequests.test.ts ----------

/// rust/git's fake gh: `target/debug/fake-gh` beside this test's binary (a workspace build makes it), else built into
/// a target folder of its own (as tests/in_review.rs does).
fn fake_gh_bin() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let debug = exe.parent().and_then(Path::parent).unwrap().to_path_buf();
    let built = debug.join("fake-gh");
    if built.is_file() {
        return built;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let target = debug.parent().unwrap().join("flow-tests-gh");
    let ok = std::process::Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["build", "-q", "-p", "huntaway-git", "--bin", "fake-gh"])
        .env("CARGO_TARGET_DIR", &target)
        .current_dir(root)
        .status()
        .unwrap();
    assert!(ok.success(), "building fake-gh");
    target.join("debug/fake-gh")
}

/// A fake GitHub with o/r and no pull requests, a bare repository the task's `origin` pushes to over SSH, and the
/// World over both.
struct Remote {
    dir: TempDir,
    state: PathBuf,
}

impl Remote {
    fn new() -> (Remote, World) {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("github.json");
        std::fs::write(
            &state,
            json!({ "repos": { "o/r": { "pulls": [] } } }).to_string(),
        )
        .unwrap();
        let bin = dir.path().join("gh");
        huntaway_platform::proc::write_executable(
            &bin,
            format!(
                "#!/bin/sh\nHUNTAWAY_FAKE_GH_STATE='{}' exec '{}' \"$@\"\n",
                state.display(),
                fake_gh_bin().display()
            ),
        )
        .unwrap();
        let bare = dir.path().join("remote.git");
        git(
            dir.path(),
            &["init", "-q", "--bare", &bare.to_string_lossy()],
        );
        let ssh = dir.path().join("fake-ssh");
        huntaway_platform::proc::write_executable(
            &ssh,
            format!("#!/bin/sh\nexec git receive-pack '{}'\n", bare.display()),
        )
        .unwrap();
        let world = World::build(
            Some(bin.to_string_lossy().into_owned()),
            vec![
                (
                    "GIT_SSH_COMMAND".into(),
                    Some(ssh.to_string_lossy().into_owned()),
                ),
                ("GIT_SSH_VARIANT".into(), Some("ssh".into())),
            ],
        );
        (Remote { dir, state }, world)
    }

    fn pull(&self, n: i64) -> Value {
        let s: Value =
            serde_json::from_str(&std::fs::read_to_string(&self.state).unwrap()).unwrap();
        s["repos"]["o/r"]["pulls"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["number"] == n)
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn pushed(&self) -> String {
        git(
            &self.dir.path().join("remote.git"),
            &["rev-parse", "--verify", "refs/heads/ia/x-1"],
        )
    }
}

#[tokio::test]
async fn a_pull_request_step_pushes_the_branch_and_opens_it() {
    let (remote, w) = Remote::new();
    let dir = w.workable(Setup {
        status: Some("in_progress"),
        ..Default::default()
    });
    git(
        &dir,
        &[
            "remote",
            "add",
            "origin",
            "ssh://git@example.invalid/o/r.git",
        ],
    );
    // The agent's last message in the task's thread.
    let said_it = w.agent(TASK, RunKind::Prompt);
    w.output(&said_it, &[said("Fixed the thing.")]).await;
    w.sql(&format!(
        "UPDATE runs SET status = 'exited' WHERE id = '{}'",
        said_it.id
    ));
    let wf = w.review(json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "manual" },
            { "id": "pr", "kind": "open_pr", "title": "{{task.key}}: {{task.title}}", "draft": true },
            { "id": "m", "kind": "set_status", "status": "in_review" },
        ],
        "edges": [
            { "from": "t", "port": "out", "to": "pr" },
            { "from": "pr", "port": "opened", "to": "m" },
            { "from": "pr", "port": "exists", "to": "m" },
        ],
    }));
    w.engine
        .set_open_pr_target(Some(("origin".into(), "o/r".into())));
    let url = "https://github.com/o/r/pull/1";
    let first = w.run(&wf).await;
    let pr = &first.nodes["pr"];
    assert_eq!(
        (pr.state, pr.port.as_deref(), pr.text.as_deref()),
        (WorkflowNodeState::Done, Some("opened"), Some(url)),
        "{:?}",
        pr.text
    );
    let t = w.task(TASK);
    assert_eq!(
        (t.pr_url.as_deref(), t.status),
        (Some(url), Status::InReview)
    );
    let pull = remote.pull(1);
    assert_eq!(
        (
            pull["title"].clone(),
            pull["body"].clone(),
            pull["base"].clone(),
            pull["head"].clone(),
            pull["isDraft"].clone()
        ),
        (
            json!("X-1: Fix the thing"),
            json!("Fixed the thing."),
            json!("main"),
            json!("ia/x-1"),
            json!(true)
        ),
        "{pull}"
    );
    assert_eq!(remote.pushed().len(), 40);
    // Once it has one, the step finds it.
    assert_eq!(w.run(&wf).await.nodes["pr"].port.as_deref(), Some("exists"));
    // A branch without commits of its own has nothing to open one for.
    w.set_task(TASK, "pr_url = NULL, branch = 'main'");
    git(&dir, &["checkout", "-q", "main"]);
    let none = w.run(&wf).await.nodes["pr"].clone();
    assert_eq!(none.port.as_deref(), Some("failed"));
    assert!(
        none.text
            .unwrap_or_default()
            .contains("no commits of its own")
    );
    // Moved to Needs attention, the task says why.
    w.update(
        &wf,
        Some(json!({
            "nodes": [
                { "id": "t", "kind": "trigger", "on": "manual" },
                { "id": "pr", "kind": "open_pr" },
                { "id": "m", "kind": "set_status", "status": "needs_attention" },
            ],
            "edges": [
                { "from": "t", "port": "out", "to": "pr" },
                { "from": "pr", "port": "failed", "to": "m" },
            ],
        })),
        None,
    )
    .await;
    w.run(&wf).await;
    let flagged = w.task(TASK);
    assert_eq!(flagged.status, Status::NeedsAttention);
    let reason = flagged.attention_reason.unwrap_or_default();
    assert!(
        reason.starts_with("The workflow \"Review\" failed at Open a pull request: the task's branch has no commits"),
        "{reason}"
    );
}

#[tokio::test]
async fn a_task_without_a_worktree_goes_to_review_with_the_pull_request_preset() {
    let w = World::new();
    w.workable(Setup {
        status: Some("in_progress"),
        ..Default::default()
    });
    w.set_task(
        TASK,
        "worktree_path = NULL, worktree_state = 'none', branch = NULL",
    );
    let wf = w.review(json!({
        "nodes": [
            { "id": "start", "kind": "trigger", "on": "finished" },
            { "id": "commits", "kind": "condition", "check": "has_commits" },
            { "id": "pr", "kind": "open_pr" },
            { "id": "review", "kind": "set_status", "status": "in_review" },
            { "id": "attention", "kind": "set_status", "status": "needs_attention" },
        ],
        "edges": [
            { "from": "start", "port": "out", "to": "commits" },
            { "from": "commits", "port": "yes", "to": "pr" },
            { "from": "commits", "port": "no", "to": "review" },
            { "from": "pr", "port": "opened", "to": "review" },
            { "from": "pr", "port": "exists", "to": "review" },
            { "from": "pr", "port": "failed", "to": "attention" },
        ],
    }));
    w.agent_finishes(false).await;
    let t = w.task(TASK);
    let run = w
        .runs_of(&wf)
        .into_iter()
        .find(|r| r.source == WorkflowRunSource::Finished)
        .expect("the run its agent finishing started");
    assert_eq!(
        (port(&run, "commits").as_deref(), st(&run, "pr")),
        (Some("no"), WorkflowNodeState::Skipped)
    );
    assert_eq!((t.status, t.running), (Status::InReview, false));
}

// ---------- Workflows (check.test.ts leaves a column clashing with another workflow's to Workflows'; not in the
// TypeScript's tests: the rules of Workflows.ts) ----------

#[tokio::test]
async fn a_column_with_the_agents_work_belongs_to_one_workflow_thats_on() {
    let w = World::new();
    w.workable(Setup::default());
    let work = json!({
        "nodes": [
            { "id": "work", "kind": "column", "status": "in_progress" },
            { "id": "c", "kind": "condition", "check": "has_pr" },
        ],
        "edges": [{ "from": "work", "port": "done", "to": "c" }],
    });
    let first = w.review(work.clone());
    let clash = w
        .workflows
        .create(&NewWorkflow {
            project_id: PROJECT.into(),
            name: "Other".into(),
            graph: read_graph(&work).unwrap(),
            enabled: None,
        })
        .unwrap_err();
    let rpc = clash.to_rpc().unwrap();
    let v = serde_json::to_value(&rpc).unwrap();
    assert_eq!(v["_tag"], json!("Conflict"));
    assert_eq!(v["reason"], json!("in_use"));
    assert!(
        v["detail"]
            .as_str()
            .unwrap()
            .starts_with("the workflow \"Review\" has the column In progress already"),
        "{v}"
    );
    // Off, it can have it; turned on, it's refused.
    let second = w.make(work.clone(), "Other", false);
    let refused = w
        .workflows
        .update(
            &second.id,
            &WorkflowPatch {
                name: None,
                graph: None,
                enabled: Some(true),
            },
        )
        .await;
    assert!(refused.is_err());
    // A column where the agent doesn't work (In review, nothing to do there) is shared.
    let review = json!({
        "nodes": [
            { "id": "r", "kind": "column", "status": "in_review" },
            { "id": "c", "kind": "condition", "check": "has_pr" },
        ],
        "edges": [{ "from": "r", "port": "done", "to": "c" }],
    });
    w.make(review.clone(), "A", true);
    w.make(review, "B", true);
    // A name is 1 to 100 characters; a graph is checked.
    let bad_name = w
        .workflows
        .create(&NewWorkflow {
            project_id: PROJECT.into(),
            name: " ".into(),
            graph: read_graph(&work).unwrap(),
            enabled: Some(false),
        })
        .unwrap_err();
    let v = serde_json::to_value(bad_name.to_rpc().unwrap()).unwrap();
    assert_eq!(
        (v["_tag"].clone(), v["field"].clone()),
        (json!("Invalid"), json!("name"))
    );
    // Deleting the first frees its column.
    w.workflows.delete(&first.id).await.unwrap();
    w.update(&second, None, Some(true)).await;
    assert!(w.workflows.get(&first.id).is_err());
    assert_eq!(w.workflows.list(PROJECT).unwrap().len(), 3);
}

#[tokio::test]
async fn a_workflow_turned_off_stops_its_runs_waiting_at_a_column() {
    let w = World::new();
    w.workable(sess());
    let wf = w.review(json!({
        "nodes": [
            { "id": "ci", "kind": "column", "status": "in_review", "prompt": "Check the CI." },
            { "id": "out", "kind": "column", "status": "backlog" },
        ],
        "edges": [{ "from": "ci", "port": "done", "to": "out" }],
    }));
    w.move_to("in_review").await;
    assert_eq!(w.latest(&wf).state, WorkflowRunState::Running);
    w.update(&wf, None, Some(false)).await;
    let run = w.latest(&wf);
    assert_eq!(
        (run.state, run.detail.as_deref()),
        (
            WorkflowRunState::Stopped,
            Some("Stopped because the workflow was turned off.")
        )
    );
    // `workflows.stopRun` on a run that's over: not going.
    assert!(!w.engine.stop_run_by_user(&run.id).await.unwrap());
    assert!(w.engine.stop_run_by_user("nope").await.is_err());
}

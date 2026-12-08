//! Reviews and summaries on the board's services (apps/server/src/review/Reviews.test.ts): the cases of huntaway's
//! review/tests.test.ts, review/summary.test.ts and review/stats.test.ts that need a board. The board has no ia-shim,
//! so the runs a review or summary starts register (their prompts are in their threads) and then fail to launch, which
//! ends their parts as failed through the reactor; a reviewer's or summarizer's run that does its work is a scripted
//! agent on the thread (a run's row and folder, no process), its lines handed to `ClaudeOutput` as the follower hands
//! them and its end to `RunEnds`. The reactor is the test's own: the server's steps for these changes.
//!
//! Left out, as in the TypeScript: the old race hooks, the analytics report of the rows, the old database's backfills.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU16;
use std::sync::{Arc, Mutex};

use huntaway_agents::context_meter::ContextMeter;
use huntaway_agents::prompts::Prompts;
use huntaway_board::Areas;
use huntaway_flow::review::model::Submitted;
use huntaway_flow::review::repo as review_repo;
use huntaway_flow::review::reviews::{Reviews, outcome_of};
use huntaway_flow::review::summaries::Summaries;
use huntaway_flow::writes::FlowError;
use huntaway_git::board::{Board, DeleteRefused, Level, Reads, TaskColumns, TaskNotFound};
use huntaway_git::github_access::{BoxFut, NoGitHub};
use huntaway_git::{Git, TaskBase};
use huntaway_platform::changes::{Actor, Change, RunExitStatus};
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{
    ChangeSummary, Review, ReviewState, ReviewerRun, Status, SummaryState, Task, TaskKind,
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
use huntaway_runs::queue::Outgoing;
use huntaway_runs::recovery::Recovery;
use huntaway_runs::repo::RunRepo;
use huntaway_runs::requests::AgentRequests;
use huntaway_runs::run_hooks::RunHooks;
use huntaway_runs::service::{Runs, RunsParts};
use huntaway_runs::shim::{Shim, ShimConfig};
use huntaway_runs::{NewRun, Run, RunKind, RunPhase};
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::task::TaskRow;
use huntaway_threads::NoTaskEvents;
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::{Threads, UserMessageMeta};
use serde_json::{Value, json};
use tempfile::TempDir;

const AT: &str = "2026-11-12T00:00:00.000Z";
const BOOT: &str = "this-boot";
const TASK: &str = "t1";
const PROJECT: &str = "pr";

/// The git area's board, as far as these tests write through it.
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

/// What a test's start of a task's review is set up with.
#[derive(Default)]
struct Setup {
    /// The project's columns, as SQL (`auto_review = 0`).
    project: Vec<(&'static str, String)>,
    /// The branch has no commits of its own.
    elsewhere: bool,
    status: Option<&'static str>,
}

struct World {
    tmp: TempDir,
    db: Arc<Db>,
    areas: Arc<Areas>,
    threads: Arc<Threads>,
    readers: Arc<ThreadReaders>,
    runs: Arc<Runs>,
    run_repo: Arc<RunRepo>,
    dir: Arc<RunDir>,
    output: Arc<ClaudeOutput>,
    ends: Arc<RunEnds>,
    reviews: Arc<Reviews>,
    summaries: Arc<Summaries>,
    held: Held,
    scripted: Arc<Mutex<HashSet<String>>>,
    _reactor: tokio::task::JoinHandle<()>,
}

/// The ends of the runs the board launched, waiting for `settle`.
type Held = Arc<Mutex<Vec<Change>>>;

impl World {
    fn new(no_agents: bool) -> World {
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
        let agent_env: Vec<(String, Option<String>)> = vec![
            ("GIT_CONFIG_GLOBAL".into(), Some("/dev/null".into())),
            ("GIT_CONFIG_NOSYSTEM".into(), Some("1".into())),
        ];
        let base = Arc::new(TaskBase::new(
            Git::new(agent_env),
            Arc::new(NoGitHub),
            Reads::new(db.clone()),
            Arc::new(NoBoard),
            tmp.path().join("home").to_string_lossy().into_owned(),
            Some("/dev/null".into()),
        ));
        let meter = ContextMeter::new(db.clone(), readers.clone());
        let summaries = Arc::new(Summaries {
            areas: areas.clone(),
            runs: runs.clone(),
            facts: facts.clone(),
            base: base.clone(),
            threads: threads.clone(),
            readers: readers.clone(),
            meter: Some(meter.clone()),
        });
        let reviews = Arc::new(Reviews {
            areas: areas.clone(),
            runs: runs.clone(),
            facts,
            base,
            threads: threads.clone(),
            readers: readers.clone(),
            meter: Some(meter.clone()),
            summaries: summaries.clone(),
        });
        // The server's reactor's steps for these changes (lifecycle/reactor.rs).
        // A launch here fails at once (no ia-shim), sooner than a test can look at what came before it: the ends of
        // the runs the board launched are held until `settle` hands them on, as though their launches took a while.
        // The scripted agents' ends are the tests' own.
        let held: Held = Arc::new(Mutex::new(vec![]));
        let scripted: Arc<Mutex<HashSet<String>>> = Arc::default();
        let reactor = tokio::spawn({
            let (areas, ends, reviews) = (areas.clone(), ends.clone(), reviews.clone());
            let (held, scripted) = (held.clone(), scripted.clone());
            async move {
                loop {
                    let change = areas.changes.take().await;
                    if let Change::RunExited { run, .. } = &change
                        && !scripted.lock().unwrap().contains(run)
                    {
                        held.lock().unwrap().push(change);
                    } else {
                        react(&ends, &reviews, change).await;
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
            readers,
            runs,
            run_repo,
            dir,
            output,
            ends,
            reviews,
            summaries,
            held,
            scripted,
            _reactor: reactor,
        }
    }

    /// What a thread's last conversation left on its context meter.
    fn set_context(&self, id: &str) {
        self.set_task(
            id,
            r#"context = '{"tokens":9000,"max_tokens":200000,"compact_at":null,"model":null,"updated_at":"2026-11-12T00:00:00.000Z","detail_at":null}', context_detail = '{}'"#,
        );
        assert!(self.task(id).context.is_some());
    }

    /// The launches' ends held so far, handed to the reactor.
    fn release(&self) {
        let held: Vec<Change> = std::mem::take(&mut *self.held.lock().unwrap());
        for change in held {
            // Handed on this time.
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

    /// A task X-1 in project X (profile "p") whose worktree is a repository at a commit of its own on `ia/x` (branched
    /// from `main`), ready, in In review; with `elsewhere`, the branch is where `main` is.
    fn reviewable(&self, setup: Setup) -> PathBuf {
        let dir = self.tmp.path().join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&dir, &["checkout", "-q", "-b", "ia/x"]);
        if !setup.elsewhere {
            git(&dir, &["commit", "-q", "--allow-empty", "-m", "work"]);
        }
        let d = dir.display();
        let (mut cols, mut vals) = (String::new(), String::new());
        for (c, v) in &setup.project {
            cols += &format!(", {c}");
            vals += &format!(", {v}");
        }
        self.sql(&format!(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', '{AT}');
             INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, base_branch, created_at{cols})
               VALUES ('{PROJECT}', 'p', 'x', 'X', '{d}', '{d}/.s', '{d}/.w', 'main', '{AT}'{vals});
             INSERT INTO tasks (id, profile_id, project_id, number, title, status, use_worktree, worktree_state, worktree_path,
               branch, last_activity_at, created_at, updated_at)
             VALUES ('{TASK}', 'p', '{PROJECT}', 1, 'Fix it', '{}', 1, 'ready', '{d}', 'ia/x', '{AT}', '{AT}', '{AT}');",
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

    fn set_review(&self, review: Option<&Review>) {
        let v = match review {
            Some(r) => quote(&serde_json::to_string(r).unwrap()),
            None => "NULL".into(),
        };
        self.set_task(TASK, &format!("review = {v}"));
    }

    fn set_summaries(&self, all: &[ChangeSummary]) {
        self.set_task(
            TASK,
            &format!(
                "summaries = {}",
                quote(&serde_json::to_string(all).unwrap())
            ),
        );
    }

    fn task(&self, id: &str) -> Task {
        self.db
            .read(|c| huntaway_board::tasks::repo::get(c, id))
            .unwrap()
            .unwrap_or_else(|| panic!("task {id} is gone"))
    }

    fn review(&self) -> Option<Review> {
        self.task(TASK).review
    }

    fn summaries_of(&self) -> Vec<ChangeSummary> {
        self.task(TASK).summaries
    }

    /// Review threads (of type `kind`: None for reviewers') under the task.
    fn threads_of(&self, kind: Option<&str>) -> Vec<Task> {
        self.db
            .read(|c| huntaway_board::tasks::repo::review_threads(c, TASK))
            .unwrap()
            .into_iter()
            .filter(|t| {
                t.task_type
                    .map(|k| serde_json::to_value(k).unwrap())
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .as_deref()
                    == kind
            })
            .collect()
    }

    /// The first message a thread was sent.
    fn asked(&self, thread: &str) -> String {
        let Some(n) = self.readers.first_user_message(thread).unwrap() else {
            return String::new();
        };
        self.readers
            .user_message(thread, n)
            .unwrap()
            .map(|m| m.text)
            .unwrap_or_default()
    }

    fn notices(&self, id: &str) -> Vec<String> {
        self.threads
            .stored(id)
            .unwrap()
            .entries
            .into_iter()
            .filter_map(|e| match e.item {
                Item::Notice(n) => Some(n.text),
                _ => None,
            })
            .collect()
    }

    /// Every run being launched has started or given up, and the reactor has handled what followed.
    async fn settle(&self) {
        for _ in 0..6 {
            self.areas.changes.idle().await;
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
        }
    }

    /// `n` reviewer threads under the task and a review in progress by them (rv0, rv1…, labelled r0, r1…), each with no
    /// run before it; the task in In progress, where it's reviewed (HE-66).
    fn reviewing(&self, n: usize, over: impl FnOnce(&mut Review)) -> Vec<String> {
        let mut ids = vec![];
        for i in 0..n {
            let id = format!("rv{i}");
            self.db
                .tx(|tx| {
                    review_repo::insert_thread(
                        tx,
                        &id,
                        &review_repo::NewThread {
                            profile_id: "p".into(),
                            project_id: PROJECT.into(),
                            parent_id: TASK.into(),
                            task_type: None,
                            title: format!("Review {i}"),
                            description: String::new(),
                            model: None,
                            effort: None,
                            claude_config_id: None,
                        },
                        AT,
                    )
                })
                .unwrap();
            ids.push(id);
        }
        let mut review = Review {
            thread_id: ids.first().cloned().unwrap_or_else(|| TASK.into()),
            state: ReviewState::Running,
            head: Some("abc".into()),
            summary: None,
            issues: vec![],
            verdict: None,
            fixes: 0,
            extra_rounds: 0,
            updated_at: AT.into(),
            started_at: Some(AT.into()),
            reviewers: ids
                .iter()
                .enumerate()
                .map(|(i, id)| ReviewerRun {
                    thread_id: id.clone(),
                    label: format!("r{i}"),
                    state: ReviewState::Running,
                    summary: None,
                    issues: vec![],
                    verdict: None,
                    after_run: Some(String::new()),
                })
                .collect(),
        };
        over(&mut review);
        self.set_review(Some(&review));
        self.set_task(TASK, "status = 'in_progress'");
        ids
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

    /// A reviewer's (or summarizer's) run on `thread`.
    fn reviewer(&self, thread: &str) -> Agent {
        self.agent(thread, RunKind::Review)
    }

    fn row(&self, a: &Agent) -> Run {
        self.run_repo.get(&a.id).unwrap().unwrap()
    }

    /// The agent's lines, handled as the follower hands them.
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

    /// The agent's run ends (a turn ended: fine, unless not `ok`), as the follower ends it; then what the reactor does
    /// with that, and with `all`, what follows from it (the runs it starts failing to launch).
    async fn ends(&self, a: &Agent, ok: bool, all: bool) {
        if ok {
            self.output(a, &[result()]).await;
        }
        self.ends
            .ended(&RunExited {
                run: a.id.clone(),
                task: a.task.clone(),
                exit: RunExitStatus {
                    code: Some(if ok { 0 } else { 1 }),
                    signal: None,
                    error: None,
                },
                error_tail: String::new(),
            })
            .await;
        if all {
            self.settle().await;
        } else {
            self.areas.changes.idle().await;
        }
    }

    async fn submit(
        &self,
        thread: &str,
        a: &Agent,
        args: Submitted,
    ) -> Result<(bool, String), FlowError> {
        self.reviews.submit(&self.task(thread), &a.id, &args).await
    }
}

async fn react(ends: &RunEnds, reviews: &Reviews, change: Change) {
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
        }
        Change::ReviewDue { task } => reviews.held(&task).await,
        Change::PromptStarted { task, .. } => reviews.supersede(&task).await,
        Change::TaskChanged {
            before,
            after,
            cause,
            ..
        } => {
            let Some(a) = after else { return };
            let moved = before.as_ref().map(|b| b.status) != Some(a.status);
            let ended = before.as_ref().is_some_and(|b| b.running) && !a.running;
            let reviewed = cause == Actor::Board
                && before
                    .as_ref()
                    .is_some_and(|b| b.status == Status::InProgress && !b.running);
            if a.kind == TaskKind::Task
                && a.status == Status::InReview
                && ((moved && !reviewed) || ended)
            {
                reviews.reconcile(&a.id).await;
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

fn submitted(verdict: &str, summary: &str, serious: &[&str]) -> Submitted {
    Submitted {
        verdict: verdict.into(),
        summary: Some(summary.into()),
        serious_issues: serious.iter().map(|s| s.to_string()).collect(),
        minor_issues: None,
    }
}

/// What a refusal said, or "" when it succeeded.
fn refusal<T>(r: &Result<T, FlowError>) -> String {
    match r {
        Ok(_) => String::new(),
        Err(e) => e.text(),
    }
}

/// A reviewer of the project's reviewers as JSON.
fn reviewers(list: Value) -> String {
    quote(&list.to_string())
}

/// A review that finished, for tests to start from.
fn review_done() -> Review {
    Review {
        thread_id: "old".into(),
        state: ReviewState::Passed,
        head: Some("abc".into()),
        summary: Some("Fine.".into()),
        issues: vec![],
        verdict: None,
        fixes: 0,
        extra_rounds: 0,
        updated_at: AT.into(),
        started_at: None,
        reviewers: vec![],
    }
}

// ---- starting a review ----------------------------------------------------------------------------------------

#[tokio::test]
async fn each_reviewer_reviews_in_a_thread_of_its_own_kept_to_the_next_review() {
    let w = World::new(false);
    w.reviewable(Setup::default());
    w.set_project(&format!(
        "review_prompt = 'Check the project''s rules.', reviewers = {}",
        reviewers(json!([
            { "claude_config_id": null, "model": "opus", "effort": null, "prompt": " Only look for security holes. ", "skills": ["audit"] },
            { "claude_config_id": null, "model": "haiku", "effort": null },
        ]))
    ));
    let started = w.reviews.start(TASK, true).await.unwrap();
    // HE-66: a task under review sits in In progress.
    assert_eq!(started.map(|t| t.status), Some(Status::InProgress));
    let r = w.review().unwrap();
    assert_eq!(
        r.reviewers
            .iter()
            .map(|p| (p.label.as_str(), p.state))
            .collect::<Vec<_>>(),
        vec![
            ("Claude · opus", ReviewState::Running),
            ("Claude · haiku", ReviewState::Running)
        ]
    );
    let (a, b) = (
        r.reviewers[0].thread_id.clone(),
        r.reviewers[1].thread_id.clone(),
    );
    let (first, second) = (w.asked(&a), w.asked(&b));
    assert!(
        first.contains("Only look for security holes.")
            && !first.contains("Check the project's rules."),
        "{first}"
    );
    assert!(
        first.contains(
            "Use this skill while you review: `/audit` (invoke each with the `Skill` tool)."
        ) && !second.contains("while you review"),
        "{first}"
    );
    assert!(
        second.contains("Check the project's rules.") && !second.contains("security holes"),
        "{second}"
    );
    assert!(
        first.starts_with("Review the work on task X-1: \"Fix it\"."),
        "{first}"
    );
    let skills = |id: &str| w.db.read(|c| review_repo::skills(c, id)).unwrap();
    assert_eq!((skills(&a), skills(&b)), (vec!["audit".to_owned()], vec![]));
    let mut threads: Vec<(String, TaskKind, Option<String>, Option<String>)> = w
        .threads_of(None)
        .into_iter()
        .map(|t| (t.title, t.kind, t.parent_id, t.model))
        .collect();
    threads.sort_by(|x, y| x.0.cmp(&y.0));
    assert_eq!(
        threads,
        vec![
            (
                "Review of X-1 (Claude · haiku)".into(),
                TaskKind::Review,
                Some(TASK.into()),
                Some("haiku".into())
            ),
            (
                "Review of X-1 (Claude · opus)".into(),
                TaskKind::Review,
                Some(TASK.into()),
                Some("opus".into())
            ),
        ]
    );
    // The reviewers can't start on a test board: their parts fail, and the review didn't finish.
    w.settle().await;
    let failed = w.review().unwrap();
    assert_eq!(
        (failed.state, failed.reviewers[0].state),
        (ReviewState::Failed, ReviewState::Failed)
    );
    assert!(w.notices(TASK).contains(&"Review didn't finish".to_owned()));
    // Then it goes on to In review, and isn't reviewed again for going there.
    assert_eq!(w.task(TASK).status, Status::InReview);
    assert_eq!(
        w.notices(TASK)
            .iter()
            .filter(|n| n.starts_with("Reviewing the changes"))
            .count(),
        1
    );
    // Reviewed again with other settings, the same threads follow them, from a clean slate.
    w.set_context(&a);
    w.set_project(&format!(
        "reviewers = {}",
        reviewers(json!([{ "claude_config_id": null, "model": "opus", "effort": null }]))
    ));
    w.reviews.start(TASK, true).await.unwrap();
    let again = w.review().unwrap();
    assert_eq!(
        again
            .reviewers
            .iter()
            .map(|p| p.thread_id.clone())
            .collect::<Vec<_>>(),
        vec![a.clone()]
    );
    assert!(skills(&a).is_empty());
    assert_eq!(w.task(&a).context, None);
    w.settle().await;
}

#[tokio::test]
async fn a_review_waits_for_the_agent_and_a_commit_reviewed_isnt_reviewed_again_by_itself() {
    let w = World::new(false);
    let dir = w.reviewable(Setup::default());
    let agent = w.agent(TASK, RunKind::Prompt);
    w.set_task(TASK, "running = 1, status = 'in_progress'");
    let refused = w.reviews.start(TASK, true).await;
    assert_eq!(
        refusal(&refused),
        "Can't review: the agent is still working; its changes are reviewed when it finishes"
    );
    assert!(w.reviews.start(TASK, false).await.unwrap().is_none());
    // HE-66: its run's end leaves it in In progress while it's reviewed.
    w.ends(&agent, true, false).await;
    assert_eq!(
        (w.task(TASK).status, w.review().map(|r| r.state)),
        (Status::InProgress, Some(ReviewState::Running))
    );
    // The parts failed to start: the review didn't finish, and the task goes on to In review, once.
    w.settle().await;
    let head = git(&dir, &["rev-parse", "HEAD"]);
    let r = w.review().unwrap();
    assert_eq!(
        (r.head.clone(), r.state, w.task(TASK).status),
        (Some(head), ReviewState::Failed, Status::InReview)
    );
    assert_eq!(
        w.notices(TASK)
            .iter()
            .filter(|n| n.starts_with("Reviewing the changes"))
            .count(),
        1
    );
    w.set_review(Some(&Review {
        state: ReviewState::Passed,
        ..r
    }));
    assert!(w.reviews.start(TASK, false).await.unwrap().is_none());
    // Asked for, it is.
    assert!(w.reviews.start(TASK, true).await.unwrap().is_some());
    w.settle().await;
}

#[tokio::test]
async fn a_project_that_reviews_by_itself_only_one_with_workflows_has_them_review_instead() {
    let w = World::new(false);
    w.reviewable(Setup {
        project: vec![("auto_review", "0".into())],
        ..Default::default()
    });
    assert!(w.reviews.start(TASK, false).await.unwrap().is_none());
    w.set_project("auto_review = 1, use_workflows = 1");
    assert!(w.reviews.start(TASK, false).await.unwrap().is_none());
    assert!(w.review().is_none());
    // Review now still reviews.
    assert!(w.reviews.start(TASK, true).await.unwrap().is_some());
    w.settle().await;
}

#[tokio::test]
async fn a_branch_without_commits_of_its_own_is_reviewed_only_when_the_agent_changed_code() {
    let w = World::new(false);
    let dir = w.reviewable(Setup {
        elsewhere: true,
        ..Default::default()
    });
    assert!(w.reviews.start(TASK, false).await.unwrap().is_none());
    assert!(w.review().is_none());
    assert!(
        w.notices(TASK)
            .contains(&"Not reviewed: no code changes".to_owned())
    );
    // Before its first review, a pull request counts.
    w.set_task(TASK, "pr_url = 'https://github.com/o/deploy/pull/4'");
    assert!(w.reviews.start(TASK, false).await.unwrap().is_some());
    let r = w.review().unwrap();
    let sent = w.asked(&r.reviewers[0].thread_id);
    assert!(
        sent.contains("no commits of its own")
            && sent.contains("https://github.com/o/deploy/pull/4"),
        "{sent}"
    );
    w.settle().await;
    // After a review, only what the agent did since counts, and uncommitted changes.
    let r = w.review().unwrap();
    w.set_review(Some(&Review {
        state: ReviewState::Issues,
        ..r
    }));
    assert!(w.reviews.start(TASK, false).await.unwrap().is_none());
    std::fs::write(dir.join("a.txt"), "x").unwrap();
    assert!(w.reviews.start(TASK, false).await.unwrap().is_some());
    w.settle().await;
}

#[tokio::test]
async fn a_task_that_started_after_its_base_branch_is_reviewed_from_where_it_started() {
    for off_main in [true, false] {
        let w = World::new(false);
        let dir = w.reviewable(Setup {
            elsewhere: true,
            ..Default::default()
        });
        // It starts at a commit main doesn't have, or at main's latest, and has a pull request into main either way.
        git(&dir, &["checkout", "-q", "main"]);
        git(&dir, &["branch", "-q", "-D", "ia/x"]);
        let from = if off_main {
            git(
                &dir,
                &["commit", "-q", "--allow-empty", "-m", "someone else's"],
            );
            git(&dir, &["rev-parse", "HEAD"])
        } else {
            git(&dir, &["rev-parse", "main"])
        };
        git(&dir, &["checkout", "-q", "-b", "ia/x"]);
        if off_main {
            git(&dir, &["branch", "-q", "-f", "main", "HEAD~1"]);
        }
        git(
            &dir,
            &["update-ref", &format!("refs/huntaway/start/{TASK}"), "HEAD"],
        );
        git(&dir, &["commit", "-q", "--allow-empty", "-m", "its own"]);
        w.set_task(
            TASK,
            &format!(
                "base_branch = 'main', start_from = '{{\"type\":\"commit\",\"commit\":\"{from}\"}}', pr_url = 'https://github.com/o/r/pull/3'"
            ),
        );
        w.reviews.start(TASK, true).await.unwrap();
        let thread = w.threads_of(None)[0].id.clone();
        let sent = w.asked(&thread);
        let own = format!("`git diff {from}...HEAD`) rather than `pr_diff`");
        if off_main {
            assert!(
                sent.contains(&own) && sent.contains("only for its description and comments"),
                "{sent}"
            );
        } else {
            assert!(
                !sent.contains("rather than `pr_diff`")
                    && sent.contains("review the pull request's changes"),
                "{sent}"
            );
        }
        w.settle().await;
    }
}

#[tokio::test]
async fn review_now_from_needs_attention_moves_the_task_to_in_progress_with_a_fresh_cycle() {
    let w = World::new(false);
    w.reviewable(Setup {
        status: Some("needs_attention"),
        ..Default::default()
    });
    w.set_task(TASK, "attention_reason = 'found'");
    w.set_review(Some(&Review {
        state: ReviewState::Issues,
        issues: vec!["x".into()],
        fixes: 2,
        extra_rounds: 1,
        ..review_done()
    }));
    let t = w.reviews.start(TASK, true).await.unwrap().unwrap();
    let r = t.review.clone().unwrap();
    assert_eq!(
        (
            t.status,
            t.attention_reason.clone(),
            r.fixes,
            r.extra_rounds
        ),
        (Status::InProgress, None, 0, 0)
    );
    // The issues it was asked to fix are checked again.
    let sent = w.asked(&r.thread_id);
    assert!(
        sent.contains("The previous review found these serious issues, and the agent was asked to fix them. Check that they're fixed:\n\n- x"),
        "{sent}"
    );
    w.settle().await;
}

// ---- a review's outcome ---------------------------------------------------------------------------------------

#[tokio::test]
async fn the_review_waits_for_every_reviewer_out_of_rounds_its_left_for_the_user() {
    let w = World::new(false);
    w.reviewable(Setup {
        project: vec![("review_rounds", "0".into())],
        ..Default::default()
    });
    let ids = w.reviewing(3, |_| {});
    let ra = w.reviewer(&ids[0]);
    w.submit(&ids[0], &ra, submitted("pass", "Looks good.", &[]))
        .await
        .unwrap();
    w.ends(&ra, true, true).await;
    let r = w.review().unwrap();
    assert_eq!(
        (r.state, r.reviewers[0].state),
        (ReviewState::Running, ReviewState::Passed)
    );
    let rb = w.reviewer(&ids[1]);
    w.submit(
        &ids[1],
        &rb,
        submitted("needs_fixes", "One bug.", &["the bug"]),
    )
    .await
    .unwrap();
    w.ends(&rb, true, true).await;
    // The last one fails: the issues the others found still count.
    let rc = w.reviewer(&ids[2]);
    w.ends(&rc, false, true).await;
    let r = w.review().unwrap();
    assert_eq!(
        (r.state, r.issues.clone()),
        (ReviewState::Issues, vec!["(r1) the bug".to_owned()])
    );
    assert_eq!(
        r.reviewers.iter().map(|p| p.state).collect::<Vec<_>>(),
        vec![
            ReviewState::Passed,
            ReviewState::Issues,
            ReviewState::Failed
        ]
    );
    // No rounds of fixes: left for the user.
    let t = w.task(TASK);
    assert_eq!(
        (t.status, t.attention_reason.as_deref()),
        (
            Status::NeedsAttention,
            Some("The 3 reviewers found 1 serious issue")
        )
    );
    assert!(
        w.notices(TASK)
            .contains(&"The 3 reviewers found 1 serious issue".to_owned())
    );
    // A reviewer that has finished can't submit again.
    let again = w.submit(&ids[0], &ra, submitted("pass", "", &[])).await;
    assert_eq!(
        refusal(&again),
        "no review is in progress, so there's nothing to submit"
    );
}

#[tokio::test]
async fn serious_issues_go_back_to_the_agent_while_the_task_waits_in_progress() {
    let w = World::new(false);
    w.reviewable(Setup::default());
    let ids = w.reviewing(1, |_| {});
    let ra = w.reviewer(&ids[0]);
    w.submit(
        &ids[0],
        &ra,
        submitted("needs_fixes", "A bug.", &["the bug"]),
    )
    .await
    .unwrap();
    w.ends(&ra, true, false).await;
    let r = w.review().unwrap();
    assert_eq!((r.state, r.fixes), (ReviewState::Issues, 1));
    let sent = w.readers.last_user_message(TASK).unwrap().unwrap();
    assert_eq!((sent.review_round, sent.auto), (Some(1.0), Some(true)));
    assert!(
        sent.text
            .starts_with("The review found 1 serious issue in your changes:\n\n1. the bug\n\n"),
        "{}",
        sent.text
    );
    // It stays in In progress for its agent to fix them.
    assert_eq!(w.task(TASK).status, Status::InProgress);
    w.settle().await;
}

#[tokio::test]
async fn a_passed_review_starts_the_summaries() {
    let w = World::new(false);
    w.reviewable(Setup::default());
    let ids = w.reviewing(1, |_| {});
    let ra = w.reviewer(&ids[0]);
    w.submit(&ids[0], &ra, submitted("pass", "Fine.", &[]))
        .await
        .unwrap();
    w.ends(&ra, true, false).await;
    let t = w.task(TASK);
    // On to In review once it passed (HE-66).
    assert_eq!(
        (
            t.status,
            t.review.map(|r| r.state),
            t.summaries.iter().map(|s| s.state).collect::<Vec<_>>()
        ),
        (
            Status::InReview,
            Some(ReviewState::Passed),
            vec![SummaryState::Running]
        )
    );
    assert!(w.notices(TASK).contains(&"Review passed".to_owned()));
    w.settle().await;
}

#[tokio::test]
async fn each_submission_is_kept_for_statistics_with_the_effort_the_work_was_done_at() {
    let w = World::new(false);
    w.reviewable(Setup::default());
    let ids = w.reviewing(3, |r| {
        r.started_at = Some("2026-10-01T10:00:00.000Z".into())
    });
    let work = |at: &str, effort: Option<&str>| {
        let agent = w.agent(TASK, RunKind::Prompt);
        let effort = effort.map(quote).unwrap_or_else(|| "NULL".into());
        w.sql(&format!(
            "UPDATE runs SET created_at = '{at}', effort = {effort}, status = 'exited' WHERE id = '{}'",
            agent.id
        ));
    };
    // A task from before runs kept their efforts: what it's set to now, the host's default while it has none of its own.
    w.sql("INSERT INTO settings (key, value) VALUES ('default_effort', 'medium')");
    work("1969-12-29T00:00:00.000Z", None);
    let ra = w.reviewer(&ids[0]);
    w.submit(&ids[0], &ra, submitted("pass", "Fine at first.", &[]))
        .await
        .unwrap();
    // Submitted again in the same run: this one counts instead.
    w.submit(
        &ids[0],
        &ra,
        Submitted {
            minor_issues: Some(vec!["a nit".into(), "another".into()]),
            ..submitted("needs_fixes", "One bug, and a nit.", &["the bug"])
        },
    )
    .await
    .unwrap();
    // The work run's own effort, as its agent was given it, whatever the task and the host are set to after.
    work("1969-12-30T00:00:00.000Z", Some("low"));
    w.set_task(TASK, "effort = 'xhigh'");
    w.sql("UPDATE settings SET value = 'max' WHERE key = 'default_effort'");
    let rb = w.reviewer(&ids[1]);
    w.submit(&ids[1], &rb, submitted("pass", "Fine.", &[]))
        .await
        .unwrap();
    // A run with the agent's own default.
    work("1969-12-31T00:00:00.000Z", Some(""));
    let rc = w.reviewer(&ids[2]);
    w.submit(&ids[2], &rc, submitted("pass", "Fine.", &[]))
        .await
        .unwrap();
    type Row = (
        String,
        String,
        String,
        String,
        i64,
        Option<i64>,
        i64,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<Row> = w
        .db
        .read(|c| -> rusqlite::Result<Vec<Row>> {
            let mut st = c.prepare(
                "SELECT thread_id, round, run_id, verdict, serious, minor, minor_noted, label, effort FROM review_stats ORDER BY id",
            )?;
            let rows = st.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            })?;
            rows.collect()
        })
        .unwrap();
    let round = "2026-10-01T10:00:00.000Z";
    let got: Vec<_> = rows
        .iter()
        .map(|r| {
            (
                r.0.as_str(),
                r.1.as_str(),
                r.2 == ra.id,
                r.3.as_str(),
                r.4,
                r.5,
                r.6,
                r.7.as_deref(),
                r.8.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (
                ids[0].as_str(),
                round,
                true,
                "issues",
                1,
                Some(2),
                1,
                Some("r0"),
                Some("medium")
            ),
            (
                ids[1].as_str(),
                round,
                false,
                "pass",
                0,
                Some(0),
                0,
                Some("r1"),
                Some("low")
            ),
            (
                ids[2].as_str(),
                round,
                false,
                "pass",
                0,
                Some(0),
                0,
                Some("r2"),
                None
            ),
        ]
    );
}

#[tokio::test]
async fn a_verdict_from_an_earlier_round_doesnt_count() {
    let w = World::new(false);
    w.reviewable(Setup::default());
    let ids = w.reviewing(1, |_| {});
    let thread = &ids[0];
    // A's verdict is cut short (it never submits), A ends, and B starts the next round.
    let a = w.reviewer(thread);
    w.ends(&a, true, true).await;
    let r = w.review().unwrap();
    assert_eq!(
        (r.state, r.reviewers[0].summary.as_deref()),
        (
            ReviewState::Failed,
            Some("The reviewer finished without submitting a verdict.")
        )
    );
    w.set_review(Some(&Review {
        state: ReviewState::Running,
        reviewers: r
            .reviewers
            .iter()
            .map(|p| ReviewerRun {
                state: ReviewState::Running,
                after_run: Some(a.id.clone()),
                ..p.clone()
            })
            .collect(),
        ..r
    }));
    let b = w.reviewer(thread);
    w.submit(thread, &b, submitted("needs_fixes", "A bug.", &["the bug"]))
        .await
        .unwrap();
    // A's verdict, retried, is turned away; B's stands.
    let late = w.submit(thread, &a, submitted("pass", "", &[])).await;
    assert_eq!(
        refusal(&late),
        "the review this run was asked for has ended, so there's nothing to submit"
    );
    w.ends(&b, true, true).await;
    let after = w.review().unwrap();
    assert_eq!(
        (after.state, after.issues),
        (ReviewState::Issues, vec!["the bug".to_owned()])
    );
}

#[tokio::test]
async fn submit_review_is_only_for_a_review_thread_with_a_part_in_progress() {
    let w = World::new(false);
    w.reviewable(Setup::default());
    let agent = w.agent(TASK, RunKind::Prompt);
    let own = w
        .reviews
        .submit(&w.task(TASK), &agent.id, &submitted("pass", "", &[]))
        .await;
    assert_eq!(refusal(&own), "submit_review is only for review threads");
    let ids = w.reviewing(1, |r| r.state = ReviewState::Passed);
    let rv = w.reviewer(&ids[0]);
    let none = w.submit(&ids[0], &rv, submitted("pass", "", &[])).await;
    assert_eq!(
        refusal(&none),
        "no review is in progress, so there's nothing to submit"
    );
}

// ---- stopping a review ----------------------------------------------------------------------------------------

#[tokio::test]
async fn the_agent_working_again_stops_every_reviewer() {
    let w = World::new(false);
    w.reviewable(Setup::default());
    let ids = w.reviewing(2, |_| {});
    let ra = w.reviewer(&ids[0]);
    w.submit(&ids[0], &ra, submitted("pass", "", &[]))
        .await
        .unwrap();
    w.ends(&ra, true, true).await;
    let rb = w.reviewer(&ids[1]);
    w.runs
        .send(TASK, Outgoing::user("one more thing"))
        .await
        .unwrap();
    w.areas.changes.idle().await;
    let r = w.review().unwrap();
    assert_eq!(
        (r.state, r.summary.as_deref()),
        (
            ReviewState::Stopped,
            Some("Stopped because the agent started working on the task again.")
        )
    );
    assert_eq!(
        r.reviewers.iter().map(|p| p.state).collect::<Vec<_>>(),
        vec![ReviewState::Passed, ReviewState::Stopped]
    );
    // Its reviewer was asked to stop.
    assert_eq!(w.row(&rb).stop, huntaway_runs::StopState::Requested);
    w.ends(&rb, false, true).await;
    assert_eq!(w.review().map(|r| r.state), Some(ReviewState::Stopped));
}

#[tokio::test]
async fn the_users_stop_stops_the_review_and_the_summaries() {
    let w = World::new(false);
    w.reviewable(Setup::default());
    w.reviewing(2, |_| {});
    assert!(w.reviews.stop_task(TASK).await.unwrap());
    let r = w.review().unwrap();
    assert_eq!(
        (r.state, r.summary.as_deref()),
        (ReviewState::Stopped, Some("Stopped by the user."))
    );
    assert!(r.reviewers.iter().all(|p| p.state == ReviewState::Stopped));
    assert!(w.notices(TASK).contains(&"Review stopped".to_owned()));
    // It goes on to In review, and isn't reviewed again for it.
    w.areas.changes.idle().await;
    assert_eq!(
        (w.task(TASK).status, w.review().map(|r| r.state)),
        (Status::InReview, Some(ReviewState::Stopped))
    );
    // Nothing left to stop.
    assert!(!w.reviews.stop_task(TASK).await.unwrap());
}

#[tokio::test]
async fn a_reviewer_whose_run_never_started_or_whose_end_was_missed_ends_its_part_after_a_restart()
{
    let w = World::new(false);
    w.reviewable(Setup::default());
    let ids = w.reviewing(2, |_| {});
    // B's run submitted and ended, but the server stopped before its end was handled.
    let rb = w.reviewer(&ids[1]);
    w.submit(&ids[1], &rb, submitted("pass", "Fine.", &[]))
        .await
        .unwrap();
    w.output(&rb, &[result()]).await;
    w.sql(&format!(
        "UPDATE runs SET status = 'exited' WHERE id = '{}'",
        rb.id
    ));
    w.reviews.reconcile_all().await;
    let r = w.review().unwrap();
    assert_eq!(
        r.reviewers
            .iter()
            .map(|p| (p.state, p.summary.clone()))
            .collect::<Vec<_>>(),
        vec![
            (
                ReviewState::Failed,
                Some("Couldn't start the review: the server stopped first".into())
            ),
            (ReviewState::Passed, Some("Fine.".into())),
        ]
    );
    assert_eq!(r.state, ReviewState::Failed);
}

// ---- more rounds of fixes -------------------------------------------------------------------------------------

/// A task with `rounds` rounds of fixes whose review found an issue after `fixes` of them.
fn out_of_rounds(w: &World, rounds: i64, fixes: i64) {
    w.reviewable(Setup {
        status: Some("needs_attention"),
        project: vec![("review_rounds", rounds.to_string())],
        ..Default::default()
    });
    w.set_task(TASK, "attention_reason = 'found'");
    w.set_review(Some(&Review {
        state: ReviewState::Issues,
        issues: vec!["the bug".into()],
        fixes,
        ..review_done()
    }));
}

#[tokio::test]
async fn a_task_out_of_rounds_of_fixes_can_be_given_as_many_again() {
    let w = World::new(false);
    out_of_rounds(&w, 2, 2);
    let t = w.reviews.extend(TASK).await.unwrap();
    assert_eq!(
        (t.status, t.attention_reason.clone(), t.running),
        (Status::InProgress, None, true)
    );
    let r = t.review.unwrap();
    assert_eq!((r.fixes, r.extra_rounds), (3, 2));
    let sent = w.readers.last_user_message(TASK).unwrap().unwrap();
    assert_eq!(sent.review_round, Some(3.0));
    assert!(sent.text.contains("1. the bug"), "{}", sent.text);
    assert!(
        w.notices(TASK)
            .contains(&"Given 2 more rounds of fixes".to_owned())
    );
    // Not twice.
    let twice = w.reviews.extend(TASK).await;
    assert_eq!(
        refusal(&twice),
        "the task hasn't used up its rounds of fixes"
    );
    w.settle().await;
}

#[tokio::test]
async fn rounds_of_fixes_are_given_back_if_the_agent_cant_start() {
    // A project with no rounds of fixes gets one; this host runs no agents.
    let w = World::new(true);
    out_of_rounds(&w, 0, 0);
    assert!(w.reviews.extend(TASK).await.is_err());
    let t = w.task(TASK);
    let r = t.review.unwrap();
    assert_eq!(
        (r.fixes, r.extra_rounds, t.status),
        (0, 0, Status::NeedsAttention)
    );
}

// ---- summaries ------------------------------------------------------------------------------------------------

/// A task whose review passed, in a project that summarises.
fn passed(w: &World, project: Vec<(&'static str, String)>) -> PathBuf {
    let dir = w.reviewable(Setup {
        project,
        ..Default::default()
    });
    w.set_review(Some(&review_done()));
    dir
}

/// A summary being written in `id`.
fn being_written(id: &str) -> ChangeSummary {
    ChangeSummary {
        thread_id: id.into(),
        label: "Claude".into(),
        name: None,
        skills: None,
        custom_prompt: None,
        state: SummaryState::Running,
        head: Some("abc".into()),
        text: None,
        after_run: None,
        updated_at: AT.into(),
    }
}

fn summarizers(list: Value) -> String {
    quote(&list.to_string())
}

#[tokio::test]
async fn a_passed_review_is_summarised_by_the_projects_summarizer_in_a_thread_of_its_own() {
    let w = World::new(false);
    passed(
        &w,
        vec![(
            "summarizers",
            summarizers(json!([{ "claude_config_id": null, "model": "haiku", "effort": null }])),
        )],
    );
    assert!(w.summaries.start(TASK, false).await.unwrap().is_some());
    let sum = w.summaries_of()[0].clone();
    assert_eq!(
        (sum.state, sum.label.as_str()),
        (SummaryState::Running, "Claude · haiku")
    );
    let threads: Vec<_> = w
        .threads_of(Some("summary"))
        .into_iter()
        .map(|t| (t.id, t.model, t.parent_id, t.title))
        .collect();
    assert_eq!(
        threads,
        vec![(
            sum.thread_id.clone(),
            Some("haiku".into()),
            Some(TASK.into()),
            "Summary of X-1".into()
        )]
    );
    let text = w.asked(&sum.thread_id);
    assert!(
        text.starts_with("Summarise the changes made for task X-1: \"Fix it\".")
            && text.contains("> Fine."),
        "{text}"
    );
    // The task stays where it is; its summary can't be written on a test board.
    w.settle().await;
    assert_eq!(w.task(TASK).status, Status::InReview);
    assert_eq!(w.summaries_of()[0].state, SummaryState::Failed);
    // Asked for, it's written again, in the same thread.
    assert!(w.summaries.start(TASK, true).await.unwrap().is_some());
    assert_eq!(w.threads_of(Some("summary")).len(), 1);
    w.settle().await;
}

#[tokio::test]
async fn a_summary_is_what_its_summarizer_wrote_since_it_was_asked() {
    let w = World::new(false);
    let dir = passed(&w, vec![]);
    w.summaries.start(TASK, false).await.unwrap();
    w.settle().await;
    let thread = w.threads_of(Some("summary"))[0].id.clone();
    let head = git(&dir, &["rev-parse", "HEAD"]);
    let writing = |after: &str| ChangeSummary {
        head: Some(head.clone()),
        after_run: Some(after.into()),
        thread_id: thread.clone(),
        ..being_written(&thread)
    };
    let latest =
        w.db.read(|c| review_repo::latest_run(c, &thread))
            .unwrap()
            .unwrap_or_default();
    w.set_summaries(&[writing(&latest)]);
    let agent = w.reviewer(&thread);
    w.output(&agent, &[said("  ## What changed\n\nA fix.  ")])
        .await;
    w.ends(&agent, true, true).await;
    let done = w.summaries_of()[0].clone();
    assert_eq!(
        (done.state, done.text.as_deref()),
        (SummaryState::Done, Some("## What changed\n\nA fix."))
    );
    assert!(w.notices(TASK).contains(&"Changes summarised".to_owned()));
    // This commit has its summary.
    assert!(w.summaries.start(TASK, false).await.unwrap().is_none());
    // A run that says nothing new doesn't pass off the last summary as its own.
    w.set_summaries(&[writing(&agent.id)]);
    w.threads
        .user_message(
            &thread,
            "again",
            &UserMessageMeta {
                auto: true,
                ..Default::default()
            },
        )
        .unwrap();
    let again = w.reviewer(&thread);
    w.ends(&again, true, true).await;
    assert_eq!(w.summaries_of()[0].state, SummaryState::Failed);
    // Asked for again, it's written in a new conversation.
    w.set_context(&thread);
    w.summaries.start(TASK, true).await.unwrap();
    assert_eq!(w.summaries_of()[0].thread_id, thread);
    assert_eq!(w.task(&thread).context, None);
    w.settle().await;
}

#[tokio::test]
async fn only_a_passed_review_in_a_project_that_summarises_is_summarised_by_itself() {
    let w = World::new(false);
    passed(&w, vec![("auto_summary", "0".into())]);
    assert!(w.summaries.start(TASK, false).await.unwrap().is_none());
    w.set_project("auto_summary = 1");
    w.set_review(Some(&Review {
        state: ReviewState::Issues,
        ..review_done()
    }));
    assert!(w.summaries.start(TASK, false).await.unwrap().is_none());
    w.set_review(Some(&review_done()));
    w.set_task(TASK, "status = 'ready_for_merge'");
    assert!(w.summaries.start(TASK, false).await.unwrap().is_none());
    w.set_task(TASK, "status = 'in_review'");
    w.set_project("use_workflows = 1");
    assert!(w.summaries.start(TASK, false).await.unwrap().is_none());
    assert_eq!(
        (w.summaries_of().len(), w.threads_of(Some("summary")).len()),
        (0, 0)
    );
}

#[tokio::test]
async fn a_project_without_summarizers_uses_its_profiles_and_its_own_over_them() {
    let w = World::new(false);
    passed(&w, vec![]);
    w.sql(&format!(
        "UPDATE profiles SET summarizers = {} WHERE id = 'p'",
        summarizers(json!([{ "claude_config_id": null, "model": "haiku", "effort": null }]))
    ));
    w.summaries.start(TASK, false).await.unwrap();
    assert_eq!(w.summaries_of()[0].label, "Claude · haiku");
    w.settle().await;
    w.set_project(&format!(
        "summarizers = {}",
        summarizers(json!([{ "claude_config_id": null, "model": "sonnet", "effort": null }]))
    ));
    w.summaries.start(TASK, true).await.unwrap();
    assert_eq!(w.summaries_of()[0].label, "Claude · sonnet");
    assert_eq!(w.threads_of(Some("summary")).len(), 2);
    w.settle().await;
}

#[tokio::test]
async fn each_summarizer_writes_in_a_thread_of_its_own_and_the_summaries_follow_them() {
    let w = World::new(false);
    let dir = passed(&w, vec![]);
    let plain = json!({ "claude_config_id": null, "model": null, "effort": null, "name": "Plain" });
    let skilled = json!({ "claude_config_id": null, "model": null, "effort": null, "name": "Skilled", "skills": ["tldr"], "prompt": "Be brief." });
    let haiku = json!({ "claude_config_id": null, "model": "haiku", "effort": null });
    w.set_project(&format!(
        "summarizers = {}",
        summarizers(json!([plain, skilled]))
    ));
    w.summaries.start(TASK, false).await.unwrap();
    let all = w.summaries_of();
    assert_eq!(
        all.iter()
            .map(|x| (
                x.name.clone(),
                x.state,
                x.skills.clone().unwrap_or_default(),
                x.custom_prompt.unwrap_or(false)
            ))
            .collect::<Vec<_>>(),
        vec![
            (Some("Plain".into()), SummaryState::Running, vec![], false),
            (
                Some("Skilled".into()),
                SummaryState::Running,
                vec!["tldr".into()],
                true
            ),
        ]
    );
    let (p, k) = (all[0].thread_id.clone(), all[1].thread_id.clone());
    assert_eq!(w.task(&k).title, "Summary of X-1 · Skilled");
    let (pt, kt) = (w.asked(&p), w.asked(&k));
    assert!(
        !pt.contains("/tldr") && kt.contains("`/tldr`") && kt.contains("Be brief."),
        "{kt}"
    );
    w.settle().await;
    // Both written at this commit: nothing to write, until a summarizer is added.
    let head = git(&dir, &["rev-parse", "HEAD"]);
    let done = |id: &str, name: &str| ChangeSummary {
        name: Some(name.into()),
        state: SummaryState::Done,
        head: Some(head.clone()),
        text: Some("Done.".into()),
        ..being_written(id)
    };
    w.set_summaries(&[done(&p, "Plain"), done(&k, "Skilled")]);
    assert!(w.summaries.start(TASK, false).await.unwrap().is_none());
    w.set_project(&format!(
        "summarizers = {}",
        summarizers(json!([plain, skilled, haiku]))
    ));
    assert!(w.summaries.start(TASK, false).await.unwrap().is_some());
    assert_eq!(
        w.summaries_of().iter().map(|x| x.state).collect::<Vec<_>>(),
        vec![
            SummaryState::Done,
            SummaryState::Done,
            SummaryState::Running
        ]
    );
    // The others' threads weren't asked again.
    assert_eq!(w.asked(&p), pt);
    w.settle().await;
    // Reordered: the summaries follow. One taken out: its summary goes.
    w.set_summaries(&[done(&p, "Plain"), done(&k, "Skilled")]);
    w.set_project(&format!(
        "summarizers = {}",
        summarizers(json!([skilled, plain]))
    ));
    assert!(w.summaries.start(TASK, false).await.unwrap().is_none());
    assert_eq!(
        w.summaries_of()
            .iter()
            .map(|x| x.name.clone())
            .collect::<Vec<_>>(),
        vec![Some("Skilled".into()), Some("Plain".into())]
    );
    w.set_project(&format!("summarizers = {}", summarizers(json!([plain]))));
    assert!(w.summaries.start(TASK, false).await.unwrap().is_none());
    assert_eq!(
        w.summaries_of()
            .iter()
            .map(|x| x.name.clone())
            .collect::<Vec<_>>(),
        vec![Some("Plain".into())]
    );
}

#[tokio::test]
async fn the_agent_working_again_or_the_users_stop_stops_the_summaries_being_written() {
    let w = World::new(false);
    passed(&w, vec![]);
    w.set_summaries(&[
        ChangeSummary {
            state: SummaryState::Done,
            ..being_written("s1")
        },
        being_written("s2"),
    ]);
    assert!(w.reviews.stop_task(TASK).await.unwrap());
    assert_eq!(
        w.summaries_of()
            .iter()
            .map(|x| (x.state, x.text.clone()))
            .collect::<Vec<_>>(),
        vec![
            (SummaryState::Done, None),
            (SummaryState::Stopped, Some("Stopped by the user.".into()))
        ]
    );
    w.set_summaries(&[being_written("s2")]);
    w.runs
        .send(TASK, Outgoing::user("one more thing"))
        .await
        .unwrap();
    w.areas.changes.idle().await;
    assert_eq!(
        w.summaries_of()
            .iter()
            .map(|x| (x.state, x.text.clone()))
            .collect::<Vec<_>>(),
        vec![(
            SummaryState::Stopped,
            Some("Stopped because the agent started working on the task again.".into())
        )]
    );
    w.settle().await;
}

#[tokio::test]
async fn a_review_doesnt_take_a_summary_thread_for_a_reviewers() {
    let w = World::new(false);
    passed(&w, vec![]);
    w.summaries.start(TASK, false).await.unwrap();
    w.settle().await;
    let thread = w.threads_of(Some("summary"))[0].id.clone();
    w.reviews.start(TASK, true).await.unwrap();
    assert_ne!(w.review().unwrap().reviewers[0].thread_id, thread);
    w.settle().await;
}

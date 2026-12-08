//! The merge queue, its gate and where held tasks go, on the board's services (apps/server/src/merge/Merges.test.ts,
//! and the cases of merge/Stacks.test.ts that are `MergeTargets`' and `Merges`'). The board is rust/git's tests' board
//! (real repositories, `TaskBase`, `Worktrees`; its notices kept by its `FakeBoard`), with the board's `Areas`, the
//! threads, the runs area with no ia-shim (a run the board starts registers, its request in the thread, and its launch
//! fails), `Restack` and GitHub's stacks over the Rust fake gh, the flow area's merge services as the server builds them,
//! and a reactor that does what the server's does with the changes these need. A run that does its work is a scripted
//! agent: a run row and folder, its result line handed to `ClaudeOutput`, ended through `RunEnds`.
//!
//! Not ported: an agent's own `update_task` (the MCP board tool is R4.3's): the test moves the task, as the user.

#[path = "../../git/tests/common/mod.rs"]
mod git_common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU16;

use git_common::{GIT_ENV, TestBoard, git};
use huntaway_agents::prompts::{Prompts, RunTold};
use huntaway_board::Areas;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::lanes::{StackState, active_merge, merge_held, stack_state};
use huntaway_board::tasks::repo as task_repo;
use huntaway_flow::merge::facts::MergeFacts;
use huntaway_flow::merge::gate::{GateDecider, MergeGate};
use huntaway_flow::merge::merge_targets::MergeTargets;
use huntaway_flow::merge::merges::Merges;
use huntaway_flow::merge::stack_threads::StackThreads;
use huntaway_git::Git;
use huntaway_git::github::access::GitHubAccessLive;
use huntaway_git::github::gh::{Gh, GhConfig};
use huntaway_git::github::pull_requests::PullRequests;
use huntaway_git::github::stacks::{GhStacks, GitHubAccessStacked};
use huntaway_git::restack::Restack;
use huntaway_git::worktree::changes::start_ref;
use huntaway_platform::changes::{Actor, Change, NoteLevel};
use huntaway_platform::config::ServerConfig;
use huntaway_platform::identity::Identity;
use huntaway_platform::telemetry::{Host, Telemetry};
use huntaway_protocol::contracts::{
    Carries, Resolution, Review, ReviewState, StartFrom, Status, Task, TaskMergeApproval, TaskPatch,
};
use huntaway_protocol::thread::{Item, NoticeLevel, RequestResolutionOutcome, ThreadRequest};
use huntaway_runs::claude::ClaudeOutput;
use huntaway_runs::dir::RunDir;
use huntaway_runs::ends::{RunEnds, RunExited};
use huntaway_runs::follower::RunFollower;
use huntaway_runs::hooks::{NoBackground, TurnHooks};
use huntaway_runs::input::RunInput;
use huntaway_runs::launch::{LaunchConfig, LaunchFacts, NoRules};
use huntaway_runs::output::RunOutput;
use huntaway_runs::permissions::questions::{Answer, Questions};
use huntaway_runs::queue::Outgoing;
use huntaway_runs::recovery::Recovery;
use huntaway_runs::repo::RunRepo;
use huntaway_runs::requests::AgentRequests;
use huntaway_runs::run_hooks::RunHooks;
use huntaway_runs::service::{Runs, RunsParts};
use huntaway_runs::shim::{Shim, ShimConfig};
use huntaway_runs::{NewRun, RunKind, RunPhase};
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::project::ProjectRow;
use huntaway_threads::NoTaskEvents;
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::Threads;
use serde_json::{Value, json};
use tempfile::TempDir;

const BOOT: &str = "this-boot";
const AT: &str = "2026-11-12T00:00:00.000Z";

/// rust/git's fake gh: `target/debug/fake-gh` beside this test's binary, else built into a target folder of its own.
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

/// gh as the server runs it, over a fake GitHub with no accounts and no repositories.
fn fake_gh(dir: &Path) -> Arc<Gh> {
    let state = dir.join("github.json");
    std::fs::write(&state, "{}").unwrap();
    let bin = dir.join("gh");
    huntaway_platform::proc::write_executable(
        &bin,
        format!(
            "#!/bin/sh\nHUNTAWAY_FAKE_GH_STATE='{}' exec '{}' \"$@\"\n",
            state.display(),
            fake_gh_bin().display()
        ),
    )
    .unwrap();
    let agent_env: Vec<(String, Option<String>)> = GIT_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
        .collect();
    Arc::new(Gh::new(
        GhConfig {
            gh_bin: bin.to_string_lossy().into_owned(),
            path: std::env::var("PATH").unwrap_or_default(),
            cache_dir: dir.join("cache"),
            data_dir: dir.join("data"),
            exe: None,
            home: dir.to_string_lossy().into_owned(),
            agent_env: agent_env.clone(),
        },
        Git::new(agent_env),
    ))
}

struct World {
    b: TestBoard,
    _tmp: TempDir,
    areas: Arc<Areas>,
    threads: Arc<Threads>,
    readers: Arc<ThreadReaders>,
    runs: Arc<Runs>,
    repo: Arc<RunRepo>,
    dir: Arc<RunDir>,
    output: Arc<ClaudeOutput>,
    ends: Arc<RunEnds>,
    restack: Arc<Restack>,
    stacks: Arc<GhStacks>,
    _gate: Arc<MergeGate>,
    merges: Arc<Merges>,
    targets: Arc<MergeTargets>,
    questions: Arc<Questions>,
    _reactor: tokio::task::JoinHandle<()>,
}

/// What the server's reactor does with the changes these tests make (lifecycle/reactor.rs `handle`).
#[derive(Clone)]
struct Reactor {
    areas: Arc<Areas>,
    threads: Arc<Threads>,
    ends: Arc<RunEnds>,
    restack: Arc<Restack>,
    merges: Arc<Merges>,
    targets: Arc<MergeTargets>,
}

impl Reactor {
    async fn handle(&self, change: Change) {
        match change {
            Change::RunExited {
                run,
                task,
                exit,
                error_tail,
            } => {
                self.ends
                    .ended(&RunExited {
                        run,
                        task: task.clone(),
                        exit,
                        error_tail,
                    })
                    .await;
                self.restack.after_run(&task).await;
            }
            Change::TaskChanged {
                before,
                after,
                notes,
                ..
            } => {
                if let Some(a) = &after {
                    for n in &notes {
                        let level = match n.level {
                            NoteLevel::Info => NoticeLevel::Info,
                            NoteLevel::Warning => NoticeLevel::Warning,
                        };
                        let _ = self.threads.notice(&a.id, level, &n.text, None);
                    }
                }
                if let Some(a) = &after
                    && huntaway_board::tasks::checks::merged(a)
                    && !before
                        .as_deref()
                        .is_some_and(huntaway_board::tasks::checks::merged)
                {
                    self.restack.reconcile_dependants(a).await;
                }
                self.targets
                    .task_changed(before.as_deref(), after.as_deref())
                    .await;
                self.merges
                    .task_changed(before.as_deref(), after.as_deref())
                    .await;
            }
            Change::RestackAsk { task, text, reason } => {
                self.targets.ask_to_restack(&task, &text, &reason).await;
            }
            _ => {}
        }
    }
}

impl World {
    fn new(no_agents: bool) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let gh = fake_gh(tmp.path());
        let b = TestBoard::with(
            Arc::new(GitHubAccessLive { gh: gh.clone() }),
            Some("/dev/null".into()),
        );
        let db = b.db.clone();
        let areas = Arc::new(Areas::new(
            db.clone(),
            DataDir::at(&b.data),
            PathBuf::from(&b.data),
            no_agents,
        ));
        let threads = Arc::new(Threads::new(db.clone(), BOOT, Arc::new(NoTaskEvents)));
        let readers = Arc::new(ThreadReaders::new(db.clone()));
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
                usage: None,
                meter: None,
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
            input,
            follower,
            threads: threads.clone(),
            facts,
            requests: requests.clone(),
            background: background.clone(),
            recovery,
            usage: None,
            titles: None,
            meter: None,
        });
        let ends = Arc::new(RunEnds {
            areas: areas.clone(),
            runs: runs.clone(),
            threads: threads.clone(),
            readers: readers.clone(),
            requests,
            background,
            turn_hooks,
            checkpoints: None,
            task_base: Some(b.base.clone()),
            reviews: true,
            tokens: None,
            dev_servers: None,
            find_pull_request: None,
        });
        let stacks = GhStacks::new(gh.clone(), b.base.clone(), areas.clone());
        let restack = Restack::new(
            b.base.clone(),
            b.worktrees.clone(),
            areas.clone(),
            Arc::new(GitHubAccessStacked {
                live: GitHubAccessLive { gh: gh.clone() },
                stacks: stacks.clone(),
            }),
        );
        restack.set_is_running(Arc::new({
            let runs = runs.clone();
            move |id: &str| runs.is_running(id)
        }));
        let pull_requests = Arc::new(PullRequests::new(gh, b.base.clone(), areas.clone()));
        let gate = Arc::new(MergeGate {
            areas: areas.clone(),
            runs: runs.clone(),
            base: b.base.clone(),
            threads: threads.clone(),
            readers: readers.clone(),
        });
        let merges = Arc::new(Merges {
            areas: areas.clone(),
            runs: runs.clone(),
            gate: gate.clone(),
            base: b.base.clone(),
            threads: threads.clone(),
        });
        let targets = Arc::new(MergeTargets {
            areas: areas.clone(),
            runs: runs.clone(),
            base: b.base.clone(),
            restack: restack.clone(),
            pull_requests: pull_requests.clone(),
            threads: threads.clone(),
        });
        areas.register_merge_facts(Arc::new(MergeFacts {
            base: b.base.clone(),
            pull_requests,
        }));
        let questions = Arc::new(Questions::new(db.clone(), threads.clone()));
        questions.on_merge_approval(Arc::new(GateDecider(gate.clone())));
        let reactor = Reactor {
            areas: areas.clone(),
            threads: threads.clone(),
            ends: ends.clone(),
            restack: restack.clone(),
            merges: merges.clone(),
            targets: targets.clone(),
        };
        let handle = tokio::spawn(async move {
            loop {
                let change = reactor.areas.changes.take().await;
                reactor.handle(change).await;
                reactor.areas.changes.done();
            }
        });
        World {
            b,
            _tmp: tmp,
            areas,
            threads,
            readers,
            runs,
            repo,
            dir,
            output,
            ends,
            restack,
            stacks,
            _gate: gate,
            merges,
            targets,
            questions,
            _reactor: handle,
        }
    }

    /// Until every launch has started or given up, the reactor has handled what followed, and the restacks are over.
    async fn settle(&self) {
        for _ in 0..6 {
            self.areas.changes.idle().await;
            let ids: Vec<String> = self
                .areas
                .db
                .read(|c| -> rusqlite::Result<Vec<String>> {
                    let mut st = c.prepare("SELECT id FROM tasks")?;
                    let rows = st.query_map([], |r| r.get(0))?;
                    rows.collect()
                })
                .unwrap();
            for id in &ids {
                self.runs.launched(id).await;
                self.restack.settled(id).await;
            }
            self.stacks.settled().await;
        }
        self.areas.changes.idle().await;
    }

    /// A project "X" on a repository on master with one commit, with a bare `origin` it's pushed to if `remote`:
    /// (project, repo, remote).
    fn project(&self, remote: bool) -> (ProjectRow, String, String) {
        let repo = self.b.repo_on_master(None);
        let bare = format!("{}/remote.git", self.b.temp_dir());
        if remote {
            git(
                &self.b.temp_dir(),
                &["init", "-q", "--bare", "-b", "master", &bare],
            );
            git(&repo, &["remote", "add", "origin", &bare]);
            git(&repo, &["push", "-q", "-u", "origin", "master"]);
        }
        (self.b.project_on(&repo, "X"), repo, bare)
    }

    /// A task with a commit writing `file` in its worktree (stacked on `on`, merging into `into`), pushed if `push`.
    async fn level(
        &self,
        p: &ProjectRow,
        title: &str,
        on: Option<&Task>,
        into: Option<&Task>,
        push: bool,
    ) -> Task {
        let made = self.b.task_with(p, title, |t| {
            if let Some(on) = on.or(into) {
                t.start_from = Some(huntaway_store::rows::json::StartFrom::Task {
                    task_id: on.id.clone(),
                });
            }
            if let Some(into) = into {
                t.merges_into = Some(into.id.clone());
            }
        });
        let t = self.b.set_up(&made.id).await.unwrap();
        let wt = t.worktree_path.clone().unwrap();
        let file = format!("{}.txt", title.to_lowercase());
        std::fs::write(format!("{wt}/{file}"), format!("{title}\n")).unwrap();
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-q", "-m", title]);
        if push {
            git(
                &wt,
                &["push", "-q", "-u", "origin", t.branch.as_deref().unwrap()],
            );
        }
        self.task(&t.id)
    }

    /// A task with work, in In review (merging into `into`).
    async fn with_work(&self, p: &ProjectRow, title: &str, into: Option<&Task>) -> Task {
        let t = self.level(p, title, None, into, false).await;
        self.change(&t.id, |c| c.status = Some(Status::InReview));
        self.task(&t.id)
    }

    fn task(&self, id: &str) -> Task {
        self.areas
            .db
            .read(|c| task_repo::get(c, id))
            .unwrap()
            .unwrap()
    }

    fn rows(&self, p: &ProjectRow) -> Vec<Task> {
        self.areas
            .db
            .read(|c| task_repo::project_tasks(c, &p.id))
            .unwrap()
    }

    /// Writes columns as they are, no derived ones, no reactor (wait.ts's `change`).
    fn change(&self, id: &str, f: impl FnOnce(&mut TaskColumns)) {
        let mut c = TaskColumns::default();
        f(&mut c);
        self.areas
            .db
            .tx(|tx| task_repo::write(tx, id, &c, AT))
            .unwrap();
    }

    async fn update(
        &self,
        id: &str,
        patch: Value,
        by: &Actor,
    ) -> Result<Task, huntaway_board::Fail> {
        let patch: TaskPatch = serde_json::from_value(patch).unwrap();
        self.areas.tasks_update(id, &patch, by).await
    }

    /// The user's move, and what follows.
    async fn moved(&self, id: &str, patch: Value) {
        self.update(id, patch, &Actor::User).await.unwrap();
        self.settle().await;
    }

    /// The last message the task's agent was sent.
    fn last_prompt(&self, id: &str) -> String {
        self.readers
            .last_user_message(id)
            .unwrap()
            .map(|m| m.text)
            .unwrap_or_default()
    }

    /// The task's notices: its thread's and the git area's.
    fn notices(&self, id: &str) -> Vec<String> {
        let mut out: Vec<String> = self
            .threads
            .stored(id)
            .unwrap()
            .entries
            .into_iter()
            .filter_map(|e| match e.item {
                Item::Notice(n) => Some(n.text),
                _ => None,
            })
            .collect();
        out.extend(self.b.notices(id));
        out
    }

    fn told(&self, id: &str, text: &str) -> bool {
        self.notices(id).iter().any(|n| n == text)
    }

    /// The task's merge approval cards: their ids and how each stands.
    fn cards(&self, id: &str) -> Vec<(String, String)> {
        self.threads
            .stored(id)
            .unwrap()
            .requests
            .into_iter()
            .filter_map(|r| match r {
                ThreadRequest::Question(q)
                    if q.metadata.as_ref().and_then(|m| m.get("merge_approval"))
                        == Some(&json!(true)) =>
                {
                    let state = match &q.resolution {
                        None => "pending".to_owned(),
                        Some(r) if r.outcome == RequestResolutionOutcome::Answer => {
                            "answered".to_owned()
                        }
                        Some(r) => r.message.clone().unwrap_or_default(),
                    };
                    Some((q.id.clone(), state))
                }
                _ => None,
            })
            .collect()
    }

    /// A run of `task`'s agent that does its turn and ends well, as the follower would end it.
    async fn runs_well(&self, id: &str) {
        let run = self
            .repo
            .insert(&NewRun {
                id: uuid::Uuid::new_v4().to_string(),
                task_id: id.into(),
                kind: RunKind::Prompt,
                hops: 0,
                created_at: AT.into(),
            })
            .unwrap();
        self.repo.set_phase(&run.id, RunPhase::Running).unwrap();
        let folder = self.dir.folder(&run.id);
        folder.make().unwrap();
        self.dir.write_header(&run.id).unwrap();
        folder.write_prompt("").unwrap();
        self.change(id, |c| c.running = Some(true));
        let line =
            json!({"type": "result", "subtype": "success", "is_error": false, "result": "Done",
            "session_id": "s1", "total_cost_usd": 0, "usage": {}})
            .to_string();
        std::fs::write(folder.file("out.jsonl"), format!("{line}\n")).unwrap();
        let end = std::fs::metadata(folder.file("out.jsonl")).unwrap().len();
        let row = self.repo.get(&run.id).unwrap().unwrap();
        self.output.handle(&row, &line, end).await.unwrap();
        self.ends
            .ended(&RunExited {
                run: run.id.clone(),
                task: id.into(),
                exit: huntaway_platform::changes::RunExitStatus {
                    code: Some(0),
                    signal: None,
                    error: None,
                },
                error_tail: String::new(),
            })
            .await;
        self.settle().await;
    }

    fn profile_of(&self, p: &ProjectRow) -> String {
        p.profile_id.clone()
    }
}

fn status(t: &Task) -> (Status, bool) {
    (t.status, t.merging)
}

fn rev(dir: &str, r: &str) -> String {
    git(dir, &["rev-parse", r])
}

/// The subjects of the commits on `rev` that `base` doesn't have, oldest first.
fn own(repo: &str, base: &str, rev: &str) -> Vec<String> {
    git(
        repo,
        &["log", "--reverse", "--format=%s", &format!("{base}..{rev}")],
    )
    .lines()
    .filter(|l| !l.is_empty())
    .map(str::to_owned)
    .collect()
}

/// Squash `t`'s branch (as on origin) into origin's master, as GitHub's squash merge does.
fn squash_merge(repo: &str, t: &Task) {
    git(repo, &["fetch", "-q", "origin"]);
    let branch = t.branch.clone().unwrap();
    let tree = git(repo, &["rev-parse", &format!("origin/{branch}^{{tree}}")]);
    let sha = git(
        repo,
        &[
            "commit-tree",
            &tree,
            "-p",
            "origin/master",
            "-m",
            &format!("{} (#1)", t.title),
        ],
    );
    git(
        repo,
        &["push", "-q", "origin", &format!("{sha}:refs/heads/master")],
    );
}

/// What a refusal said: its detail or reason.
fn failure<T: std::fmt::Debug>(r: Result<T, huntaway_board::Fail>) -> String {
    match r {
        Ok(v) => panic!("it succeeded: {v:?}"),
        Err(e) => huntaway_flow::writes::FlowError::Board(e).text(),
    }
}

// ---- the merge queue (Merges.test.ts) -----------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn ready_for_merge_queues_the_merge_even_before_agents_can_run() {
    let w = World::new(true);
    let (p, _, _) = w.project(false);
    let t = w.with_work(&p, "a", None).await;
    w.moved(&t.id, json!({"status": "ready_for_merge"})).await;
    let now = w.task(&t.id);
    assert_eq!(
        (now.status, now.merging, now.running),
        (Status::ReadyForMerge, true, false)
    );
    assert!(w.told(
        &t.id,
        "Agents can't run on this host yet (no Claude Code or Codex found), so the task waits in the merge queue until they can"
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn tasks_merging_into_one_task_merge_one_at_a_time_in_a_lane_of_their_own() {
    let w = World::new(false);
    let (p, _, _) = w.project(false);
    let target = w.with_work(&p, "Target", None).await;
    let a = w.with_work(&p, "A", Some(&target)).await;
    let b = w.with_work(&p, "B", Some(&target)).await;
    let other = w.with_work(&p, "Other", None).await;
    w.moved(&a.id, json!({"status": "ready_for_merge"})).await;
    let prompt = w.last_prompt(&a.id);
    assert!(
        prompt.contains(&format!(
            "This task merges into X-1 (\"Target\", in review): its work goes onto X-1's branch `{}`",
            target.branch.clone().unwrap()
        )),
        "{prompt}"
    );
    // Its launch failed (no agent here): it waits on the user, still merging, and holds the lane.
    assert_eq!(status(&w.task(&a.id)), (Status::NeedsAttention, true));
    // B waits for A, which merges into the same branch...
    w.moved(&b.id, json!({"status": "ready_for_merge"})).await;
    assert_eq!(w.task(&b.id).status, Status::ReadyForMerge);
    assert_eq!(w.last_prompt(&b.id), "");
    // ...but a merge into the base branch doesn't.
    w.moved(&other.id, json!({"status": "ready_for_merge"}))
        .await;
    let said = w.last_prompt(&other.id);
    assert!(
        said.contains("Merge branch `ia/x-4-other` into `master`"),
        "{said}"
    );
    // A is done, so B merges.
    w.moved(&a.id, json!({"status": "done"})).await;
    assert!(w.last_prompt(&b.id).contains("This task merges into X-1"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merge_that_needs_changes_lets_the_queue_go_and_rejoins_it_at_the_back() {
    let w = World::new(false);
    let (p, _, _) = w.project(false);
    let a = w.with_work(&p, "a", None).await;
    let b = w.with_work(&p, "b", None).await;
    w.change(&a.id, |c| {
        c.status = Some(Status::ReadyForMerge);
        c.merging = Some(true);
        c.running = Some(true);
        c.position = Some(1.0);
    });
    w.change(&b.id, |c| {
        c.status = Some(Status::ReadyForMerge);
        c.merging = Some(true);
        c.position = Some(2.0);
    });
    w.merges.reconcile_lane(Some(&p.id)).await;
    assert_eq!(w.last_prompt(&b.id), "");
    let agent = Actor::Agent {
        task_id: Some(a.id.clone()),
    };
    // Only a merging task whose agent is merging it steps out: B, waiting its turn, doesn't (checked before A steps out,
    // which lets the queue start B's merge).
    assert!(
        w.update(
            &b.id,
            json!({"status": "in_progress", "remerge": true}),
            &Actor::User
        )
        .await
        .is_err()
    );
    // And only into In progress.
    assert!(
        w.update(
            &a.id,
            json!({"status": "in_review", "remerge": true}),
            &agent
        )
        .await
        .is_err()
    );
    let out = w
        .update(
            &a.id,
            json!({"status": "in_progress", "remerge": true}),
            &agent,
        )
        .await
        .unwrap();
    assert_eq!(
        (out.status, out.merging, out.remerge),
        (Status::InProgress, false, true)
    );
    w.settle().await;
    assert!(w.told(
        &a.id,
        "Stepped out of the merge queue to make changes; it rejoins the queue when its agent is done"
    ));
    // B merges while A makes its changes.
    assert!(w.last_prompt(&b.id).contains("Merge branch"));
    // Done, A rejoins the back of the queue rather than going to In review.
    w.change(&a.id, |c| c.running = Some(false));
    w.runs_well(&a.id).await;
    let back = w.task(&a.id);
    assert_eq!(
        (back.status, back.merging, back.remerge),
        (Status::ReadyForMerge, true, false)
    );
    assert!(
        w.told(&a.id, "Back in the merge queue"),
        "{:?}",
        w.notices(&a.id)
    );
    // B (its launch failed: it waits on the user, still merging) holds the lane: A isn't asked to merge.
    assert_eq!(w.last_prompt(&a.id), "");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_to_a_task_queued_behind_another_merge_is_refused() {
    let w = World::new(false);
    let (p, _, _) = w.project(false);
    let a = w.with_work(&p, "a", None).await;
    let b = w.with_work(&p, "b", None).await;
    w.change(&a.id, |c| {
        c.status = Some(Status::ReadyForMerge);
        c.merging = Some(true);
        c.running = Some(true);
        c.position = Some(1.0);
    });
    w.change(&b.id, |c| {
        c.status = Some(Status::ReadyForMerge);
        c.merging = Some(true);
        c.position = Some(2.0);
    });
    let sent = w.runs.send(&b.id, Outgoing::user("hi")).await;
    let why = sent.unwrap_err().first_line();
    assert!(
        why.contains("this task is queued to merge after \"a\""),
        "{why}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merge_that_cant_be_asked_for_needs_attention_and_holds_its_lane() {
    let w = World::new(false);
    let (p, _, _) = w.project(false);
    let target = w.with_work(&p, "Target", None).await;
    let a = w.with_work(&p, "A", Some(&target)).await;
    // Its target has no branch any more: it can't say where to merge.
    w.change(&target.id, |c| c.branch = Some(None));
    w.moved(&a.id, json!({"status": "ready_for_merge"})).await;
    let t = w.task(&a.id);
    assert_eq!(
        (t.status, t.merging, t.attention_reason.as_deref()),
        (
            Status::NeedsAttention,
            true,
            Some(
                "Couldn't start the merge: X-1, which this task merges into, has no branch yet: start it (or set up its worktree) first"
            )
        )
    );
}

// ---- the merge gate ------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_merge_waits_for_the_users_approval_of_its_summary_and_doesnt_hold_the_lane() {
    let w = World::new(false);
    let (p, _, _) = w.project(false);
    w.b.update_profile(&w.profile_of(&p), |pr| {
        pr.merge_approval = true;
        pr.telemetry = true;
    });
    let config = ServerConfig::test(w._tmp.path());
    let identity = Identity::load(&DataDir::at(w._tmp.path()), &config).unwrap();
    let telemetry = Telemetry::new(w.b.db.clone(), Host::of(&config, &identity), None);
    let clickhouse = json!({"url": "http://127.0.0.1:9"});
    telemetry
        .update(&serde_json::from_value(clickhouse).unwrap())
        .unwrap();
    w.b.db.set_telemetry(telemetry);
    let t = w.with_work(&p, "a", None).await;
    // Not merging, it can't merge either.
    let reads = w.b.reads.clone();
    assert!(
        huntaway_git::github::merge_gate::blocked(&reads, &t.id)
            .unwrap_or("")
            .contains("merges in this project need the user's approval")
    );
    // Moved to Ready for merge, its agent summarises the merge, out of the merge queue.
    w.update(&t.id, json!({"status": "ready_for_merge"}), &Actor::User)
        .await
        .unwrap();
    w.areas.changes.idle().await;
    let now = w.task(&t.id);
    assert_eq!(
        (now.status, now.merging, now.merge_approval),
        (
            Status::ReadyForMerge,
            true,
            Some(TaskMergeApproval::Pending)
        )
    );
    assert!(w.last_prompt(&t.id).contains("Do not merge yet"));
    assert!(
        huntaway_git::github::merge_gate::blocked(&reads, &t.id)
            .unwrap_or("")
            .starts_with("Merging is disabled: the user hasn't approved this merge yet")
    );
    w.settle().await;
    // Once its summary run ends, the user is asked.
    w.change(&t.id, |c| {
        c.status = Some(Status::ReadyForMerge);
        c.attention_reason = Some(None);
    });
    w.runs_well(&t.id).await;
    let now = w.task(&t.id);
    assert_eq!(
        (
            now.status,
            now.merging,
            now.merge_approval,
            now.attention_reason.as_deref()
        ),
        (
            Status::NeedsAttention,
            true,
            Some(TaskMergeApproval::Pending),
            Some("Approve or deny the merge")
        )
    );
    let cards = w.cards(&t.id);
    assert_eq!(
        cards.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(),
        ["pending"]
    );
    // It doesn't hold the merge slot meanwhile: another, approved, merges.
    let other = w.with_work(&p, "b", None).await;
    w.change(&other.id, |c| {
        c.status = Some(Status::ReadyForMerge);
        c.merging = Some(true);
        c.merge_approval = Some(Some(TaskMergeApproval::Approved));
    });
    w.merges.reconcile_lane(Some(&p.id)).await;
    assert!(
        w.last_prompt(&other.id)
            .contains("The user approved the merge.")
    );
    w.settle().await;
    w.moved(&other.id, json!({"status": "done"})).await;
    // Approved, it merges.
    let card = cards[0].0.clone();
    let approve = Answer {
        choices: vec!["Approve".into()],
        text: None,
    };
    w.questions.answer(&t.id, &card, &approve).await.unwrap();
    w.areas.changes.idle().await;
    let now = w.task(&t.id);
    assert_eq!(
        (now.merging, now.merge_approval),
        (true, Some(TaskMergeApproval::Approved))
    );
    assert!(
        w.last_prompt(&t.id)
            .contains("The user approved the merge.")
    );
    assert!(w.told(
        &t.id,
        "Merge approved: it merges once no other task in the project is merging"
    ));
    assert_eq!(
        w.cards(&t.id)
            .iter()
            .map(|c| c.1.as_str())
            .collect::<Vec<_>>(),
        ["answered"]
    );
    assert!(huntaway_git::github::merge_gate::blocked(&reads, &t.id).is_none());
    let deny = Answer {
        choices: vec!["Deny".into()],
        text: None,
    };
    assert!(
        w.questions.answer(&t.id, &card, &deny).await.is_err(),
        "answered once"
    );
    w.settle().await;
    // Leaving the merge, it needs approving again.
    let left = w
        .update(&t.id, json!({"status": "in_review"}), &Actor::User)
        .await
        .unwrap();
    assert_eq!(left.merge_approval, None);
    assert!(huntaway_git::github::merge_gate::blocked(&reads, &t.id).is_some());
    // 6.9: each merge an agent was asked for is in telemetry, not the summary asked for before it.
    let sent: Vec<Value> =
        w.b.db
            .read(|c| {
                c.prepare("SELECT row FROM telemetry_outbox ORDER BY id")?
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
            .iter()
            .map(|r| serde_json::from_str(r).unwrap())
            .filter(|r: &Value| r["event"] == "merge")
            .map(|r| json!([r["task_id"], r["outcome"], r["attrs"]]))
            .collect();
    let base = now.base_branch.clone().unwrap_or_default();
    let attrs = match base.as_str() {
        "" => json!({"approved": "true"}),
        base => json!({"approved": "true", "base": base}),
    };
    assert_eq!(
        sent,
        [
            json!([other.id, "requested", attrs]),
            json!([t.id, "requested", attrs]),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denied_merge_goes_back_to_review_and_moved_again_its_old_card_is_replaced() {
    let w = World::new(false);
    let (p, _, _) = w.project(false);
    // The project's setting wins over the profile's.
    w.b.update_profile(&w.profile_of(&p), |pr| pr.merge_approval = false);
    w.b.update_project(&p.id, |pr| pr.merge_approval = Some(true));
    let t = w.with_work(&p, "a", None).await;
    w.moved(&t.id, json!({"status": "ready_for_merge"})).await;
    // It can't step out of a queue it isn't in.
    w.change(&t.id, |c| c.running = Some(true));
    let agent = Actor::Agent {
        task_id: Some(t.id.clone()),
    };
    let step_out = w
        .update(
            &t.id,
            json!({"status": "in_progress", "remerge": true}),
            &agent,
        )
        .await;
    assert!(
        failure(step_out).contains("the merge hasn't been approved yet"),
        "step out"
    );
    w.change(&t.id, |c| {
        c.running = Some(false);
        c.status = Some(Status::ReadyForMerge);
        c.attention_reason = Some(None);
    });
    w.runs_well(&t.id).await;
    let card = w.cards(&t.id)[0].0.clone();
    let deny = Answer {
        choices: vec!["Deny".into()],
        text: None,
    };
    let denied = w.questions.answer(&t.id, &card, &deny).await.unwrap();
    assert_eq!(
        (
            denied.status,
            denied.merging,
            denied.merge_approval,
            denied.running
        ),
        (Status::InReview, false, None, false)
    );
    assert!(w.told(&t.id, "Merge denied: back in review"));
    w.settle().await;
    // Moved there again, then again while it waits: the old card goes and it's summarised again.
    w.moved(&t.id, json!({"status": "ready_for_merge"})).await;
    w.change(&t.id, |c| {
        c.status = Some(Status::ReadyForMerge);
        c.attention_reason = Some(None);
    });
    w.runs_well(&t.id).await;
    w.moved(&t.id, json!({"status": "in_review"})).await;
    w.moved(&t.id, json!({"status": "ready_for_merge"})).await;
    assert_eq!(
        w.task(&t.id).merge_approval,
        Some(TaskMergeApproval::Pending)
    );
    assert_eq!(
        w.cards(&t.id)
            .iter()
            .map(|c| c.1.as_str())
            .collect::<Vec<_>>(),
        ["answered", "Replaced by a later question"]
    );
}

// ---- stacks (Stacks.test.ts) ---------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_level_merges_once_restacked_into_where_the_level_below_went() {
    let w = World::new(false);
    let (p, repo, _) = w.project(true);
    let low = w.level(&p, "Low", None, None, true).await;
    let up = w.level(&p, "Up", Some(&low), None, true).await;
    w.change(&up.id, |c| c.status = Some(Status::InReview));
    w.moved(&up.id, json!({"status": "ready_for_merge"})).await;
    assert_eq!(w.last_prompt(&up.id), "");
    assert!(
        w.told(&up.id, "Waits for X-1, which it lands after, to be merged"),
        "{:?}",
        w.notices(&up.id)
    );
    squash_merge(&repo, &low);
    w.moved(&low.id, json!({"status": "done"})).await;
    let said = w.last_prompt(&up.id);
    assert!(
        said.contains(
            "into `master`. This task landed after X-1, which is merged: its branch was restacked"
        ),
        "{said}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restacked_levels_agent_is_told_it_goes_where_the_level_below_went() {
    let w = World::new(false);
    let (p, repo, _) = w.project(true);
    let low = w.level(&p, "Low", None, None, true).await;
    let up = w.level(&p, "Up", Some(&low), None, true).await;
    let prompts = Prompts::new(w.b.db.clone(), &w.b.data, &w.b.data, Some(w.b.base.clone()));
    let threads = StackThreads::new(w.areas.clone());
    prompts.set_stack_threads(Arc::new(move |id| threads.thread(id).ok()));
    let told = async || prompts.system(&up.id, &RunTold::default()).await.unwrap();
    // While Low is open: stacked on its branch.
    let text = told().await;
    let on = format!("`{}` is that task's branch", low.branch.as_deref().unwrap());
    assert!(text.contains(&on), "{text}");
    assert!(
        text.contains("It lands after that task, on its own"),
        "{text}"
    );
    squash_merge(&repo, &low);
    w.moved(&low.id, json!({"status": "done"})).await;
    let t = w.task(&up.id);
    assert_eq!(
        (t.restack, t.base_branch.as_deref()),
        (None, Some("master"))
    );
    let text = told().await;
    assert!(!text.contains("is that task's branch"), "{text}");
    assert!(
        !text.contains("don't merge this task into that task's branch"),
        "{text}"
    );
    assert!(text.contains("branched from `master`"), "{text}");
    // It's in the stack all the same, whose thread it hands stack work to.
    assert!(
        text.contains("This task is level 2 of 2 of a stack (\"Low\")"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_level_can_be_talked_to_without_holding_a_merge_slot() {
    let w = World::new(false);
    let (p, _, _) = w.project(true);
    let low = w.level(&p, "Low", None, None, true).await;
    let up = w.level(&p, "Up", Some(&low), None, true).await;
    w.change(&up.id, |c| c.status = Some(Status::InReview));
    w.update(&up.id, json!({"status": "ready_for_merge"}), &Actor::User)
        .await
        .unwrap();
    w.runs
        .send(&up.id, Outgoing::user("a question"))
        .await
        .unwrap();
    let t = w.task(&up.id);
    assert_eq!(
        (t.status, t.merging, t.remerge),
        (Status::InProgress, false, true)
    );
    assert!(active_merge(&w.rows(&p), None, &Default::default()).is_none());
    w.settle().await;
    assert!(w.told(
        &up.id,
        "Out of Ready for merge while its agent works: it goes back to waiting for the task it lands after when it's done"
    ));
}

async fn levels_on_a_gone_level_go_where_it_was_going(deleted: bool) {
    let w = World::new(false);
    let (p, repo, remote) = w.project(true);
    let low = w.level(&p, "Low", None, None, true).await;
    let up = w.level(&p, "Up", Some(&low), None, true).await;
    let top = w.level(&p, "Top", Some(&up), None, true).await;
    w.change(&up.id, |c| c.status = Some(Status::InReview));
    if deleted {
        let row = w.b.get(&low.id);
        w.b.worktrees.for_deletion(&row, false).await;
        w.areas
            .tasks_delete(&low.id, false, &Actor::User)
            .await
            .unwrap();
    } else {
        w.update(
            &low.id,
            json!({"status": "done", "resolution": "wont_fix"}),
            &Actor::User,
        )
        .await
        .unwrap();
    }
    w.settle().await;
    let t = w.task(&up.id);
    let rows = w.rows(&p);
    assert_eq!(
        (t.status, stack_state(&rows, &t), merge_held(&rows, &t)),
        (
            Status::NeedsAttention,
            if deleted {
                StackState::Deleted
            } else {
                StackState::Closed
            },
            true
        )
    );
    let reason = t.attention_reason.clone().unwrap_or_default();
    assert!(
        reason.contains(if deleted {
            "X-1, which this task lands after, was deleted"
        } else {
            "X-1, which this task lands after, was closed without being merged"
        }),
        "{reason}"
    );
    // Top, stacked on Up, isn't held.
    assert_eq!(w.task(&top.id).status, Status::Todo);
    w.targets.set_target(&up.id, "onward").await.unwrap();
    w.settle().await;
    let t = w.task(&up.id);
    assert_eq!(
        (
            t.status,
            t.restack,
            t.base_branch.as_deref(),
            matches!(t.start_from, Some(StartFrom::Commit { .. })),
            merge_held(&w.rows(&p), &t)
        ),
        (Status::InReview, None, Some("master"), true, false)
    );
    let branch = t.branch.clone().unwrap();
    // Without Low's commit, on its remote too; and Top follows it.
    assert_eq!(own(&repo, "master", &branch), ["Up"]);
    assert_eq!(git(&remote, &["rev-parse", &branch]), rev(&repo, &branch));
    assert_eq!(
        own(&repo, "master", top.branch.as_deref().unwrap()),
        ["Up", "Top"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn levels_on_a_closed_level_go_where_it_was_going_without_its_commits() {
    levels_on_a_gone_level_go_where_it_was_going(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn levels_on_a_deleted_level_go_where_it_was_going_without_its_commits() {
    levels_on_a_gone_level_go_where_it_was_going(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_level_on_a_closed_level_can_take_its_place() {
    let w = World::new(false);
    let (p, repo, _) = w.project(true);
    let low = w.level(&p, "Low", None, None, true).await;
    let a = w.level(&p, "A", Some(&low), None, true).await;
    let b = w.level(&p, "B", Some(&low), None, true).await;
    w.moved(&low.id, json!({"status": "done", "resolution": "not_done"}))
        .await;
    // Not one of them: refused.
    let wrong = w.targets.set_target(&b.id, &low.id).await;
    assert!(
        failure(wrong).contains("must be one of the open tasks that are stacked on X-1"),
        "wrong"
    );
    w.targets.set_target(&b.id, &a.id).await.unwrap();
    w.settle().await;
    let ta = w.task(&a.id);
    let tb = w.task(&b.id);
    assert_eq!(
        (
            ta.restack,
            ta.base_branch.as_deref(),
            tb.restack,
            tb.base_branch.clone()
        ),
        (None, Some("master"), None, a.branch.clone())
    );
    assert_eq!(
        tb.start_from,
        Some(StartFrom::Task {
            task_id: a.id.clone()
        })
    );
    assert_eq!(own(&repo, "master", a.branch.as_deref().unwrap()), ["A"]);
    assert_eq!(
        own(&repo, "master", b.branch.as_deref().unwrap()),
        ["A", "B"]
    );
    assert_eq!(stack_state(&w.rows(&p), &tb), StackState::Open);
    assert!(
        w.told(&a.id, "Takes X-1's place: goes to master now"),
        "{:?}",
        w.notices(&a.id)
    );
    // Nothing held any more: nothing to choose.
    let nothing = w.targets.set_target(&b.id, "onward").await;
    assert!(failure(nothing).contains("there's nothing to choose"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_level_below_can_close_the_levels_on_it_too() {
    let w = World::new(false);
    let (p, _, _) = w.project(false);
    let low = w.level(&p, "Low", None, None, false).await;
    let up = w.level(&p, "Up", Some(&low), None, false).await;
    w.moved(&low.id, json!({"status": "done", "resolution": "wont_fix"}))
        .await;
    w.targets.set_target(&up.id, "close").await.unwrap();
    let t = w.task(&up.id);
    assert_eq!(
        (t.status, t.resolution),
        (Status::Done, Some(Resolution::WontFix))
    );
    assert!(w.told(&up.id, "Closed as X-1 was"));
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_the_target_holds_the_tasks_merging_into_it_until_the_user_says_where_they_go() {
    let w = World::new(false);
    let (p, repo, _) = w.project(false);
    let target = w.level(&p, "Target", None, None, false).await;
    let a = w.level(&p, "A", None, Some(&target), false).await;
    assert_eq!(a.base_branch, target.branch);
    let branch = a.branch.clone().unwrap();
    assert_eq!(
        git(
            &repo,
            &["config", &format!("branch.{branch}.gh-merge-base")]
        ),
        target.branch.clone().unwrap()
    );
    w.change(&a.id, |c| c.status = Some(Status::InReview));
    w.moved(
        &target.id,
        json!({"status": "done", "resolution": "wont_fix"}),
    )
    .await;
    let held = "X-1, which this task merges into, was closed without being merged: choose where it merges now";
    let t = w.task(&a.id);
    assert_eq!(
        (t.status, t.attention_reason.as_deref()),
        (Status::NeedsAttention, Some(held))
    );
    assert!(w.told(&a.id, held));
    // Onward: where X-1 was going, the base branch; it remembers it may carry X-1's commits.
    w.targets.set_target(&a.id, "onward").await.unwrap();
    let t = w.task(&a.id);
    assert_eq!(
        (t.status, t.merges_into.clone(), t.base_branch.clone()),
        (Status::InReview, None, None)
    );
    assert_eq!(
        t.carries,
        Some(Carries {
            key: Some("X-1".into()),
            commit: Some(rev(&repo, &start_ref(&a.id)))
        })
    );
    assert!(w.told(&a.id, "Merges into master now, instead of X-1"));
    // Its branch goes to the base branch's pull requests now.
    assert_eq!(
        git(
            &repo,
            &[
                "config",
                "--default",
                "",
                &format!("branch.{branch}.gh-merge-base")
            ]
        ),
        ""
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_stack_merges_bottom_first_as_one_run_once_each_is_through_review() {
    let w = World::new(false);
    let (p, _, _) = w.project(false);
    let a = w.level(&p, "A", None, None, false).await;
    let b = w.level(&p, "B", Some(&a), None, false).await;
    let c = w.level(&p, "C", Some(&b), None, false).await;
    // Not through review yet.
    let early = w.targets.merge_stack(&b.id).await;
    assert!(
        failure(early).contains("The stack can't merge yet: \"A\" isn't started"),
        "early"
    );
    for t in [&a, &b, &c] {
        w.change(&t.id, |x| x.status = Some(Status::InReview));
    }
    w.change(&c.id, |x| {
        x.review = Some(Some(Review {
            thread_id: c.id.clone(),
            state: ReviewState::Issues,
            head: Some("x".into()),
            summary: None,
            issues: vec![],
            verdict: None,
            fixes: 0,
            extra_rounds: 0,
            updated_at: c.created_at.clone(),
            started_at: None,
            reviewers: vec![],
        }))
    });
    assert!(failure(w.targets.merge_stack(&a.id).await).contains("\"C\"'s review found issues"));
    w.change(&c.id, |x| x.review = Some(None));
    let moved = w.targets.merge_stack(&c.id).await.unwrap();
    assert_eq!(
        moved.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        [a.id.as_str(), b.id.as_str(), c.id.as_str()]
    );
    let run = moved[0].stack_run.clone();
    assert!(run.is_some());
    assert!(
        moved
            .iter()
            .all(|t| t.status == Status::ReadyForMerge && t.merging && t.stack_run == run)
    );
    assert!(moved[1].position > moved[0].position && moved[2].position > moved[1].position);
    assert!(w.told(
        &a.id,
        "Merging with its stack: 3 levels, bottom first, with nothing else merging between them"
    ));
    w.settle().await;
    // The bottom was asked to merge, told the levels above follow it.
    let said = w.last_prompt(&a.id);
    assert!(
        said.contains("the 2 levels above it merge right after this one"),
        "{said}"
    );
    // Its levels are in Ready for merge already.
    assert!(failure(w.targets.merge_stack(&a.id).await).contains("The stack can't merge yet"));
    // A task in no stack.
    let lone = w.level(&p, "Lone", None, None, false).await;
    assert!(failure(w.targets.merge_stack(&lone.id).await).contains("the task isn't in a stack"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restack_conflict_asks_the_agent_out_of_the_merge_and_a_failed_ask_needs_attention() {
    let w = World::new(false);
    let (p, _, _) = w.project(false);
    let t = w.with_work(&p, "a", None).await;
    w.change(&t.id, |c| {
        c.status = Some(Status::ReadyForMerge);
        c.merging = Some(true);
    });
    // Its agent can't be reached here (no ia-shim): the send registers its run, which then fails to launch.
    w.targets
        .ask_to_restack(
            &t.id,
            "Restack it, please",
            "Couldn't restack it onto master: conflict",
        )
        .await;
    let now = w.task(&t.id);
    assert_eq!(
        (now.merging, now.remerge),
        (false, true),
        "out of the merge queue meanwhile"
    );
    assert_eq!(w.last_prompt(&t.id), "Restack it, please");
    w.settle().await;
    // An archived project's task can't be sent anything: the ask fails, and it needs attention.
    let u = w.with_work(&p, "b", None).await;
    w.change(&u.id, |c| {
        c.status = Some(Status::ReadyForMerge);
        c.merging = Some(true);
    });
    w.b.update_project(&p.id, |pr| pr.archived_at = Some(AT.into()));
    w.targets
        .ask_to_restack(
            &u.id,
            "Restack it, please",
            "Couldn't restack it onto master: conflict",
        )
        .await;
    let now = w.task(&u.id);
    assert_eq!(
        (
            now.status,
            now.attention_reason.as_deref(),
            now.merging,
            now.remerge
        ),
        (
            Status::NeedsAttention,
            Some("Couldn't restack it onto master: conflict"),
            false,
            true
        )
    );
    assert!(w.told(&u.id, "Couldn't ask the agent to restack it"));
}

// ---- sets across repositories landing together (SetsLanding.test.ts) ---------------------------------------

impl World {
    /// Projects API, WEB and DOC of one profile, each on a repository of its own on master.
    fn set_projects(&self) -> Vec<ProjectRow> {
        let profile = self.b.profile("me");
        ["API", "WEB", "DOC"]
            .iter()
            .map(|k| {
                let repo = self.b.repo_on_master(None);
                self.b.project_in(&profile, &repo, k)
            })
            .collect()
    }

    /// A set led in `lead`, also in `also`: its tasks, the lead first.
    async fn create_set(&self, lead: &ProjectRow, title: &str, also: &[&ProjectRow]) -> Vec<Task> {
        let input: huntaway_protocol::contracts::NewTask = serde_json::from_value(json!({
            "project_id": lead.id, "title": title,
            "also_in": also.iter().map(|p| p.key.clone()).collect::<Vec<_>>(),
        }))
        .unwrap();
        let made = self.areas.tasks_create(&input, &Actor::User).await.unwrap();
        let mut all = vec![made.clone()];
        for p in also {
            let found = self
                .rows(p)
                .into_iter()
                .find(|t| t.lead_id == Some(Some(made.id.clone())) && t.title == title)
                .expect("a task of the set");
            all.push(found);
        }
        all
    }

    /// Sets up `t`'s worktree (on the set's branch), commits work in it, and puts it in In review.
    async fn set_work(&self, t: &Task) -> Task {
        let ready = self.b.set_up(&t.id).await.unwrap();
        git(
            ready.worktree_path.as_deref().unwrap(),
            &["commit", "-q", "--allow-empty", "-m", &t.title],
        );
        self.change(&t.id, |c| c.status = Some(Status::InReview));
        self.task(&t.id)
    }

    /// The board's change through `Tasks.change`, so the reactor sees it.
    async fn board_change(&self, id: &str, f: impl FnOnce(&mut TaskColumns)) {
        let mut c = TaskColumns::default();
        f(&mut c);
        self.areas
            .tasks_change(id, |_| Some(c), &Actor::Board)
            .await
            .unwrap();
        self.settle().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_set_in_ready_for_merge_waits_for_every_open_task_then_each_merges_in_its_own_queue() {
    let w = World::new(false);
    let ps = w.set_projects();
    let made = w
        .create_set(&ps[0], "API and client", &[&ps[1], &ps[2]])
        .await;
    let a = w.set_work(&made[0]).await;
    let f = w.set_work(&made[1]).await;
    assert_eq!(a.branch.as_deref(), Some("ia/api-1-api-and-client"));
    assert_eq!(f.branch, a.branch);
    // One closed as not done doesn't count.
    w.moved(
        &made[2].id,
        json!({"status": "done", "resolution": "not_done"}),
    )
    .await;
    // The lead in Ready for merge waits for the follower in review, and says so.
    w.moved(&a.id, json!({"status": "ready_for_merge"})).await;
    let now = w.task(&a.id);
    assert_eq!((now.status, now.merging), (Status::ReadyForMerge, true));
    assert_eq!(w.last_prompt(&a.id), "");
    assert!(w.told(
        &a.id,
        "Waits for the rest of its set before it merges: WEB-1 (In review). Once every open task of the set is in Ready for merge, each merges in its own project's queue"
    ), "{:?}", w.notices(&a.id));
    // The follower comes: both are asked to merge, each into its own repository's base branch.
    w.moved(&f.id, json!({"status": "ready_for_merge"})).await;
    let branch = a.branch.clone().unwrap();
    assert!(
        w.last_prompt(&a.id)
            .contains(&format!("Merge branch `{branch}` into `master`"))
    );
    assert!(
        w.last_prompt(&f.id)
            .contains(&format!("Merge branch `{branch}` into `master`"))
    );
    assert!(
        !w.notices(&f.id)
            .join("\n")
            .contains("Waits for the rest of its set")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merge_failing_once_others_of_the_set_merged_is_told_to_the_lead() {
    let w = World::new(false);
    let ps = w.set_projects();
    let made = w.create_set(&ps[0], "Three ways", &[&ps[1], &ps[2]]).await;
    let mut tasks = vec![];
    for t in &made {
        tasks.push(w.set_work(t).await);
    }
    for t in &tasks {
        w.moved(&t.id, json!({"status": "ready_for_merge"})).await;
    }
    let (a, f, d) = (&tasks[0], &tasks[1], &tasks[2]);
    // The lead and DOC-1 merge (their launches failed here: in Needs attention, still merging).
    w.moved(&a.id, json!({"status": "done"})).await;
    w.moved(&d.id, json!({"status": "done"})).await;
    // WEB-1's agent merges it and hands it to its project's workflow: no failure.
    w.board_change(&f.id, |c| {
        c.status = Some(Status::ReadyForMerge);
        c.attention_reason = Some(None);
        c.running = Some(true);
    })
    .await;
    w.board_change(&f.id, |c| {
        c.merging = Some(false);
        c.running = Some(false);
    })
    .await;
    assert!(!w.notices(&a.id).join("\n").contains("couldn't merge"));
    // Back in the merge, it fails.
    w.board_change(&f.id, |c| {
        c.merging = Some(true);
        c.running = Some(true);
    })
    .await;
    w.board_change(&f.id, |c| {
        c.status = Some(Status::NeedsAttention);
        c.attention_reason = Some(Some("Merge conflict in client.ts".into()));
        c.running = Some(false);
    })
    .await;
    assert!(w.told(
        &a.id,
        "WEB-1 couldn't merge, after API-1, DOC-1 of its set have merged: Merge conflict in client.ts. The set's tasks not merged yet wait until it's in Ready for merge again; settle it with WEB-1, or close it as not done"
    ), "{:?}", w.notices(&a.id));
    assert!(
        !w.notices(&f.id)
            .join("\n")
            .contains("couldn't merge, after")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_to_a_sets_task_waiting_for_the_rest_takes_it_out_of_ready_for_merge() {
    let w = World::new(false);
    let ps = w.set_projects();
    let made = w.create_set(&ps[0], "Talk", &[&ps[1]]).await;
    let a = w.set_work(&made[0]).await;
    w.set_work(&made[1]).await;
    w.moved(&a.id, json!({"status": "ready_for_merge"})).await;
    assert_eq!(w.task(&a.id).status, Status::ReadyForMerge);
    assert_eq!(w.last_prompt(&a.id), "");
    let _ = w.runs.send(&a.id, Outgoing::user("One more thing")).await;
    w.settle().await;
    let now = w.task(&a.id);
    assert_eq!((now.merging, now.remerge), (false, true));
    assert!(w.told(
        &a.id,
        "Out of Ready for merge while its agent works: it goes back to waiting for the rest of its set when it's done"
    ), "{:?}", w.notices(&a.id));
}

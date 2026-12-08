//! What the runs tests share (packages/testing's `TestRuns`, `fakeTask`, `fakeAgent`, `ensureShim`): the runs area on
//! a database in memory and a temp data folder, a task to hang runs on, a run as if ia-shim had started it with no
//! process behind it, the built ia-shim, and a line handler that hands the test each line.
#![allow(dead_code)]

pub mod board;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use huntaway_platform::changes::{Change, Changes, RunExitStatus};
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_runs::dir::RunDir;
use huntaway_runs::follower::RunFollower;
use huntaway_runs::output::{BoxFuture, HandleError, RunOutput};
use huntaway_runs::recovery::Recovery;
use huntaway_runs::repo::RunRepo;
use huntaway_runs::shim::{Shim, ShimConfig};
use huntaway_runs::{NewRun, Run, RunKind, RunPhase};
use huntaway_store::datadir::run::RunExit;
use tokio::sync::mpsc;

pub const AT: &str = "2026-11-12T00:00:00.000Z";
/// A pid no process has (above Linux's and macOS's maximum).
pub const DEAD_PID: i64 = 999_999_999;
/// This boot, as the tests' `RunDir` says it.
pub const BOOT: &str = "this-boot";

/// A line handler that hands each line on, and says which runs it let go.
pub struct Lines {
    lines: mpsc::UnboundedSender<String>,
    released: mpsc::UnboundedSender<String>,
    /// Saves each line's offset, as a real handler does in the line's transaction.
    pub repo: Mutex<Option<Arc<RunRepo>>>,
}

impl Lines {
    /// A handler, what it hands on, and the runs it lets go. With a repo, it saves each line's offset.
    pub fn new(
        repo: Option<Arc<RunRepo>>,
    ) -> (
        Arc<Lines>,
        mpsc::UnboundedReceiver<String>,
        mpsc::UnboundedReceiver<String>,
    ) {
        let (lines_tx, lines) = mpsc::unbounded_channel();
        let (released_tx, released) = mpsc::unbounded_channel();
        let output = Arc::new(Lines {
            lines: lines_tx,
            released: released_tx,
            repo: Mutex::new(repo),
        });
        (output, lines, released)
    }
}

impl RunOutput for Lines {
    fn handle<'a>(
        &'a self,
        run: &'a Run,
        line: &'a str,
        end: u64,
    ) -> BoxFuture<'a, Result<(), HandleError>> {
        Box::pin(async move {
            let _ = self.lines.send(line.to_owned());
            let repo = self.repo.lock().unwrap().clone();
            if let Some(repo) = repo {
                repo.save_offset(&run.id, end, None)?;
            }
            Ok(())
        })
    }

    fn released(&self, run: &Run) {
        let _ = self.released.send(run.id.clone());
    }
}

pub struct TestRuns {
    pub tmp: tempfile::TempDir,
    pub db: Arc<Db>,
    pub dir: Arc<RunDir>,
    pub repo: Arc<RunRepo>,
    pub shim: Arc<Shim>,
    pub changes: Arc<Changes<Change>>,
    pub follower: Arc<RunFollower>,
    pub recovery: Recovery,
    pub lines: mpsc::UnboundedReceiver<String>,
    pub released: mpsc::UnboundedReceiver<String>,
}

pub struct Options {
    pub shim_bin: Option<PathBuf>,
    pub agent_env: Vec<(String, Option<String>)>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            shim_bin: Some(PathBuf::from("/nonexistent/ia-shim")),
            agent_env: vec![],
        }
    }
}

impl TestRuns {
    pub fn new() -> TestRuns {
        TestRuns::with(Options::default())
    }

    pub fn with(options: Options) -> TestRuns {
        let tmp = tempfile::tempdir().unwrap();
        let db = Arc::new(Db::memory(Arc::new(Events::new())));
        let dir = Arc::new(RunDir::with_boot(
            tmp.path().join("runs"),
            Some(BOOT.into()),
            "0.1.0",
        ));
        let repo = Arc::new(RunRepo::new(db.clone()));
        let shim = Arc::new(Shim::new(
            dir.clone(),
            ShimConfig {
                shim_bin: options.shim_bin,
                exe: None,
                home: tmp.path().to_path_buf(),
                agent_env: options.agent_env,
                target_dir: None,
            },
        ));
        let changes = Arc::new(Changes::new());
        let (output, lines, released) = Lines::new(Some(repo.clone()));
        let follower = Arc::new(RunFollower::new(
            dir.clone(),
            repo.clone(),
            shim.clone(),
            changes.clone(),
            output,
        ));
        let recovery = Recovery::new(
            dir.clone(),
            repo.clone(),
            shim.clone(),
            follower.clone(),
            changes.clone(),
        );
        TestRuns {
            tmp,
            db,
            dir,
            repo,
            shim,
            changes,
            follower,
            recovery,
            lines,
            released,
        }
    }

    /// A task to hang runs on: a profile "p" (made once) and a task in no project, running.
    pub fn fake_task(&self) -> String {
        let task = uuid::Uuid::new_v4().to_string();
        self.db
            .tx(|tx| -> rusqlite::Result<()> {
                tx.execute(
                    "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ?1)",
                    [AT],
                )?;
                tx.execute(
                    "INSERT INTO tasks (id, profile_id, title, status, running, last_activity_at, created_at, updated_at)
                     VALUES (?1, 'p', 'A task', 'in_progress', 1, ?2, ?2, ?2)",
                    [&task, AT],
                )?;
                Ok(())
            })
            .unwrap();
        task
    }

    pub fn new_run(&self, task: &str, kind: RunKind) -> Run {
        self.repo
            .insert(&NewRun {
                id: uuid::Uuid::new_v4().to_string(),
                task_id: task.into(),
                kind,
                hops: 0,
                created_at: AT.into(),
            })
            .unwrap()
    }

    /// A run as if ia-shim had started it (a `running` row; a folder with `run.json`, a `prompt`, `out.jsonl` with
    /// `output` and, by default, `input.jsonl`), with no process behind it.
    pub fn fake_agent(&self, output: &str, offset: Option<u64>) -> FakeAgent {
        let task = self.fake_task();
        let run = self.new_run(&task, RunKind::Prompt);
        self.repo.set_phase(&run.id, RunPhase::Running).unwrap();
        if let Some(o) = offset {
            self.repo.save_offset(&run.id, o, None).unwrap();
        }
        let folder = self.dir.folder(&run.id);
        folder.make().unwrap();
        self.dir.write_header(&run.id).unwrap();
        folder.write_prompt("").unwrap();
        std::fs::write(folder.file("out.jsonl"), output).unwrap();
        folder.create_input().unwrap();
        FakeAgent {
            run: self.repo.get(&run.id).unwrap().unwrap(),
            dir: folder.path.clone(),
        }
    }

    /// The next change, which must be a `RunExited`: (run, task, exit, error tail).
    pub async fn exited(&self) -> (String, String, RunExitStatus, String) {
        let change = self.changes.take().await;
        self.changes.done();
        match change {
            Change::RunExited {
                run,
                task,
                exit,
                error_tail,
            } => (run, task, exit, error_tail),
            other => panic!("expected RunExited, got {other:?}"),
        }
    }

    pub async fn line(&mut self) -> String {
        self.lines.recv().await.unwrap()
    }

    pub fn lines_now(&mut self) -> Vec<String> {
        let mut out = vec![];
        while let Ok(l) = self.lines.try_recv() {
            out.push(l);
        }
        out
    }
}

pub struct FakeAgent {
    pub run: Run,
    pub dir: PathBuf,
}

impl FakeAgent {
    /// The agent writes these lines to its output.
    pub fn write(&self, lines: &[&str]) {
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        self.write_raw(&text);
    }

    pub fn write_raw(&self, text: &str) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(self.dir.join("out.jsonl"))
            .unwrap();
        f.write_all(text.as_bytes()).unwrap();
    }

    /// It exits: its shim writes `exit`, whole, by a rename.
    pub fn end(&self, code: Option<i64>, signal: Option<i64>) {
        let exit = RunExit {
            code,
            signal,
            error: None,
        };
        std::fs::write(
            self.dir.join(".exit.tmp"),
            serde_json::to_string(&exit).unwrap(),
        )
        .unwrap();
        std::fs::rename(self.dir.join(".exit.tmp"), self.dir.join("exit")).unwrap();
    }

    /// Its shim vanished without writing `exit`: `shim.pid` names a process that isn't running.
    pub fn shim_gone(&self) {
        std::fs::write(self.dir.join("shim.pid"), DEAD_PID.to_string()).unwrap();
    }

    pub fn input_closed(&self) -> bool {
        self.dir.join("input.closed").exists()
    }
}

/// An assistant message saying `text`, as a line of output.
pub fn said(text: &str) -> String {
    format!(
        r#"{{"type":"assistant","message":{{"role":"assistant","content":[{{"type":"text","text":"{text}"}}]}}}}"#
    )
}

/// The checkout's built ia-shim (`ensureShim`): `target/debug/ia-shim`, which a `cargo build` at the checkout's top
/// makes (its workspace, not this one); else built here into a target folder of its own (`target/runs-tests-shim`: the
/// outer cargo may hold the main one's lock). None without cargo.
pub fn ensure_shim() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let built = target_dir.join("debug/ia-shim");
    if built.is_file() {
        return Some(built);
    }
    let target = target_dir.join("runs-tests-shim");
    let built =
        std::process::Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
            .args(["build", "-q", "-p", "ia-shim"])
            .env("CARGO_TARGET_DIR", &target)
            .current_dir(root)
            .status()
            .ok()?;
    built
        .success()
        .then(|| target.join("debug/ia-shim"))
        .filter(|p| p.is_file())
}

/// The fake `claude` of this crate.
pub fn fake_claude() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_fake-claude"))
}

/// A process in a process group of its own, as ia-shim starts an agent, that has run `script` up to printing "ready";
/// reaped by a task of its own, which ends when it does.
pub async fn agent_process(script: &str) -> (i32, tokio::task::JoinHandle<()>) {
    use tokio::io::AsyncBufReadExt;
    let mut child = tokio::process::Command::new("sh")
        .args(["-c", script])
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id().unwrap() as i32;
    let mut out = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    while let Some(line) = out.next_line().await.unwrap() {
        if line == "ready" {
            break;
        }
    }
    let reaped = tokio::spawn(async move {
        let _ = child.wait().await;
        drop(out);
    });
    (pid, reaped)
}

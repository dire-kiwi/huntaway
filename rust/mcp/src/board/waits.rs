//! The `wait` tool's waiting (mcp/Wait.ts, mcp/wait/ended.ts and mcp/wait/command.ts; docs/plan/07-agents.md, `wait`;
//! docs/plan/inventory/03-mcp.md 2.8). An agent with nothing to do until something happens waits in the tool call;
//! meanwhile its task shows the wait (`Task.agent_wait`, the stored wait). The call returns at the first of: the end of
//! the wait period; a change of status of a task it watches, one deleted, or its review finishing; a subagent ending
//! (recorded on the stored wait by the run's output); the exit of its command; news about its pull request (recorded
//! by `PrWatch`, R5.3); a message sent to the agent; the run stopped or ended, or the task gone; the task moved
//! (`moved_to`); the run carrying on with other work (another board call, `call_made`; the agent giving up, `cancelled`;
//! another wait of the run, which takes its place).
//!
//! A wait subscribes to the board's events before it reads anything, and reads again on every event about its task or
//! one it watches, and every [`TICK`] for what no event announces. The stored wait is what a call retried after a
//! restart picks up. It is cleared when the call returns, but not when the server stops under it (the call's future
//! dropped).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::repo as task_repo;
use huntaway_board::{Areas, Fail};
use huntaway_protocol::contracts::{AgentWait, ReviewState, Status, Task, TaskKind, WaitTask};
use huntaway_store::rows::{project as project_rows, run as run_rows, task as task_rows};
use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::sync::{Notify, oneshot};

use super::common::told;
use super::links::Links;
use crate::Run;
use crate::hooks::McpHooks;
use crate::tool::{Caller, ToolError};

/// A wait's default period with tasks or a pull request to watch (seconds); the longest; the longest without tasks,
/// a command or a pull request; the longest with a command; the shortest.
pub const DEFAULT_SECS: f64 = 600.0;
pub const MAX_SECS: f64 = 3600.0;
pub const UNWATCHED_MAX_SECS: f64 = 30.0;
pub const COMMAND_MAX_SECS: f64 = 600.0;
pub const SHORTEST_SECS: f64 = 1.0;
/// How often a wait checks for what no task event announces (its run being stopped).
pub const TICK: Duration = Duration::from_secs(5);
/// How much of the end of a command's output the tool returns (bytes).
pub const OUTPUT_MAX: usize = 4000;

/// Why a wait ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Ended {
    Timeout,
    Tasks {
        tasks: Vec<String>,
        reviews: Vec<(String, ReviewState)>,
    },
    Subagent(Value),
    Message,
    Stopped,
    Resumed,
    Moved(Status),
    Command {
        code: Option<i32>,
        output: String,
    },
    PullRequest(Value),
}

/// What the tool's `ended` says.
pub fn ended_name(e: &Ended) -> &'static str {
    match e {
        Ended::Timeout => "timeout",
        Ended::Tasks { .. } => "tasks_changed",
        Ended::Subagent(_) => "subagent_finished",
        Ended::Message => "message",
        Ended::Stopped => "stopped",
        Ended::Resumed => "resumed",
        Ended::Moved(_) => "task_moved",
        Ended::Command { .. } => "command_exited",
        Ended::PullRequest(_) => "pull_request",
    }
}

fn review_ended(s: ReviewState) -> &'static str {
    match s {
        ReviewState::Running => "is running",
        ReviewState::Passed => "passed",
        ReviewState::Issues => "found issues",
        ReviewState::Failed => "failed",
        ReviewState::Stopped => "was stopped",
    }
}

/// What a pull request's news says (`prWatch/pr.ts` `note`).
pub fn pr_note(news: &Value) -> String {
    huntaway_git::github::pr_watch::pr::note(news)
}

/// What the tool tells the agent about how its wait ended, given the tasks it watched.
pub fn note(e: &Ended, watched: &[WaitTask]) -> String {
    let key = |id: &str| {
        watched
            .iter()
            .find(|w| w.id == id)
            .map(|w| w.key.clone())
            .unwrap_or_else(|| id.to_owned())
    };
    match e {
        Ended::PullRequest(news) => pr_note(news),
        Ended::Tasks { tasks, reviews } => {
            let mut parts = vec![];
            if !tasks.is_empty() {
                parts.push(format!(
                    "{} changed status",
                    tasks.iter().map(|t| key(t)).collect::<Vec<_>>().join(", ")
                ));
            }
            for (id, state) in reviews {
                parts.push(format!("{}'s review {}", key(id), review_ended(*state)));
            }
            format!("{} (see tasks).", parts.join("; "))
        }
        Ended::Moved(s) => format!("The task was moved to {} on the board.", s.as_str()),
        Ended::Command { code: Some(c), .. } => {
            format!("Your command exited with code {c} (see command.output).")
        }
        Ended::Command { code: None, .. } => {
            "Your command was ended by a signal (see command.output).".into()
        }
        Ended::Timeout => "The wait period is over. Check on what you were waiting for, and wait again if it isn't ready yet.".into(),
        Ended::Subagent(_) => "A subagent finished (see subagent).".into(),
        Ended::Message => "A message was sent to you; you'll read it once this call returns.".into(),
        Ended::Stopped => "The run was stopped.".into(),
        Ended::Resumed => "The wait ended because you carried on with other work (another tool call).".into(),
    }
}

/// What the note adds when the wait ended otherwise while its command ran.
pub const COMMAND_STOPPED: &str =
    "Your command hadn't exited, so it was stopped (its output so far is in command.output).";

/// How long a new wait asked for lasts (seconds), or why it doesn't start (`period`).
pub fn period(
    seconds: Option<f64>,
    tasks: usize,
    command: Option<&str>,
    pull_request: bool,
) -> Result<f64, String> {
    let has_command = command.is_some_and(|c| !huntaway_prompts::js::trim(c).is_empty());
    let unwatched = tasks == 0 && !has_command && !pull_request;
    let max = if unwatched {
        UNWATCHED_MAX_SECS
    } else if has_command {
        COMMAND_MAX_SECS
    } else {
        MAX_SECS
    };
    let Some(secs) = seconds else {
        return Ok(if unwatched {
            UNWATCHED_MAX_SECS
        } else {
            DEFAULT_SECS
        });
    };
    if unwatched && secs > max {
        let max = crate::js::number(&serde_json::Number::from_f64(max).unwrap_or(30.into()));
        return Err(format!(
            "The wait didn't start: without a command, tasks or a pull request, a wait lasts {max} seconds at most, because little but a \
message or a subagent can end it early, so it would carry on long after what you're waiting for is ready. Either give the \
pull_request you're waiting on (its checks, reviews or merge), a command that exits once it's ready (e.g. 'until curl -sf \
https://example.com/health; do sleep 15; done'), list the tasks you're waiting for in tasks, or wait {max} seconds at a \
time, checking in between."
        ));
    }
    Ok(secs.max(SHORTEST_SECS).min(max))
}

/// The wait stored for the call `call`, if it's that call again (retried after a restart).
pub fn resuming<'a>(task: &'a Task, call: &str) -> Option<&'a AgentWait> {
    task.agent_wait.as_ref().filter(|w| w.call_id == call)
}

/// The facts of a watched task the check reads.
#[derive(Debug, Clone, PartialEq)]
pub struct Watched {
    pub status: Status,
    pub review: Option<(ReviewState, String)>,
}

/// Whether the watched tasks end the wait (`tasksChanged`).
pub fn tasks_changed(watched: &[WaitTask], now: impl Fn(&str) -> Option<Watched>) -> Option<Ended> {
    let mut changed = vec![];
    let mut reviews = vec![];
    for w in watched {
        let t = now(&w.id);
        if t.as_ref().is_none_or(|t| t.status != w.status) {
            changed.push(w.id.clone());
        }
        if let (Some(review_at), Some((state, updated_at))) =
            (&w.review_at, t.as_ref().and_then(|t| t.review.clone()))
            && state != ReviewState::Running
            && review_at.as_deref() != Some(updated_at.as_str())
        {
            reviews.push((w.id.clone(), state));
        }
    }
    if changed.is_empty() && reviews.is_empty() {
        return None;
    }
    Some(Ended::Tasks {
        tasks: changed,
        reviews,
    })
}

// ---- the command ---------------------------------------------------------------------------------------------------

/// The watchdog: a subshell that waits on the command's stdin and kills the group once that closes (`LAUNCH`).
pub const LAUNCH: &str =
    r#"exec 3<&0 </dev/null 2>&1; (read -r _ <&3; kill -KILL 0) & exec 3<&-; exec bash -c "$1""#;

/// The end of a command's output so far: its last bytes and how many there were in all.
#[derive(Debug, Default, Clone)]
struct Tail {
    bytes: Vec<u8>,
    total: usize,
}

impl Tail {
    fn append(&mut self, chunk: &[u8]) {
        self.bytes.extend_from_slice(chunk);
        if self.bytes.len() > OUTPUT_MAX {
            let cut = self.bytes.len() - OUTPUT_MAX;
            self.bytes.drain(..cut);
        }
        self.total += chunk.len();
    }

    /// `tailText`: at most `OUTPUT_MAX` bytes, saying how much came before.
    fn text(&self) -> String {
        let out = String::from_utf8_lossy(&self.bytes).into_owned();
        if self.total > OUTPUT_MAX {
            format!("… [{} bytes before this]\n{out}", self.total - OUTPUT_MAX)
        } else {
            out
        }
    }
}

/// A wait's command while it runs: its process group is killed when this is dropped.
struct RunningCommand {
    pgid: Option<i32>,
    tail: Arc<Mutex<Tail>>,
    exited: Option<oneshot::Receiver<(Option<i32>, String)>>,
    _stdin: Option<tokio::process::ChildStdin>,
}

impl RunningCommand {
    fn so_far(&self) -> String {
        self.tail.lock().unwrap_or_else(|e| e.into_inner()).text()
    }
}

impl Drop for RunningCommand {
    fn drop(&mut self) {
        if let Some(pgid) = self.pgid {
            // SAFETY: kill(2) with a negative pid signals the group; one that is gone gives ESRCH, ignored.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
}

fn start_command(
    command: &str,
    cwd: &str,
    env: &[(String, Option<String>)],
) -> Result<RunningCommand, ToolError> {
    let mut cmd = tokio::process::Command::new("bash");
    cmd.args(["-c", LAUNCH, "issue-agent-wait", command])
        .current_dir(cwd)
        .process_group(0)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(false);
    for (k, v) in env {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| ToolError::other(format!("running the command in {cwd}: {e}")))?;
    let pgid = child.id().map(|p| p as i32);
    let stdin = child.stdin.take();
    let mut stdout = child.stdout.take();
    let tail = Arc::new(Mutex::new(Tail::default()));
    let (done_tx, done_rx) = oneshot::channel();
    let reading_tail = tail.clone();
    tokio::spawn(async move {
        let reading = async {
            if let Some(out) = stdout.as_mut() {
                let mut buf = [0u8; 8192];
                loop {
                    match out.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => reading_tail
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .append(&buf[..n]),
                    }
                }
            }
        };
        let (status, ()) = tokio::join!(
            async {
                let s = child.wait().await;
                // Killed after the shell exits, as the group goes with what's left in it; then its output ends.
                if let Some(pgid) = pgid {
                    // SAFETY: as in `Drop`.
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                }
                s
            },
            reading
        );
        let code = status.ok().and_then(|s| s.code());
        let text = reading_tail
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .text();
        let _ = done_tx.send((code, text));
    });
    Ok(RunningCommand {
        pgid,
        tail,
        exited: Some(done_rx),
        _stdin: stdin,
    })
}

// ---- the service ---------------------------------------------------------------------------------------------------

/// What a new `wait` call asks for (the tool has resolved its tasks and had its command approved).
#[derive(Debug, Clone, Default)]
pub struct WaitRequest {
    pub reason: Option<String>,
    pub seconds: Option<f64>,
    pub tasks: Vec<WaitTask>,
    pub command: Option<String>,
    /// The pull request as the wait stores it (`WaitPr`, read before the wait starts).
    pub pull_request: Option<Value>,
}

/// How a wait ended.
#[derive(Debug, Clone)]
pub struct WaitOutcome {
    pub ended: Ended,
    /// The wait as it was when it ended, with what came in meanwhile.
    pub wait: AgentWait,
    /// The end of its command's output so far, if the wait ended some other way while the command ran.
    pub output: Option<String>,
}

pub struct WaitParts {
    pub areas: Arc<Areas>,
    pub links: Arc<dyn Links>,
    pub agent_env: Vec<(String, Option<String>)>,
}

/// A run's wait going on: what ends it as another wait of the run takes its place.
struct Going {
    seq: u64,
    supersede: Option<oneshot::Sender<()>>,
}

pub struct Wait {
    areas: Arc<Areas>,
    links: Arc<dyn Links>,
    agent_env: Vec<(String, Option<String>)>,
    going: Mutex<HashMap<String, Going>>,
    seq: std::sync::atomic::AtomicU64,
    /// The clock: the wall time at the start, moved on by tokio's (paused in tests).
    base_ms: i64,
    base: tokio::time::Instant,
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

fn millis_of(at: &str, now: i64) -> i64 {
    chrono::DateTime::parse_from_rfc3339(at)
        .map(|t| t.timestamp_millis())
        .unwrap_or(now)
}

impl Wait {
    pub fn new(parts: WaitParts) -> Wait {
        Wait {
            areas: parts.areas,
            links: parts.links,
            agent_env: parts.agent_env,
            going: Mutex::new(HashMap::new()),
            seq: std::sync::atomic::AtomicU64::new(0),
            base_ms: chrono::Utc::now().timestamp_millis(),
            base: tokio::time::Instant::now(),
        }
    }

    /// Now, in milliseconds since the epoch.
    pub fn now_ms(&self) -> i64 {
        self.base_ms + (tokio::time::Instant::now() - self.base).as_millis() as i64
    }

    fn get(&self, id: &str) -> Result<Option<Task>, ToolError> {
        self.areas.db.read(|c| task_repo::get(c, id)).map_err(told)
    }

    /// Writes the task's `agent_wait` and publishes it, if `decide` says so under the transaction.
    fn write_wait(
        &self,
        task: &str,
        decide: impl FnOnce(&Task) -> Option<Option<AgentWait>>,
    ) -> Result<(), ToolError> {
        let at = iso(self.now_ms());
        self.areas
            .db
            .tx(|tx| -> Result<(), Fail> {
                let Some(now) = task_repo::get(tx, task)? else {
                    return Ok(());
                };
                let Some(wait) = decide(&now) else {
                    return Ok(());
                };
                let columns = TaskColumns {
                    agent_wait: Some(wait),
                    ..TaskColumns::default()
                };
                task_repo::write(tx, task, &columns, &at)?;
                let after = task_repo::load(tx, task)?;
                let value =
                    serde_json::to_value(&after).map_err(|e| Fail::Defect(e.to_string()))?;
                tx.emit("task", [("task".to_owned(), value)]);
                Ok(())
            })
            .map_err(told)
    }

    /// The task's agent isn't waiting any more in the call `call`.
    pub fn clear(&self, task: &str, call: &str) {
        let done = self.write_wait(task, |now| {
            (now.agent_wait.as_ref().map(|w| w.call_id.as_str()) == Some(call)).then_some(None)
        });
        if let Err(e) = done {
            tracing::warn!(module = "mcp", "clearing the wait of {task}: {}", e.message);
        }
    }

    /// Run `run` of `task` carried on with other work: its wait is over (`RunWaits.over`).
    pub fn over(&self, task: &str, run: &str) {
        let done = self.write_wait(task, |now| {
            (now.agent_wait.as_ref().map(|w| w.run_id.as_str()) == Some(run)).then_some(None)
        });
        if let Err(e) = done {
            tracing::warn!(module = "mcp", "ending the wait of {task}: {}", e.message);
        }
    }

    /// Where the task's agent works, and a wait's command runs: its worktree, its project's repository, or its
    /// profile's scratch folder.
    pub fn work_dir(&self, task: &Task) -> String {
        if task.kind == TaskKind::Review
            && let Some(parent) = &task.parent_id
            && let Ok(Some(p)) = self.get(parent)
            && let Some(path) = &p.worktree_path
            && p.worktree_state == huntaway_protocol::contracts::WorktreeState::Ready
        {
            return path.clone();
        }
        if let Some(path) = &task.worktree_path {
            return path.clone();
        }
        if let Some(p) = &task.project_id
            && let Ok(Some(project)) = self.areas.db.read(|c| project_rows::get(c, p))
        {
            return project.repo_path;
        }
        let scratch = self
            .areas
            .data
            .profile_dir(&task.profile_id)
            .join("scratch");
        let _ = std::fs::create_dir_all(&scratch);
        scratch.to_string_lossy().into_owned()
    }

    /// Whether the wait is over, other than by its deadline or its command.
    fn check(&self, task: &str, wait: &AgentWait) -> Result<Option<Ended>, ToolError> {
        let run = self
            .areas
            .db
            .read(|c| run_rows::get(c, &wait.run_id))
            .map_err(super::common::store_told)?;
        let Some(run) = run.filter(|r| r.stop == run_rows::StopState::None && r.is_live()) else {
            return Ok(Some(Ended::Stopped));
        };
        let Some(now) = self.get(task)? else {
            return Ok(Some(Ended::Stopped));
        };
        let Some(current) = resuming(&now, &wait.call_id) else {
            return Ok(Some(Ended::Resumed));
        };
        if let Some(to) = current.moved_to {
            return Ok(Some(Ended::Moved(to)));
        }
        let (queued, steers) = self
            .areas
            .db
            .read(|c| -> rusqlite::Result<_> {
                let q = task_rows::queued(c, task).map_err(store_sql)?;
                let s = task_rows::steers(c, task).map_err(store_sql)?;
                Ok((q, s))
            })
            .map_err(super::common::store_told)?;
        let queued: Vec<String> = queued
            .into_iter()
            .map(|q| q.text)
            .filter(|t| !huntaway_prompts::js::trim(t).is_empty())
            .collect();
        let steers = steers.iter().filter(|s| s.run_id == wait.run_id).count();
        if queued.len() > self.links.queued_for_turn_end(&run, &queued) || steers > 0 {
            return Ok(Some(Ended::Message));
        }
        if let Some(agent) = &current.subagent_finished {
            return Ok(Some(Ended::Subagent(agent.clone())));
        }
        if let Some(news) = current.pull_request.as_ref().and_then(|p| p.news.clone()) {
            return Ok(Some(Ended::PullRequest(news)));
        }
        if wait.tasks.is_empty() {
            return Ok(None);
        }
        let ids: Vec<String> = wait.tasks.iter().map(|w| w.id.clone()).collect();
        let found: HashMap<String, Task> = self
            .areas
            .db
            .read(|c| task_repo::get_many(c, &ids))
            .map_err(told)?
            .into_iter()
            .map(|t| (t.id.clone(), t))
            .collect();
        Ok(tasks_changed(&wait.tasks, |id| {
            found.get(id).map(|t| Watched {
                status: t.status,
                review: t.review.as_ref().map(|r| (r.state, r.updated_at.clone())),
            })
        }))
    }

    /// How the wait ended, and the end of its command's output so far if that hadn't exited.
    async fn wait_out(
        &self,
        task: &Task,
        wait: &AgentWait,
        changed: Arc<Notify>,
        superseded: &mut oneshot::Receiver<()>,
        read_now: bool,
    ) -> Result<Result<(Ended, Option<String>), ()>, ToolError> {
        let until = millis_of(&wait.until, self.now_ms());
        let mut command = match &wait.command {
            None => None,
            Some(c) => {
                let cwd = self.work_dir(task);
                let mut env = self.agent_env.clone();
                if let Some(tmp) = self.links.task_tmp(task) {
                    env.push(("TMPDIR".into(), Some(tmp)));
                }
                for (k, v) in self.links.gh_env(task).await? {
                    env.push((k, Some(v)));
                }
                Some(start_command(c, &cwd, &env)?)
            }
        };
        let mut exited = command.as_mut().and_then(|c| c.exited.take());
        // A pull request without news is read (straight away for a wait carried on after a restart) until there is
        // some, which `PrWatch` records on the stored wait: its task's event has the wait look again.
        let mut reads = wait.pull_request.as_ref().is_some_and(|p| p.news.is_none());
        let mut watching = std::pin::pin!(self.links.watch_pull_request(task, wait, read_now));
        let so_far = |c: &Option<RunningCommand>| c.as_ref().map(RunningCommand::so_far);
        loop {
            if let Some(ended) = self.check(&task.id, wait)? {
                return Ok(Ok((ended, so_far(&command))));
            }
            let left = until - self.now_ms();
            if left <= 0 {
                return Ok(Ok((Ended::Timeout, so_far(&command))));
            }
            let nap = Duration::from_millis(left as u64).min(TICK);
            tokio::select! {
                _ = changed.notified() => {}
                _ = tokio::time::sleep(nap) => {}
                _ = &mut *superseded => return Ok(Err(())),
                () = &mut watching, if reads => reads = false,
                done = async { exited.as_mut().expect("a command").await }, if exited.is_some() => {
                    let (code, output) = done.unwrap_or((None, String::new()));
                    return Ok(Ok((Ended::Command { code, output }, None)));
                }
            }
        }
    }

    /// Wait in the call `caller.call_id` until the period is over or something happens, showing the task as waiting
    /// meanwhile. A call whose wait is stored (retried after a restart) carries on with it.
    pub async fn wait(
        &self,
        caller: &Caller,
        request: WaitRequest,
    ) -> Result<WaitOutcome, ToolError> {
        let (run, row) = crate::tool::own_thread(caller, "wait")?;
        // Another wait of the run ends this one's predecessor, which returns as the run carried on.
        let (tx, mut superseded) = oneshot::channel();
        let seq = self.seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some(mut before) = self.going.lock().unwrap_or_else(|e| e.into_inner()).insert(
            run.id.clone(),
            Going {
                seq,
                supersede: Some(tx),
            },
        ) && let Some(s) = before.supersede.take()
        {
            let _ = s.send(());
        }
        let _going = GoingGuard {
            wait: self,
            run: run.id.clone(),
            seq,
        };
        // Subscribed before anything is read, so no change can slip in between.
        let mut watch = self.areas.db.events().watch(None);
        let task = self
            .get(&row.id)?
            .ok_or_else(|| ToolError::other("unknown task"))?;
        let resumed = resuming(&task, &caller.call_id).is_some();
        let wait = match resuming(&task, &caller.call_id) {
            Some(w) => w.clone(),
            None => {
                let command = request
                    .command
                    .as_deref()
                    .map(|c| huntaway_prompts::js::trim(c).to_owned())
                    .filter(|c| !c.is_empty());
                let secs = period(
                    request.seconds,
                    request.tasks.len(),
                    command.as_deref(),
                    request.pull_request.is_some(),
                )
                .map_err(ToolError::other)?;
                let now = self.now_ms();
                let reason = request
                    .reason
                    .as_deref()
                    .map(|r| huntaway_prompts::js::trim(r).to_owned())
                    .filter(|r| !r.is_empty());
                let wait = AgentWait {
                    reason,
                    since: iso(now),
                    until: iso(now + (secs * 1000.0).trunc() as i64),
                    tasks: request.tasks.clone(),
                    command,
                    call_id: caller.call_id.clone(),
                    run_id: run.id.clone(),
                    moved_to: None,
                    subagent_finished: None,
                    pull_request: request
                        .pull_request
                        .clone()
                        .and_then(|p| serde_json::from_value(p).ok()),
                };
                let stored = wait.clone();
                self.write_wait(&task.id, move |_| Some(Some(stored)))?;
                wait
            }
        };
        let shown = wait.clone();
        // A change to one of the tasks involved (or a subscriber that fell behind) has the wait look again.
        let changed = Arc::new(Notify::new());
        let mut ids: Vec<String> = wait.tasks.iter().map(|t| t.id.clone()).collect();
        ids.push(task.id.clone());
        let notify = changed.clone();
        let listener = tokio::spawn(async move {
            while let Some(e) = watch.live.recv().await {
                let relevant = match e.kind() {
                    "task" => {
                        e.0.get("task")
                            .and_then(|t| t.get("id"))
                            .and_then(Value::as_str)
                            .is_some_and(|id| ids.iter().any(|x| x == id))
                    }
                    "task_deleted" => {
                        e.0.get("id")
                            .and_then(Value::as_str)
                            .is_some_and(|id| ids.iter().any(|x| x == id))
                    }
                    "resync" => true,
                    _ => false,
                };
                if relevant {
                    notify.notify_one();
                }
            }
            notify.notify_one();
        });
        let _listener = AbortOnDrop(listener);
        let out = self
            .wait_out(&task, &wait, changed, &mut superseded, resumed)
            .await;
        // As it is now, with what came in meanwhile, before it's cleared.
        let last = self
            .get(&task.id)
            .ok()
            .flatten()
            .and_then(|now| resuming(&now, &caller.call_id).cloned())
            .unwrap_or_else(|| shown.clone());
        self.clear(&task.id, &caller.call_id);
        match out? {
            Ok((ended, output)) => {
                // The call returns its pull request's news (whatever ended it), unless the agent won't see it: then
                // it's left for the next wait.
                if let Some(pr) = &last.pull_request
                    && pr.news.is_some()
                    && !matches!(ended, Ended::Stopped | Ended::Resumed)
                {
                    self.links
                        .pr_delivered(&task.id, &caller.call_id, &pr.repo, pr.number);
                }
                Ok(WaitOutcome {
                    ended,
                    wait: last,
                    output,
                })
            }
            // Another wait of the run took its place: this one ended as the run carried on.
            Err(()) => Ok(WaitOutcome {
                ended: Ended::Resumed,
                wait: shown,
                output: None,
            }),
        }
    }
}

fn store_sql(e: huntaway_store::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other(e.to_string())))
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The run's entry in `going`, taken out once its wait is over (unless a later wait has taken its place).
struct GoingGuard<'a> {
    wait: &'a Wait,
    run: String,
    seq: u64,
}

impl Drop for GoingGuard<'_> {
    fn drop(&mut self) {
        let mut going = self.wait.going.lock().unwrap_or_else(|e| e.into_inner());
        if going.get(&self.run).is_some_and(|g| g.seq == self.seq) {
            going.remove(&self.run);
        }
    }
}

/// The board's hooks with the wait's part (`Wait.hooks`): any board call but `wait` ends the run's wait, and a call
/// given up on ends its own; asking the user is `inner`'s.
pub struct WaitHooks {
    pub wait: Arc<Wait>,
    pub inner: Arc<dyn McpHooks>,
}

impl McpHooks for WaitHooks {
    fn call_made<'a>(&'a self, caller: &'a Caller) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if let Some((run, task)) = caller.local() {
                self.wait.over(&task.id, &run.id);
            }
            self.inner.call_made(caller).await;
        })
    }

    fn ask_rule<'a>(
        &'a self,
        caller: &'a Caller,
        name: &'a str,
        input: &'a Value,
        rule: Option<&'a huntaway_shared::approval_rules::Rule>,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        self.inner.ask_rule(caller, name, input, rule)
    }

    fn cancelled<'a>(&'a self, run: &'a Run, call: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            self.wait.clear(&run.task_id, call);
            self.inner.cancelled(run, call).await;
        })
    }

    fn cancelled_call_ended(&self, call: &str) {
        self.inner.cancelled_call_ended(call);
    }
}

/// A watched task as the wait starts from it (`watchedTasks`' first part).
pub fn watched_of(t: &Task) -> WaitTask {
    WaitTask {
        id: t.id.clone(),
        key: t.key.clone(),
        status: t.status,
        review_at: Some(t.review.as_ref().map(|r| r.updated_at.clone())),
    }
}

/// A watched task's last seen, as given.
pub fn last_seen_of(v: &Value) -> (Option<Status>, Option<Option<ReviewState>>) {
    match v {
        Value::String(_) => (serde_json::from_value(v.clone()).ok(), None),
        Value::Object(o) => (
            o.get("status")
                .and_then(|s| serde_json::from_value(s.clone()).ok()),
            o.get("review")
                .map(|r| serde_json::from_value(r.clone()).ok()),
        ),
        _ => (None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wt(id: &str, status: Status, review_at: Option<Option<&str>>) -> WaitTask {
        WaitTask {
            id: id.into(),
            key: id.to_uppercase(),
            status,
            review_at: review_at.map(|r| r.map(str::to_owned)),
        }
    }

    #[test]
    fn how_long_a_wait_lasts() {
        assert_eq!(period(None, 0, None, false), Ok(30.0));
        assert_eq!(period(None, 1, None, false), Ok(600.0));
        assert_eq!(period(Some(0.2), 1, None, false), Ok(1.0));
        assert_eq!(period(Some(5000.0), 1, None, false), Ok(3600.0));
        assert_eq!(period(Some(5000.0), 0, Some("x"), false), Ok(600.0));
        assert_eq!(period(Some(20.0), 0, Some("  "), false), Ok(20.0));
        assert!(
            period(Some(31.0), 0, None, false)
                .unwrap_err()
                .starts_with("The wait didn't start: without a command, tasks or a pull request, a wait lasts 30 seconds at most")
        );
        assert_eq!(period(Some(31.0), 0, None, true), Ok(31.0));
    }

    #[test]
    fn what_ends_a_wait_on_tasks() {
        let watched = [
            wt("a", Status::InProgress, Some(Some("t1"))),
            wt("b", Status::Todo, None),
        ];
        let same = |_: &str| None::<Watched>;
        assert_eq!(
            tasks_changed(&watched, same),
            Some(Ended::Tasks {
                tasks: vec!["a".into(), "b".into()],
                reviews: vec![]
            })
        );
        let now = |id: &str| {
            Some(Watched {
                status: if id == "a" {
                    Status::InProgress
                } else {
                    Status::Todo
                },
                review: Some((ReviewState::Passed, "t2".into())),
            })
        };
        assert_eq!(
            tasks_changed(&watched, now),
            Some(Ended::Tasks {
                tasks: vec![],
                reviews: vec![("a".into(), ReviewState::Passed)]
            })
        );
        let running = |_: &str| {
            Some(Watched {
                status: Status::InProgress,
                review: Some((ReviewState::Running, "t9".into())),
            })
        };
        assert_eq!(tasks_changed(&watched[..1], running), None);
    }

    #[test]
    fn the_notes() {
        let watched = [wt("a", Status::InProgress, None)];
        assert_eq!(
            note(
                &Ended::Tasks {
                    tasks: vec!["a".into()],
                    reviews: vec![("a".into(), ReviewState::Issues)]
                },
                &watched
            ),
            "A changed status; A's review found issues (see tasks)."
        );
        assert_eq!(
            note(&Ended::Moved(Status::Done), &[]),
            "The task was moved to done on the board."
        );
        assert_eq!(
            note(
                &Ended::Command {
                    code: Some(2),
                    output: String::new()
                },
                &[]
            ),
            "Your command exited with code 2 (see command.output)."
        );
    }

    #[test]
    fn a_tail_keeps_the_end() {
        let mut t = Tail::default();
        t.append(&vec![b'a'; 3000]);
        t.append(&vec![b'b'; 3000]);
        let text = t.text();
        assert!(text.starts_with("… [2000 bytes before this]\n"));
        assert_eq!(text.len(), "… [2000 bytes before this]\n".len() + 4000);
    }
}

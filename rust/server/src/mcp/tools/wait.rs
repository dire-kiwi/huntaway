//! The `wait` tool: an agent that has nothing to do until something happens, and what ends that.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStdin};
use tokio::sync::{Notify, oneshot};
use tokio::time::Instant;

use super::reach::Reach;
use super::task_json::Teller;
use super::{look, trimmed};
use crate::agents::approvals;
use crate::agents::rules;
use crate::app::App;
use crate::contract::types::*;
use crate::error::Res;
use crate::git::base::account;
use crate::github::target::Target;
use crate::github::{gh, pr, watch};
use crate::mcp::{Caller, Told, no};
use crate::permissions::{self, Asker, Use};
use crate::platform::db::Tx;
use crate::platform::lock::held;
use crate::platform::proc::{Group, code, proc};
use crate::platform::text::{secs, some};
use crate::platform::time;
use crate::runs::run::{self, Run, Stop};
use crate::runs::{input, launch};
use crate::tasks::repo::{self, Edit, put};
use crate::tasks::tmp;

const DEFAULT_SECS: f64 = 600.0;
const MAX_SECS: f64 = 3600.0;
const COMMAND_MAX_SECS: f64 = 600.0;
/// With nothing to watch, as little but a message can end it early.
const UNWATCHED_MAX_SECS: f64 = 30.0;
const TICK: Duration = secs(5);
const OUTPUT_MAX: usize = 4000;
/// Runs the command in a group of its own that goes when this process does: its standard input ends then.
const LAUNCH: &str = r#"exec 3<&0 </dev/null 2>&1; (read -r _ <&3; kill -KILL 0) & exec 3<&-; exec bash -c "$1""#;

/// The waits that go on, by their run: one at a time, which a later one ends.
#[derive(Default)]
pub struct Waits {
    running: Mutex<HashMap<String, (u64, oneshot::Sender<()>)>>,
    next: AtomicU64,
    look: Notify,
}
impl Waits {
    fn start(&self, run: &str) -> (u64, oneshot::Receiver<()>) {
        let (sender, stopped) = oneshot::channel();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        held(&self.running).insert(run.to_owned(), (id, sender));
        (id, stopped)
    }
    fn over(&self, run: &str, id: u64) {
        let mut running = held(&self.running);
        if running.get(run).is_some_and(|(one, _)| *one == id) {
            running.remove(run);
        }
    }
    /// Ends a run's wait: its agent went on with something else.
    pub fn stop(&self, run: &str) {
        held(&self.running).remove(run);
    }
    /// Has the waits look at what they wait for now.
    pub fn wake(&self) {
        self.look.notify_waiters();
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Ended {
    Timeout,
    Message,
    Stopped,
    Resumed,
    Tasks { tasks: Vec<String>, reviews: Vec<(String, ReviewState)> },
    Subagent(Value),
    Moved(Status),
    Command { code: Option<i32>, output: String },
    PullRequest(Value),
}
impl Ended {
    fn name(&self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Message => "message",
            Self::Stopped => "stopped",
            Self::Resumed => "resumed",
            Self::Tasks { .. } => "tasks_changed",
            Self::Subagent(_) => "subagent_finished",
            Self::Moved(_) => "task_moved",
            Self::Command { .. } => "command_exited",
            Self::PullRequest(_) => "pull_request",
        }
    }
    fn note(&self, watched: &[WaitTask]) -> String {
        let key = |id: &String| watched.iter().find(|w| w.id == *id).map_or_else(|| id.clone(), |w| w.key.clone());
        match self {
            Self::Timeout => "The wait period is over. Check on what you were waiting for, and wait again if it isn't ready yet.".into(),
            Self::Message => "A message was sent to you; you'll read it once this call returns.".into(),
            Self::Stopped => "The run was stopped.".into(),
            Self::Resumed => "The wait ended because you carried on with other work (another tool call).".into(),
            Self::Subagent(_) => "A subagent finished (see subagent).".into(),
            Self::Moved(to) => format!("The task was moved to {to} on the board."),
            Self::Command { code: Some(code), .. } => format!("Your command exited with code {code} (see command.output)."),
            Self::Command { .. } => "Your command was ended by a signal (see command.output).".into(),
            Self::PullRequest(news) => pr::note(news),
            Self::Tasks { tasks, reviews } => {
                let changed = tasks.iter().map(key).collect::<Vec<_>>().join(", ");
                let mut parts = if tasks.is_empty() { vec![] } else { vec![format!("{changed} changed status")] };
                parts.extend(reviews.iter().map(|(id, state)| {
                    let how = match state {
                        ReviewState::Running => "is running",
                        ReviewState::Passed => "passed",
                        ReviewState::Issues => "found issues",
                        ReviewState::Failed => "failed",
                        ReviewState::Stopped => "was stopped",
                    };
                    format!("{}'s review {how}", key(id))
                }));
                format!("{} (see tasks).", parts.join("; "))
            }
        }
    }
}

/// How long to wait at most.
fn period(seconds: Option<f64>, has_command: bool, watches: bool) -> Result<f64, String> {
    let unwatched = !has_command && !watches;
    let max = match has_command {
        _ if unwatched => UNWATCHED_MAX_SECS,
        true => COMMAND_MAX_SECS,
        false => MAX_SECS,
    };
    let Some(seconds) = seconds else { return Ok(if unwatched { UNWATCHED_MAX_SECS } else { DEFAULT_SECS }) };
    if unwatched && seconds > max {
        return Err(format!(
            "The wait didn't start: without a command, tasks or a pull request, a wait lasts {max} seconds at most, because little but a message or a subagent can end it early, so it would carry on long after what you're waiting for is ready. Either give the pull_request you're waiting on (its checks, reviews or merge), a command that exits once it's ready (e.g. 'until curl -sf https://example.com/health; do sleep 15; done'), list the tasks you're waiting for in tasks, or wait {max} seconds at a time, checking in between."
        ));
    }
    Ok(seconds.clamp(1.0, max))
}

/// What has changed of the tasks since they were as the wait has them.
fn changed(watched: &[WaitTask], now: &[Task]) -> Option<Ended> {
    let (mut tasks, mut reviews) = (vec![], vec![]);
    for w in watched {
        let task = now.iter().find(|t| t.id == w.id);
        if task.is_none_or(|t| t.status != w.status) {
            tasks.push(w.id.clone());
        }
        if let Some(r) = task.and_then(|t| t.review.as_ref())
            && r.state != ReviewState::Running
            && Some(&r.updated_at) != w.review_at.as_ref()
        {
            reviews.push((w.id.clone(), r.state));
        }
    }
    (!tasks.is_empty() || !reviews.is_empty()).then_some(Ended::Tasks { tasks, reviews })
}

fn own_wait(task: &Task, call: &str) -> Option<AgentWait> {
    task.agent_wait.clone().filter(|w| w.call_id == call)
}
fn write(t: &Tx<'_>, task: &str, wait: Option<AgentWait>, call: Option<&str>) -> Res<()> {
    let Some(now) = repo::get(t, task)?.filter(|x| call.is_none_or(|call| own_wait(x, call).is_some())) else { return Ok(()) };
    let mut edit = Edit::of(&now);
    put!(edit.agent_wait = wait);
    repo::told(t, &repo::commit(t, task, &edit, &time::now())?);
    Ok(())
}
/// The agent took the call back.
pub fn cancelled(t: &Tx<'_>, run: &Run, call: &str) -> Res<()> {
    write(t, &run.task_id, None, Some(call))
}

/// What has ended the wait, if something has.
fn check(app: &App, task: &str, wait: &AgentWait) -> Res<Option<Ended>> {
    app.read(|t| {
        let run = run::get(t, &wait.run_id)?.filter(|r| r.stop == Stop::None && r.is_live());
        let (Some(run), Some(now)) = (run, repo::get(t, task)?) else { return Ok(Some(Ended::Stopped)) };
        let Some(current) = own_wait(&now, &wait.call_id) else { return Ok(Some(Ended::Resumed)) };
        if let Some(to) = current.moved_to {
            return Ok(Some(Ended::Moved(to)));
        }
        let queued: Vec<_> = repo::queued(t, task)?.into_iter().filter(|q| !q.text.trim().is_empty()).collect();
        if queued.len() > input::queued_for_turn_end(app, &run, &queued) || !repo::steers(t, task, Some(&wait.run_id))?.is_empty() {
            return Ok(Some(Ended::Message));
        }
        if let Some(agent) = current.subagent_finished {
            return Ok(Some(Ended::Subagent(agent)));
        }
        if let Some(news) = current.pull_request.and_then(|p| p.news) {
            return Ok(Some(Ended::PullRequest(news)));
        }
        let ids: Vec<String> = wait.tasks.iter().map(|w| w.id.clone()).collect();
        Ok(changed(&wait.tasks, &repo::many(t, &ids)?))
    })
}

/// The last of what a command wrote, and how much there was.
#[derive(Default)]
struct Tail {
    bytes: Vec<u8>,
    total: usize,
}
impl Tail {
    fn add(&mut self, chunk: &[u8]) {
        self.total += chunk.len();
        self.bytes.extend_from_slice(chunk);
        let over = self.bytes.len().saturating_sub(OUTPUT_MAX);
        self.bytes.drain(..over);
    }
    fn text(&self) -> String {
        let said = String::from_utf8_lossy(&self.bytes);
        let before = self.total - self.bytes.len();
        if before > 0 { format!("… [{before} bytes before this]\n{said}") } else { said.into_owned() }
    }
}
/// A command that runs while its agent waits; it goes, with all it started, when this does.
struct Command {
    child: Child,
    tail: Arc<Mutex<Tail>>,
    reading: tokio::task::JoinHandle<()>,
    group: Option<Group>,
    _stdin: Option<ChildStdin>,
}
impl Command {
    async fn start(app: &App, task: &Task, command: &str) -> Told<Self> {
        let env = gh::shell_env(app, account(app, task)?.as_deref()).await.map_err(no)?;
        let cwd = work_dir(app, task)?;
        let own_tmp = tmp::ensure(app, task).map(|dir| ("TMPDIR".to_owned(), Some(dir)));
        let run = proc("bash").args(["-c", LAUNCH, "issue-agent-wait", command]).cwd(&cwd);
        let mut run = run.envs(app.config.agent_env()).envs(own_tmp).envs(env).command();
        run.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0);
        let mut child = run.spawn().map_err(|e| no(format!("running the command in {cwd}: {e}")))?;
        let tail = Arc::new(Mutex::new(Tail::default()));
        let (out, kept) = (child.stdout.take(), tail.clone());
        let reading = tokio::spawn(async move {
            let (Some(mut out), mut chunk) = (out, vec![0; 16 * 1024]) else { return };
            while let Ok(n @ 1..) = out.read(&mut chunk).await {
                held(&kept).add(&chunk[..n]);
            }
        });
        let (group, stdin) = (Some(Group::of(child.id())), child.stdin.take());
        Ok(Self { child, tail, reading, group, _stdin: stdin })
    }
    /// To its end: what is left of its group goes then.
    async fn ended(&mut self) -> Ended {
        use std::os::unix::process::ExitStatusExt;
        let status = self.child.wait().await.ok();
        self.group.take();
        let _ = (&mut self.reading).await;
        let code = status.filter(|s| s.signal().is_none()).map(code);
        Ended::Command { code, output: self.so_far() }
    }
    fn so_far(&self) -> String {
        held(&self.tail).text()
    }
}

/// Where a thread's own commands run: a reviewer's in the task's worktree.
fn work_dir(app: &App, task: &Task) -> Res<String> {
    app.read(|t| {
        let project = task.project_id.as_deref().map_or(Ok(None), |p| crate::projects::repo::get(t, p))?;
        Ok(app.config.expand(&launch::cwd_of(app, t, task, project.as_ref().map(|p| p.repo_path.as_str()))?))
    })
}

struct Wanted {
    reason: Option<String>,
    seconds: Option<f64>,
    tasks: Vec<WaitTask>,
    command: Option<String>,
    pull_request: Option<(Target, Vec<&'static str>)>,
}

/// The wait a call starts, once its pull request could be read.
async fn begin(app: &App, caller: &Caller, task: &Task, run: &Run, w: Wanted) -> Told<AgentWait> {
    let has_pr = w.pull_request.is_some();
    let secs = period(w.seconds, w.command.is_some(), has_pr || !w.tasks.is_empty()).map_err(no)?;
    let pull_request = match w.pull_request {
        None => None,
        Some((target, events)) => {
            let reader = watch::Reader { target: target.clone(), account: account(app, task)? };
            let news = watch::poll(app, &task.id, &caller.call, &events, &reader).await.map_err(|why| {
                let host = &target.host;
                let hint = if host == "github.com" { String::new() } else { format!(" (if {host} isn't a GitHub host, give the pull request's URL)") };
                no(format!("The wait didn't start: {} couldn't be read: {why}{hint}", target.label()))
            })?;
            Some(WaitPr { news: news.map(|n| json!(n)), ..watch::stored(&target, &events) })
        }
    };
    let now = time::now_ms();
    let wait = AgentWait {
        reason: w.reason,
        since: time::iso(now),
        until: time::iso(now + (secs * 1000.0) as i64),
        tasks: w.tasks,
        command: w.command,
        call_id: caller.call.clone(),
        run_id: run.id.clone(),
        pull_request,
        ..AgentWait::default()
    };
    app.tx(|t| write(t, &task.id, Some(wait.clone()), None))?;
    Ok(wait)
}

/// Waits until something ends it: that, and what its command wrote so far when it wasn't the command.
async fn until_ended(app: &App, task: &Task, wait: &AgentWait, resumed: bool, stopped: &mut oneshot::Receiver<()>) -> Told<(Ended, Option<String>)> {
    let mut events = app.events.watch(None).live;
    let until = Instant::now() + Duration::from_millis(u64::try_from(time::parse(&wait.until).unwrap_or(0) - time::now_ms()).unwrap_or(0));
    let ids: Vec<&str> = wait.tasks.iter().map(|w| w.id.as_str()).chain([task.id.as_str()]).collect();
    let mut command = match &wait.command {
        Some(command) => Some(Command::start(app, task, command).await?),
        None => None,
    };
    let waits = Task { agent_wait: Some(wait.clone()), ..task.clone() };
    let mut watching = std::pin::pin!(watch::watch(app, &waits, resumed));
    let (mut watched, mut open) = (false, true);
    loop {
        let look = app.mcp.waits.look.notified();
        let ended = match check(app, &task.id, wait)? {
            None if Instant::now() >= until => Some(Ended::Timeout),
            ended => ended,
        };
        if let Some(ended) = ended {
            return Ok((ended, command.as_ref().map(Command::so_far)));
        }
        let exited = async {
            match &mut command {
                Some(command) => command.ended().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            ended = exited => return Ok((ended, None)),
            _ = &mut *stopped => return Ok((Ended::Resumed, command.as_ref().map(Command::so_far))),
            done = &mut watching, if !watched => {
                watched = true;
                done?;
            }
            () = relevant(&mut events, &ids), if open => open = !events.is_closed(),
            () = look => {}
            () = tokio::time::sleep_until(until.min(Instant::now() + TICK)) => {}
        }
    }
}
/// The next of the board's events that is about one of these tasks, or the end of them.
async fn relevant(events: &mut tokio::sync::mpsc::Receiver<crate::platform::events::Event>, ids: &[&str]) {
    let is = |v: &Value| v.as_str().is_some_and(|id| ids.contains(&id));
    while let Some(e) = events.recv().await {
        if match e["type"].as_str() {
            Some("task") => is(&e["task"]["id"]),
            Some("task_deleted") => is(&e["id"]),
            _ => false,
        } {
            return;
        }
    }
}

async fn waited(app: &App, caller: &Caller, run: &Run, wanted: Wanted) -> Told<(Ended, AgentWait, Option<String>)> {
    let own = caller.task().map(|t| t.id.clone()).unwrap_or_default();
    let (id, mut stopped) = app.mcp.waits.start(&run.id);
    let task = look(app, |c| repo::get(c, &own)?.ok_or_else(|| no("unknown task")))?;
    let before = own_wait(&task, &caller.call);
    let resumed = before.is_some();
    let work = async {
        let wait = match before {
            Some(wait) => wait,
            None => begin(app, caller, &task, run, wanted).await?,
        };
        let done = until_ended(app, &task, &wait, resumed, &mut stopped).await;
        let last = look(app, |c| Ok(repo::get(c, &own)?.and_then(|t| own_wait(&t, &caller.call))))?.unwrap_or(wait);
        app.tx(|t| write(t, &own, None, Some(&caller.call)))?;
        let (ended, output) = done?;
        if let Some(pr) = last.pull_request.as_ref().filter(|pr| pr.news.is_some() && !matches!(ended, Ended::Stopped | Ended::Resumed)) {
            app.tx(|t| watch::delivered(t, &own, &caller.call, pr))?;
        }
        Ok((ended, last, output))
    };
    let done = work.await;
    app.mcp.waits.over(&run.id, id);
    done
}

/// Whether Claude Code itself asks about a wait's command: in auto mode, where the tool isn't allowed beforehand.
fn is_asked_by_its_cli(args: &[String]) -> bool {
    let auto = args.windows(2).any(|w| w[0] == "--permission-mode" && w[1] == "auto");
    let Some(at) = args.iter().position(|a| a == "--allowedTools").filter(|_| auto) else { return false };
    let mut allowed = args[at + 1..].iter().take_while(|a| !a.starts_with("--")).flat_map(|a| a.split([',', ' ']));
    !allowed.any(|t| crate::agents::BOARD_SERVERS.iter().any(|s| t == format!("mcp__{s}") || t == format!("mcp__{s}__wait")))
}
/// Has the user approve a command as they would one of the agent's own, unless its CLI has asked already.
async fn approve_command(app: &App, caller: &Caller, run: &Run, task: &Task, command: &str, reason: &str) -> Told<()> {
    let dir = app.run_dir(&run.id);
    let own = match dir.read_json::<Value>("codex.json") {
        Some(codex) => codex["review_waits"] == true,
        None => !dir.is_acp() && dir.args().is_some_and(|args| is_asked_by_its_cli(&args)),
    };
    let ruled =
        look(
            app,
            |c| Ok(approvals::for_task(c, task)?.and_then(|held| rules::decide(&rules::for_mode(&held.rules, caller.mode), "Bash").map(|r| r.decision))),
        )?;
    if own && ruled.is_none_or(|d| d == RuleDecision::Allow) {
        return Ok(());
    }
    let about = if reason.is_empty() { String::new() } else { format!(": {reason}") };
    let input = json!({"command": command, "cwd": work_dir(app, task)?, "description": format!("Run while waiting{about}")});
    let asker = Asker { run: run.clone(), call: caller.call.clone(), control: None };
    let decision = permissions::ask(app, &asker, &Use { tool: "Bash".into(), input, ..Use::default() }).await?;
    if decision["behavior"] == "allow" {
        return Ok(());
    }
    Err(no(format!("The command wasn't approved, so the wait didn't start: {}", decision["message"].as_str().unwrap_or("denied"))))
}

/// The tasks to watch, each from how the agent last saw it.
fn watched(app: &App, caller: &Caller, args: &Value) -> Told<Vec<WaitTask>> {
    look(app, |c| {
        let reach = Reach::of(c, app, caller);
        let mut found: Vec<Task> = vec![];
        for name in args["tasks"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            found.push(reach.task(name, None).map_err(|e| match e.not_found {
                true => no(format!("task {name} not found on this host (wait can only watch tasks on the host it runs on)")),
                false => e,
            })?);
        }
        let as_now = |t: &Task| WaitTask { id: t.id.clone(), key: t.key.clone(), status: t.status, review_at: t.review.as_ref().map(|r| r.updated_at.clone()) };
        let mut watched: Vec<WaitTask> = found.iter().map(as_now).collect();
        for (name, seen) in args["last_seen"].as_object().into_iter().flatten() {
            let id = reach.task(name, None).ok().map(|t| t.id);
            let at = watched.iter().position(|w| Some(&w.id) == id.as_ref()).ok_or_else(|| no(format!("last_seen has {name}, which isn't in tasks")))?;
            let (status, review) = if seen.is_string() { (seen, &Value::Null) } else { (&seen["status"], seen.get("review").unwrap_or(&Value::Null)) };
            if let Some(status) = status.as_str().and_then(Status::read) {
                watched[at].status = status;
            }
            let state = found[at].review.as_ref().map_or(Value::Null, |r| json!(r.state));
            if seen.get("review").is_some() && *review != state {
                watched[at].review_at = None;
            }
        }
        Ok(watched)
    })
}

pub async fn wait(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    let (run, own) = caller.local("wait")?;
    let task = look(app, |c| Ok(repo::get(c, &own.id)?))?.unwrap_or_else(|| own.clone());
    let reason = args["reason"].as_str().unwrap_or_default();
    let mut wanted = Wanted { reason: some(reason), seconds: args["seconds"].as_f64(), tasks: vec![], command: None, pull_request: None };
    if own_wait(&task, &caller.call).is_none() {
        wanted.tasks = watched(app, caller, args)?;
        wanted.command = trimmed(args, "command");
        if let Some(command) = &wanted.command {
            approve_command(app, caller, run, &task, command, reason).await?;
        }
        let pr = &args["pull_request"];
        let given = pr.as_str().map_or_else(|| pr.as_f64().map(|n| n.to_string()).unwrap_or_default(), |s| s.trim().to_owned());
        if !given.is_empty() {
            let events: Option<Vec<String>> = serde_json::from_value(args["pull_request_events"].clone()).ok();
            wanted.pull_request = Some(watch::request(app, &task, &given, events.as_deref()).await?.map_err(no)?);
        }
    }
    let started = Instant::now();
    let (ended, wait, output) = waited(app, caller, run, wanted).await?;

    let mut told = Map::new();
    let mut note = ended.note(&wait.tasks);
    let tasks = look(app, |c| {
        let reach = Reach::of(c, app, caller);
        let teller = Teller::new(&reach);
        let mut tasks: Vec<Value> = vec![];
        for w in &wait.tasks {
            let Some(task) = repo::get(c, &w.id)? else {
                tasks.push(json!({"id": w.id, "key": w.key, "deleted": true}));
                continue;
            };
            let mut one = teller.summary(&task)?;
            if let Some(review) = &task.review {
                one.insert("review".into(), json!({"state": review.state}));
            }
            tasks.push(one.into());
        }
        Ok(tasks)
    })?;
    told.insert("ended".into(), ended.name().into());
    told.insert("waited_seconds".into(), started.elapsed().as_secs().into());
    told.insert("tasks".into(), tasks.into());
    match &ended {
        Ended::Command { code, output } => drop(told.insert("command".into(), json!({"exit_code": code, "output": output}))),
        Ended::Subagent(agent) => drop(told.insert("subagent".into(), agent.clone())),
        _ => {}
    }
    if let Some(output) = output {
        told.insert("command".into(), json!({"stopped": true, "output": output}));
        note.push_str(" Your command hadn't exited, so it was stopped (its output so far is in command.output).");
    }
    if let Some(pr) = &wait.pull_request {
        let last = match &pr.news {
            Some(news) => {
                if !matches!(ended, Ended::PullRequest(_)) {
                    note = format!("{note} {}", pr::note(news));
                }
                news.clone()
            }
            None => look(app, |c| Ok(watch::last(c, &task.id, pr)?))?,
        };
        told.insert("pull_request".into(), if last.is_null() { json!({"url": pr.url, "number": pr.number}) } else { last });
    }
    told.insert("note".into(), note.into());
    Ok(told.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_lasts_no_longer_than_what_can_end_it() {
        assert_eq!(period(None, false, true), Ok(600.0));
        assert_eq!(period(Some(9000.0), false, true), Ok(3600.0));
        assert_eq!(period(Some(9000.0), true, true), Ok(600.0));
        assert_eq!(period(None, false, false), Ok(30.0));
        assert_eq!(period(Some(0.0), false, false), Ok(1.0));
        assert!(period(Some(31.0), false, false).unwrap_err().contains("30 seconds at most"));
    }

    #[test]
    fn the_end_of_the_output_is_kept() {
        let mut tail = Tail::default();
        tail.add(b"start ");
        tail.add(&vec![b'x'; OUTPUT_MAX]);
        assert_eq!(tail.text().lines().next(), Some("… [6 bytes before this]"));
        assert_eq!(tail.bytes.len(), OUTPUT_MAX);
    }

    #[test]
    fn tasks_end_it_by_their_status_or_review() {
        let w = |status, review_at: Option<&str>| WaitTask { id: "t".into(), key: "HE-1".into(), status, review_at: review_at.map(str::to_owned) };
        let review = Review { state: ReviewState::Passed, updated_at: "2".into(), ..Review::default() };
        let task = Task { id: "t".into(), status: Status::InReview, review: Some(review), ..Task::default() };
        let now = std::slice::from_ref(&task);
        assert_eq!(changed(&[w(Status::InReview, Some("2"))], now), None);
        let ended = changed(&[w(Status::InProgress, Some("1"))], now).unwrap();
        assert_eq!(ended.note(&[w(Status::InProgress, None)]), "HE-1 changed status; HE-1's review passed (see tasks).");
        assert_eq!(changed(&[w(Status::InReview, Some("2"))], &[]), Some(Ended::Tasks { tasks: vec!["t".into()], reviews: vec![] }));
    }

    #[test]
    fn who_asks_about_its_command() {
        let args = |tools: &str, mode: &str| ["--permission-mode", mode, "--allowedTools", tools, "--model", "x"].map(str::to_owned);
        assert!(is_asked_by_its_cli(&args("Read,mcp__huntaway__get_task", "auto")));
        assert!(!is_asked_by_its_cli(&args("mcp__huntaway", "auto")));
        assert!(!is_asked_by_its_cli(&args("Read", "default")));
    }
}

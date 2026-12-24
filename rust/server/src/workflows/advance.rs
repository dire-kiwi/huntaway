//! Going on with a run: each node whose turn it is does what it's for, until the run waits for an agent or is over.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use super::engine::{name_of, record, with_run};
use super::graph::path_name;
use super::state::{Done, RunState, exhausted_reason, kept_path, last_ran, out_of_rounds_reason, pick_path};
use super::stop::attention;
use super::values::{Source, holds, project_start};
use super::{facts, step, store};
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Error, Res};
use crate::git::base::{account, project_of, remote_base};
use crate::git::remote::github;
use crate::github::accounts::Account;
use crate::github::gh::{self, Place};
use crate::platform::changes::{Actor, Change};
use crate::platform::db::Tx;
use crate::platform::text::some;
use crate::platform::time;
use crate::prompts::code_task::Github;
use crate::prompts::workflow_fixes::workflow_fixes;
use crate::review::model::unfit;
use crate::review::{change, say};
use crate::runs::{self, queue::Outgoing, run};
use crate::tasks::repo::{self, Edit, put};
use crate::threads::readers;
use crate::{tasks, warn};

/// How many times in a row a run may give the agent its work in In progress, unless the column says so.
const COLUMN_ROUNDS: i64 = 3;

/// What a task has for a step: the task, unless it's gone, and whether its agent is at work.
fn look(app: &App, run: &RunState) -> Res<Option<(Task, bool)>> {
    app.read(|t| repo::get(t, &run.task_id)?.map(|x| run::has_active(t, &x.id).map(|b| (x, b))).transpose())
}
/// The workflow as the run knows it, with its name now.
fn workflow_of(app: &App, run: &RunState) -> Res<Workflow> {
    Ok(Workflow { id: run.workflow_id.clone(), name: name_of(app, run)?, graph: run.graph.clone(), ..Workflow::default() })
}
fn value(app: &App, run: &RunState, w: &Workflow, task: &Task, read: impl FnOnce(&Source<'_>) -> String) -> Res<String> {
    app.read(|t| {
        let project = project_of(t, task)?;
        Ok(read(&Source::of(t, w, task, project.as_ref(), Some(run))?))
    })
}

async fn condition(app: &App, run: &RunState, id: &str, check: WorkflowCheck, wanted: Option<&str>) -> Res<bool> {
    let (task, _) = look(app, run)?.ok_or_else(|| unfit("the task is gone"))?;
    match check {
        WorkflowCheck::HasCommits => {
            if task.branch.is_none() || task.worktree_path.is_none() || task.worktree_state != WorktreeState::Ready {
                return Ok(false);
            }
            let (task, project) = step::task_of(app, run)?;
            Ok(!step::find(app, &task, &project).await?.elsewhere)
        }
        WorkflowCheck::Changed => {
            let earlier = app.read(|t| store::earlier(t, &run.workflow_id, &run.task_id, &run.id, true))?;
            Ok(run.changed_since(last_ran(&earlier, id)))
        }
        _ => Ok(holds(&task, check, wanted)),
    }
}

fn split(app: &App, run: &RunState, node: &WorkflowNode) -> Res<Done> {
    let WorkflowNode::Split { id, weights, each_run, .. } = node else { return Ok(Done::end()) };
    let earlier = app.read(|t| store::earlier(t, &run.workflow_id, &run.task_id, &run.id, false))?;
    let picked = pick_path(weights, node.ports(), *each_run == Some(true), kept_path(&earlier, id), rand::random());
    let Some((port, share, kept)) = picked else { return Ok(Done::failed("none of its paths has a weight above 0")) };
    let path = path_name(port);
    if !kept {
        let text = format!("The workflow \"{}\" took path {path} of its A/B test {id} ({share}% likely)", name_of(app, run)?);
        say(app, &run.task_id, "info", &text, None);
    }
    Ok(Done::saying(port, path))
}

/// Tells the user of a task that a run can't go on with by itself.
async fn flag(app: &App, id: &str, reason: String) -> Res<()> {
    let ask = |t: &Tx<'_>, task: &Task| {
        if task.running || task.status == Status::Done || task.merging || run::has_active(t, id)? {
            return Ok(None);
        }
        let mut edit = Edit::of(task);
        put!(edit.status = Status::NeedsAttention);
        put!(edit.attention_reason = Some(reason));
        Ok(Some((edit, ())))
    };
    change(app, id, ask).await.map(drop)
}
fn listed(issues: &[String]) -> Option<String> {
    (!issues.is_empty()).then(|| issues.join("\n\n"))
}

/// Ends a run that gives the task's agent work: whether it still went on.
async fn end_for_work(app: &App, id: &str, stopped: &str, done: impl FnOnce(&mut RunState, &str)) -> Res<bool> {
    let threads = with_run(app, id, |_, r| {
        if !r.is_running() {
            return Ok(None);
        }
        let at = time::now();
        done(r, &at);
        let threads = r.end_nodes(stopped, &at);
        r.finish(WorkflowRunState::Done, &at);
        Ok(Some(threads))
    })?;
    let Some(threads) = threads else { return Ok(false) };
    app.workflows.forget(id);
    for thread in &threads {
        runs::stop(app, thread).await?;
    }
    Ok(true)
}

async fn send(app: &App, run: &RunState, id: &str, message: &str, max_rounds: i64) -> Res<Option<Done>> {
    let failed = |why: &str| Ok(Some(Done::failed(why)));
    let Some((task, working)) = look(app, run)? else { return failed("the task is gone") };
    let w = workflow_of(app, run)?;
    let issues = run.issues();
    let own = some(&value(app, run, &w, &task, |s| s.input(id, "message", message))?);
    let Some(text) = own.or_else(|| (!issues.is_empty()).then(|| workflow_fixes(&w.name, &issues))) else {
        return failed("there are no issues to send (and the step has no message of its own)");
    };
    let text = app.read(|t| facts::with_finish(t, &task, text))?;
    let used = run.rounds.get(id).copied().unwrap_or(0);
    if used >= max_rounds {
        let reason = exhausted_reason(&w.name, issues.len(), used);
        say(app, &task.id, "warning", &reason, listed(&issues).as_deref());
        if !run.graph.edges.iter().any(|e| e.from == id && e.port == "exhausted") {
            flag(app, &task.id, reason).await?;
        }
        return Ok(Some(Done::port("exhausted")));
    }
    if working || task.status == Status::Done || task.merging {
        say(app, &task.id, "warning", &format!("The workflow \"{}\" didn't send its message: the task has moved on", w.name), Some(&text));
        return failed("the task has moved on (its agent is working, or it's done or merging)");
    }
    let round = used + 1;
    let sent = |r: &mut RunState, at: &str| {
        r.rounds.insert(id.to_owned(), round);
        r.record(id, Done::saying("sent", text.clone()), at);
    };
    if !end_for_work(app, &run.id, "Stopped because the task's agent was sent a message.", sent).await? {
        return Ok(None);
    }
    if let Err(why) = runs::send(app, &task.id, Outgoing { review_round: Some(round), ..Outgoing::board(text) }).await {
        let why = why.text();
        say(app, &task.id, "error", &format!("The workflow \"{}\" couldn't send its message to the agent", w.name), Some(&why));
        let why = format!("couldn't send its message to the agent: {}", why.lines().next().unwrap_or_default());
        app.changes.offer(Change::WorkflowRunSettled { run: run.id.clone(), task: task.id.clone(), why: Some(why) });
    }
    Ok(None)
}

async fn move_to(app: &App, run: &RunState, status: Status) -> Res<()> {
    let by = Actor::Workflow { run: run.id.clone(), chain: app.workflows.chain(&run.id) };
    tasks::update(app, &run.task_id, &TaskPatch { status: Some(status), ..TaskPatch::default() }, &by).await?;
    if status == Status::NeedsAttention {
        let now = app.read(|t| store::run(t, &run.id))?;
        let reason = now.as_ref().unwrap_or(run).moved_reason(&name_of(app, run)?);
        attention(app, &run.task_id, reason).await;
    }
    Ok(())
}

async fn enter(app: &App, run: &RunState, node: &WorkflowNode) -> Res<Option<Done>> {
    let WorkflowNode::Column { id, status, max_rounds, .. } = node else { return Ok(None) };
    let gone = || Ok(Some(Done::failed("the task is gone")));
    let Some((task, _)) = look(app, run)? else { return gone() };
    let works = *status == Status::InProgress;
    let used = if works { run.rounds.get(id).copied().unwrap_or(0) } else { 0 };
    let w = workflow_of(app, run)?;
    let issues = run.issues();
    if works && used >= max_rounds.unwrap_or(COLUMN_ROUNDS) {
        let reason = out_of_rounds_reason(&w.name, issues.len(), used);
        say(app, &task.id, "warning", &reason, listed(&issues).as_deref());
        flag(app, &task.id, reason).await?;
        return Ok(Some(Done::failed("out of rounds: the agent was given its work as many times in a row as the column allows")));
    }
    let after_merge = run.source == WorkflowRunSource::Merged && task.status == Status::ReadyForMerge && !task.merging;
    if *status == Status::Done && task.status != Status::Done && !after_merge {
        return Ok(Some(Done::failed("only the run after a merge can move the task to Done")));
    }
    if task.status != *status {
        move_to(app, run, *status).await?;
    }
    let Some((task, working)) = look(app, run)? else { return gone() };
    if !works || task.status != Status::InProgress || task.waiting || task.merging || working {
        return Ok(Some(Done::end()));
    }
    let text = if task.session_id.is_none() {
        // Its first prompt has the column's.
        String::new()
    } else if app.read(|t| store::get(t, &run.workflow_id))?.is_none() {
        return Ok(Some(Done::end()));
    } else if !issues.is_empty() && run.graph.wire(id, "prompt").is_none() {
        app.read(|t| facts::with_finish(t, &task, workflow_fixes(&w.name, &issues)))?
    } else {
        value(app, run, &w, &task, |s| s.column_text(node, &project_start(s.project.filter(|_| facts::takes_start(&task)))))?
    };
    let given = |r: &mut RunState, at: &str| {
        r.rounds.insert(id.clone(), used + 1);
        r.record(id, Done::end(), at);
    };
    if !end_for_work(app, &run.id, "Stopped because the task's agent was given its work.", given).await? {
        return Ok(None);
    }
    if let Err(why) = runs::send(app, &task.id, Outgoing::board(text)).await {
        say(app, &task.id, "error", &format!("The workflow \"{}\" couldn't give the agent its work", w.name), Some(&why.text()));
    }
    Ok(None)
}

fn pr_link(said: &str) -> Option<String> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https://\S+/pull/\d+").expect("a pattern"));
    LINK.find(said).map(|m| m.as_str().to_owned())
}
async fn open_pr(app: &App, run: &RunState, node: &WorkflowNode) -> Res<Done> {
    let (task, _) = look(app, run)?.ok_or_else(|| unfit("the task is gone"))?;
    let has = task.pr_url.as_deref().and_then(some).map(|url| Done::saying("exists", url));
    if let Some(has) = &has
        && (task.branch.is_none() || task.worktree_path.is_none() || task.worktree_state != WorktreeState::Ready)
    {
        return Ok(has.clone());
    }
    let (task, project) = step::task_of(app, run)?;
    let work = step::find(app, &task, &project).await?;
    if work.elsewhere {
        return has.ok_or_else(|| unfit("the task's branch has no commits of its own to open a pull request for"));
    }
    let base = remote_base(app, &task, &project).await?;
    let to = github(app, &app.config.expand(&project.repo_path), base.as_deref()).await;
    let to = to.ok_or_else(|| unfit("the task's repository isn't on GitHub (no remote to push to there)"))?;
    push_and_open(app, run, node, (&task, &work, base.as_deref()), &to).await
}
/// Pushes a task's branch, and opens its pull request when it has none.
pub(super) async fn push_and_open(app: &App, run: &RunState, node: &WorkflowNode, of: (&Task, &step::Work, Option<&str>), to: &Github) -> Res<Done> {
    let WorkflowNode::OpenPr { id, title, body, draft, .. } = node else { return Ok(Done::end()) };
    let (task, work, base) = of;
    let account = match account(app, task)? {
        Some(name) => Some(Account::parse(&name).ok_or_else(|| unfit(format!("the GitHub account {name} isn't one gh can use")))?),
        None => None,
    };
    let call = async |tool: &str, args: &Value| {
        let place = Place { cwd: Some(work.dir.as_str()), account: account.as_ref() };
        gh::tool(app, tool, args, place, async || None).await.unwrap_or_else(|why| (why, true))
    };
    let (Github { remote, repo }, branch) = (to, &work.branch);
    let (said, failed) = call("git_push", &json!({"remote": remote, "branch": branch})).await;
    if failed {
        return Err(unfit(format!("couldn't push {branch} to {remote}: {said}")));
    }
    if let Some(url) = task.pr_url.as_deref().and_then(some) {
        return Ok(Done::saying("exists", url));
    }
    let w = workflow_of(app, run)?;
    let title = some(&value(app, run, &w, task, |s| s.input(id, "title", title))?).unwrap_or_else(|| format!("{}: {}", task.key, task.title));
    let own = some(&value(app, run, &w, task, |s| s.input(id, "body", body))?);
    let last = || app.read(|t| readers::last_assistant_text(t, &task.id)).ok().flatten().as_deref().and_then(some);
    let body = own.or_else(last).or_else(|| some(&task.description)).unwrap_or_else(|| title.clone());
    let mut args = json!({"repo": repo, "head": branch, "title": title, "body": body});
    if let Some(base) = base {
        args["base"] = json!(base);
    }
    if *draft == Some(true) {
        args["draft"] = json!(true);
    }
    let (said, failed) = call("pr_create", &args).await;
    let exists = failed && said.to_lowercase().contains("already exists");
    let Some(url) = pr_link(&said).filter(|_| !failed || exists) else { return Err(unfit(format!("couldn't open the pull request: {said}"))) };
    let keep = |_: &Tx<'_>, t: &Task| {
        let mut edit = Edit::of(t);
        put!(edit.pr_url = Some(url.clone()));
        Ok(t.pr_url.as_deref().is_none_or(str::is_empty).then_some((edit, ())))
    };
    change(app, &task.id, keep).await?;
    let what = if exists { "found the task's pull request" } else { "opened a pull request" };
    say(app, &task.id, "info", &format!("The workflow \"{}\" {what}", w.name), Some(&url));
    Ok(Done::saying(if exists { "exists" } else { "opened" }, url))
}

/// Does what a node is for: what came of it, or nothing when that comes later or the run is over.
async fn execute(app: &App, run: &RunState, node: &WorkflowNode) -> Res<Option<Done>> {
    use WorkflowNode as N;
    match node {
        N::Trigger { .. } => Ok(Some(Done::port("out"))),
        N::Condition { id, check, value, .. } => Ok(Some(match condition(app, run, id, *check, value.as_deref()).await {
            Ok(yes) => Done::port(if yes { "yes" } else { "no" }),
            Err(e) => Done { port: None, ..step::failed(&e) },
        })),
        N::Agent { .. } => step::start(app, run, node).await.map(|()| None),
        N::SendToTask { id, message, max_rounds, .. } => send(app, run, id, message, *max_rounds).await,
        N::Column { .. } => enter(app, run, node).await,
        N::Split { .. } => split(app, run, node).map(Some),
        N::OpenPr { .. } => open_pr(app, run, node).await.map(Some),
        _ => Ok(None),
    }
}

fn over(app: &App, run: &RunState) -> Res<()> {
    let (name, failed) = (name_of(app, run)?, run.failed_steps());
    if failed.is_empty() {
        say(app, &run.task_id, "info", &format!("The workflow \"{name}\" finished"), None);
    } else {
        say(app, &run.task_id, "warning", &format!("The workflow \"{name}\" finished with steps that failed"), Some(&failed.join("\n")));
    }
    app.changes.offer(Change::WorkflowRunSettled { run: run.id.clone(), task: run.task_id.clone(), why: None });
    Ok(())
}

pub async fn advance(app: &App, id: &str) -> Res<()> {
    loop {
        let planned = with_run(app, id, |_, r| {
            if !r.is_running() {
                return Ok(None);
            }
            let at = time::now();
            let ready = r.plan(&at);
            let ended = r.settle(&at);
            Ok(Some((r.clone(), ready, ended)))
        })?;
        let Some((run, ready, ended)) = planned else {
            app.workflows.forget(id);
            return Ok(());
        };
        if ended {
            app.workflows.forget(id);
            return over(app, &run);
        }
        if ready.is_empty() {
            return Ok(());
        }
        for node in &ready {
            // What ran before it may have ended the run.
            let Some(now) = app.read(|t| store::run(t, id))?.filter(|r| r.runs(node)) else { continue };
            let Some(step) = run.graph.node(node) else { continue };
            let done = execute(app, &now, step).await.unwrap_or_else(|e: Error| {
                warn!("workflows", "run {id}, {node}: {e}");
                Some(step::failed(&e))
            });
            if let Some(done) = done {
                record(app, id, node, done)?;
            }
        }
    }
}

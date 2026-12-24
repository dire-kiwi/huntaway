//! A workflow's agent step: an agent that looks at the task's work in a thread of its own, and what it reports.

use rusqlite::Connection;
use serde_json::{Value, json};

use super::engine::{name_of, record, with_run};
use super::state::{Done, RunState, last_ran};
use super::store;
use super::values::{Source, project_review};
use crate::agents::tools::repo::set_thread_servers_off;
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Error, Res};
use crate::git::base::project_of;
use crate::git::run::git;
use crate::platform::changes::ReviewOutcome;
use crate::platform::db::Tx;
use crate::platform::text::{head, some};
use crate::platform::time;
use crate::prompts::review::{REPLIES, UserReplies};
use crate::prompts::workflow_step::{WorkflowStepFacts, WorkflowWork, workflow_step};
use crate::review::model::{refused, unfit};
use crate::review::{Who, change, new_thread, prepare, reset, run_after, say, who, work_of};
use crate::runs::{self, queue::Outgoing};
use crate::tasks::repo::{self, Edit, put};
use crate::threads::readers;

/// Where a task's work is, for a step that looks at it.
pub struct Work {
    pub dir: String,
    pub branch: String,
    pub head: String,
    pub base: Option<String>,
    pub own_start: bool,
    pub elsewhere: bool,
}
pub async fn find(app: &App, task: &Task, project: &Project) -> Res<Work> {
    let ready = task.worktree_path.clone().filter(|_| task.worktree_state == WorktreeState::Ready).zip(task.branch.clone());
    let (dir, branch) = ready.ok_or_else(|| unfit("the task has no worktree"))?;
    let g = git(app, &dir);
    let head = g.commit("HEAD").await.ok_or_else(|| unfit("couldn't read the worktree's HEAD commit"))?;
    let work = work_of(g, task, project, &head).await?;
    Ok(Work { base: work.base, own_start: work.own_start, elsewhere: work.elsewhere, dir, branch, head })
}
/// The run's task and its project, which a step needs.
pub fn task_of(app: &App, run: &RunState) -> Res<(Task, Project)> {
    app.read(|t| {
        let task = repo::get(t, &run.task_id)?.ok_or_else(|| unfit("the task is gone"))?;
        let project = project_of(t, &task)?.ok_or_else(|| unfit("the task has no project"))?;
        Ok((task, project))
    })
}

fn is_step(thread: &Task) -> bool {
    thread.kind == TaskKind::Review && thread.task_type == Some(TaskType::Workflow)
}
/// The thread the step had the last time, when its agent is still the same.
fn thread_before(c: &Connection, earlier: &[RunState], node: &str, task: &str, who: &Who) -> Res<Option<Task>> {
    let Some(id) = earlier.iter().find_map(|r| r.nodes.get(node)?.thread_id.as_ref()) else { return Ok(None) };
    Ok(repo::get(c, id)?.filter(|t| is_step(t) && t.parent_id.as_deref() == Some(task) && who.has(t)))
}

/// Has a step's agent start. Its end comes later, as its run's.
#[allow(clippy::too_many_lines)] // One list of what the agent is told and given.
pub async fn start(app: &App, run: &RunState, node: &WorkflowNode) -> Res<()> {
    let WorkflowNode::Agent { id, name, prompt, output, claude_config_id, model, effort, skills, disabled_mcp_servers, input_only, keep_conversation, .. } =
        node
    else {
        return Ok(());
    };
    if app.config.no_agents {
        return Err(unfit("this host can't run agents"));
    }
    let (task, project) = task_of(app, run)?;
    let work = find(app, &task, &project).await?;
    let verdict = *output == WorkflowOutput::Verdict;
    let w = Workflow { id: run.workflow_id.clone(), name: name_of(app, run)?, graph: run.graph.clone(), ..Workflow::default() };
    let skills = skills.clone().unwrap_or_default();
    let commit = head(&work.head, 10).to_owned();

    let (thread, label, keep, text) = app.tx(|t| {
        let spec = Reviewer { claude_config_id: claude_config_id.clone(), model: model.clone(), effort: effort.clone(), ..Reviewer::default() };
        let who = who(t, &spec, runs::launch::config_of(t, &task)?.as_ref())?;
        let src = Source::of(t, &w, &task, Some(&project), Some(run))?;
        let existing = thread_before(t, &src.earlier, id, &task.id, &who)?;
        let keep = *keep_conversation == Some(true) && existing.as_ref().is_some_and(|x| x.session_id.is_some());

        let before = run.graph.agents_before(id).into_iter().filter_map(|(id, name)| {
            let node = run.nodes.get(id).filter(|r| r.state == WorkflowNodeRunState::Done)?;
            Some((name.to_owned(), node.text.clone()?))
        });
        // It checks what it found itself, once the agent was asked to fix that.
        let recheck = if verdict && !run.rounds.is_empty() {
            let last = store::earlier(t, &run.workflow_id, &task.id, &run.id, true)?;
            let found = last_ran(&last, id).and_then(|r| r.nodes.get(id)).filter(|r| r.port.as_deref() == Some("issues"));
            found.and_then(|r| r.issues.clone()).unwrap_or_default()
        } else {
            vec![]
        };
        let replies = if verdict {
            let r = readers::user_replies(t, &task.id, usize::try_from(REPLIES).ok())?;
            Some(UserReplies { replies: r.replies, earlier: i64::try_from(r.earlier).unwrap_or(i64::MAX) })
        } else {
            None
        };
        let own = src.input(id, "prompt", prompt);
        let instructions = match own.trim() {
            "" if verdict => project_review(Some(&project)),
            "" => format!("Read the work, and report on it as \"{name}\"."),
            _ => own,
        };
        let text = workflow_step(&WorkflowStepFacts {
            title: task.title.clone(),
            description: task.description.clone(),
            pr_url: task.pr_url.clone(),
            work: WorkflowWork {
                key: task.key.clone(),
                branch: work.branch.clone(),
                base: work.base.clone(),
                commit: commit.clone(),
                elsewhere: work.elsewhere,
                own_start: work.own_start,
                last_message: if work.elsewhere { readers::last_assistant_text(t, &task.id)? } else { None },
            },
            workflow: w.name.clone(),
            step: name.clone(),
            instructions,
            output: output.to_string(),
            skills: skills.clone(),
            codex: !who.claude,
            earlier: before.collect(),
            replies,
            recheck,
            input_only: *input_only == Some(true),
            continued: keep,
        });

        let title = format!("{name} ({}) of {}", w.name, task.key);
        let thread = match existing {
            Some(thread) => thread,
            None => new_thread(t, &task, &who, Some(TaskType::Workflow), &title, "")?,
        };
        let after = prepare(t, &thread.id, &who.label, "step", &skills)?;
        set_thread_servers_off(t, &thread.id, disabled_mcp_servers.as_deref().unwrap_or_default())?;
        Ok(((thread, title, after), who.label, keep, text))
    })?;
    let (thread, title, after) = thread;
    if thread.title != title {
        let rename = |_: &Tx<'_>, t: &Task| {
            let mut edit = Edit::of(t);
            put!(edit.title = title);
            Ok(Some((edit, ())))
        };
        change(app, &thread.id, rename).await?;
    }
    if !keep {
        reset(app, &thread.id).await?;
    }
    let recorded = with_run(app, &run.id, |_, r| {
        if !r.runs(id) {
            return Ok(None);
        }
        r.updated_at = time::now();
        let node = r.node_mut(id);
        node.thread_id = Some(thread.id.clone());
        node.label = Some(label);
        node.after_run = Some(after);
        Ok(Some(()))
    })?;
    if recorded.is_none() {
        return Ok(());
    }
    say(app, &thread.id, "info", &format!("Running \"{name}\" on commit {commit}"), None);
    runs::send(app, &thread.id, Outgoing { review: true, ..Outgoing::board(text) }).await?;
    let goes_on = app.read(|t| store::run(t, &run.id))?.is_some_and(|r| r.runs(id) && r.nodes[id].thread_id.as_ref() == Some(&thread.id));
    if !goes_on {
        runs::stop(app, &thread.id).await?;
    }
    Ok(())
}

/// The step a thread's agent works on: its run and node.
fn step_of(c: &Connection, thread: &Task) -> Res<Option<(RunState, String)>> {
    let Some(parent) = &thread.parent_id else { return Ok(None) };
    Ok(store::running(c, Some(parent))?.into_iter().find_map(|r| {
        let here = |(_, n): &(&String, &WorkflowNodeRun)| n.state == WorkflowNodeRunState::Running && n.thread_id.as_ref() == Some(&thread.id);
        let id = r.nodes.iter().find(here).map(|(id, _)| id.clone())?;
        Some((r, id))
    }))
}
/// Whether a run was asked for by the step, and not by one before it in the same thread.
fn asked_for(c: &Connection, thread: &str, r: &RunState, id: &str, run: &str) -> Res<bool> {
    match r.nodes.get(id).and_then(|n| n.after_run.as_deref()) {
        Some(after) => run_after(c, thread, run, Some(after)),
        None => Ok(false),
    }
}

/// Takes a step's verdict, which counts once its agent's run ends.
pub fn submit(app: &App, thread: &Task, run: &str, verdict: &str, summary: Option<&str>, issues: &[String]) -> Res<Value> {
    let (id, node) = app.read(|t| {
        let step = step_of(t, thread)?;
        let (r, node) = step.ok_or_else(|| refused("no workflow step is running in this thread, so there's nothing to submit"))?;
        if !r.graph.node(&node).is_some_and(WorkflowNode::gives_verdict) {
            return Err(refused("this step reports with its last message, not submit_review: end your turn with its output"));
        }
        if !asked_for(t, &thread.id, &r, &node, run)? {
            return Err(refused("the step this run was asked for has ended, so there's nothing to submit"));
        }
        Ok((r.id.clone(), node))
    })?;
    let summary = summary.and_then(some);
    let mut issues: Vec<String> = issues.iter().filter_map(|i| some(i)).collect();
    if verdict == "needs_fixes" && issues.is_empty() {
        issues.push(summary.clone().unwrap_or_else(|| "The step asked for fixes without saying what they are; see its thread.".into()));
    }
    with_run(app, &id, |_, r| {
        if r.runs(&node) {
            r.updated_at = time::now();
            let n = r.node_mut(&node);
            n.verdict = Some(if issues.is_empty() { WorkflowNodeRunVerdict::Pass } else { WorkflowNodeRunVerdict::Issues });
            n.issues = Some(issues).filter(|i| !i.is_empty());
            n.text = summary;
        }
        Ok(Some(()))
    })?;
    Ok(json!({"ok": true, "note": "Recorded. End your turn now with a short summary."}))
}

/// Records what a step's agent came to, now that its run ended: the workflow's run to go on with, and its task.
pub fn ended(app: &App, thread: &str, run: &str, outcome: &ReviewOutcome, attention: Option<&str>) -> Res<Option<(String, String)>> {
    let found = app.read(|t| {
        let Some(thread) = repo::get(t, thread)?.filter(is_step) else { return Ok(None) };
        let Some((r, id)) = step_of(t, &thread)? else { return Ok(None) };
        let ours = asked_for(t, &thread.id, &r, &id, run)?;
        let written = readers::said_since_asked(t, &thread.id)?.as_deref().and_then(some);
        Ok(ours.then_some((r, id, written)))
    })?;
    let Some((r, id, written)) = found else { return Ok(None) };
    let verdict = r.graph.node(&id).is_some_and(WorkflowNode::gives_verdict);
    let node = &r.nodes[&id];
    let done = match (outcome, attention) {
        (ReviewOutcome::Cancelled, _) => Done { state: WorkflowNodeRunState::Stopped, port: None, text: Some("The step was stopped.".into()) },
        (ReviewOutcome::Failed(why), _) => Done::failed(format!("The step failed: {}", why.lines().next().unwrap_or_default())),
        (ReviewOutcome::Ok, Some(asked)) => Done::failed(format!("The step's agent asked: {asked}")),
        (ReviewOutcome::Ok, None) if verdict => match node.verdict {
            None => Done::failed("The step finished without submitting a verdict."),
            Some(v) => Done { text: node.text.clone().or(written), ..Done::port(if v == WorkflowNodeRunVerdict::Pass { "pass" } else { "issues" }) },
        },
        (ReviewOutcome::Ok, None) => match written {
            Some(text) => Done::saying("done", text),
            None => Done::failed("The step finished without writing its output."),
        },
    };
    Ok(record(app, &r.id, &id, done)?.then(|| (r.id.clone(), r.task_id.clone())))
}

/// Why a step couldn't be done, as what came of it.
pub fn failed(e: &Error) -> Done {
    Done::failed(e.text())
}

//! What a run's agent is told (docs/plan/06-agents.md): the system prompt of its thread, what it starts with, and what
//! goes with each message.

pub mod mentions;
pub mod start;
pub mod system;

use rusqlite::Connection;

use self::system::Facts;
use super::access::{DOCS_SERVER, GH_SERVER, github_account};
use super::tools;
use crate::app::App;
use crate::contract::types::*;
use crate::error::Res;
use crate::git;
use crate::platform::config::expand;
use crate::platform::db::Tx;
use crate::platform::row::Rows;
use crate::platform::text::some;
use crate::prompts::assistant::{AssistantProject, OpenTask};
use crate::prompts::code_task::{Github, StackLevel};
use crate::prompts::lost_background::LostWork;
use crate::prompts::pen_brief::{PenBriefFacts, PenBriefTask, pen_brief};
use crate::prompts::plan_command::plan_command;
use crate::prompts::set_note::{SetBrief, SetMember};
use crate::prompts::stack_brief::{HeldBriefFacts, StackBriefFacts, StackBriefLevel, held_brief, stack_brief};
use crate::settings::host as settings;
use crate::tasks::kind::{self, Thread};
use crate::tasks::lanes::{is_merged, stack_of, stacked_below};
use crate::tasks::{pens, repo, stack_threads};
use crate::workflows::facts as workflow;
use crate::{profiles, projects};

/// A task's documents: each one's kind and file.
pub type Files = Vec<(String, String)>;

fn text_in<'a>(docs: &'a Files, label: &str) -> Option<&'a String> {
    docs.iter().find(|(l, _)| l == label).map(|(_, file)| file)
}

/// What a run gives its agent, that the prompt says.
#[derive(Clone, Debug, Default)]
pub struct Told {
    pub codex: bool,
    pub acp: bool,
    pub mode: PermissionMode,
    pub tmp: Option<String>,
    pub desktop_host: Option<String>,
    pub spaces_host: Option<String>,
    pub browser: bool,
    pub docs: bool,
    pub memory: String,
    /// The tasks of its set that it may work in the folders of.
    pub granted: Vec<String>,
}

/// A task's key, as its agent is told it.
pub fn key_of(kind: Thread, task: &Task, project: Option<&Project>, number: i64) -> String {
    let letter = match kind {
        _ if task.group_name.is_some() => "G",
        Thread::Scratch | Thread::PensRoot | Thread::Pen | Thread::Learning => "S",
        Thread::Group => "G",
        Thread::Assistant | Thread::Routine => "A",
        _ => "T",
    };
    format!("{}-{number}", project.map_or(letter, |p| &p.key))
}

fn documents(app: &App, task: &Task) -> Files {
    let folder = app.dir.documents(&task.id);
    let file = |label: &DocumentLabel| {
        let name = match label {
            DocumentLabel::Plan => "plan.html",
            DocumentLabel::Artifact => "artifact.html",
            DocumentLabel::Diagram => "diagram.mmd",
        };
        (label.as_str().to_owned(), folder.join(name).to_string_lossy().into_owned())
    };
    if task.kind != TaskKind::Task {
        return vec![];
    }
    [DocumentLabel::Plan, DocumentLabel::Artifact, DocumentLabel::Diagram].iter().filter(|l| task.labels.contains(l)).map(file).collect()
}

fn project_of(c: &Connection, id: Option<&String>) -> Res<Option<Project>> {
    id.map(|id| projects::repo::get(c, id)).transpose().map(Option::flatten)
}
fn task_of(c: &Connection, id: Option<&String>) -> Res<Option<Task>> {
    id.map(|id| repo::get(c, id)).transpose().map(Option::flatten)
}

fn pen_of(c: &Connection, task: &Task) -> Res<String> {
    let all = pens::of_profile(c, &task.profile_id)?;
    let Some(pen) = all.into_iter().find(|p| Some(&p.id) == task.pen_id.as_ref() || p.thread_id.as_ref() == Some(&task.id)) else {
        return Ok(pen_brief(&None));
    };
    let names = projects::repo::of_profile(c, &pen.profile_id)?;
    let project = |t: &Task| match &t.project_id {
        None => "no project".to_owned(),
        Some(id) => names.iter().find(|p| p.id == *id).map_or_else(|| "another project".into(), |p| p.name.clone()),
    };
    let told =
        |t: &Task| PenBriefTask { key: t.key.clone(), status: t.status.as_str().into(), running: t.running, project: project(t), title: t.title.clone() };
    let inside = repo::wanted(c, "t.pen_id = ? AND t.kind = 'task' ORDER BY t.project_id, t.position, t.created_at", [&pen.id])?;
    Ok(pen_brief(&Some(PenBriefFacts { name: pen.name, id: pen.id, active: pen.active, tasks: inside.iter().map(told).collect() })))
}

fn stack_rows(c: &Connection, task: &Task) -> Res<Vec<Task>> {
    let Some(project) = &task.project_id else { return Ok(vec![]) };
    let mut rows = repo::project_tasks(c, project)?;
    rows.retain(|t| t.kind == TaskKind::Task && t.profile_id == task.profile_id);
    Ok(rows)
}
fn stack_title(bottom: &Task) -> String {
    bottom.stack_title.as_deref().and_then(some).unwrap_or_else(|| bottom.title.clone())
}

fn brief_of(rows: &[Task], parent: Option<&Task>) -> String {
    let Some(stack) = parent.and_then(|p| stack_of(rows, p)) else {
        return match parent.filter(|p| stack_threads::is_held(rows, p)) {
            Some(p) => held_brief(&HeldBriefFacts { key: p.key.clone(), title: p.title.clone(), id: p.id.clone() }),
            None => stack_brief(&None),
        };
    };
    let level = |t: &&Task| StackBriefLevel {
        key: t.key.clone(),
        id: t.id.clone(),
        title: t.title.clone(),
        status: t.status.as_str().into(),
        done: if is_merged(t) { Some("merged".into()) } else { (t.status == Status::Done).then(|| "closed".into()) },
        running: t.running,
        branch: t.branch.clone(),
        base_branch: t.base_branch.clone(),
        worktree: t.worktree_path.clone().filter(|_| t.worktree_state == WorktreeState::Ready),
        pr_url: t.pr_url.clone(),
        github_stack: t.github_stack,
        restack: t.restack.map(|r| r.as_str().to_owned()),
        after: stacked_below(rows, t).and_then(|l| l.task).filter(|b| stack.levels.iter().any(|l| l.id == b.id)).map(|b| b.key.clone()),
    };
    stack_brief(&Some(StackBriefFacts {
        title: stack_title(stack.bottom),
        description: stack.bottom.stack_description.as_deref().and_then(some),
        levels: stack.levels.iter().map(level).collect(),
    }))
}

/// Where a task is in its stack, and the stack's thread, which is made if need be.
fn level_of(app: &App, task: &Task) -> Res<Option<StackLevel>> {
    if task.kind != TaskKind::Task || task.project_id.is_none() {
        return Ok(None);
    }
    let rows = app.read(|t| stack_rows(t, task))?;
    let Some(stack) = stack_of(&rows, task) else { return Ok(None) };
    let thread = match stack_threads::of(&rows, &stack.levels) {
        Some(thread) => thread.key.clone(),
        None => match stack_threads::thread(app, &task.id) {
            Ok(thread) => thread.key,
            Err(_) => return Ok(None),
        },
    };
    let at = stack.levels.iter().position(|l| l.id == task.id).map_or(0, |n| n + 1);
    let count = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
    Ok(Some(StackLevel { title: stack_title(stack.bottom), level: count(at), levels: count(stack.levels.len()), thread }))
}

fn set_of(c: &Connection, task: &Task, run: &Told) -> Res<Option<SetBrief>> {
    if task.kind != TaskKind::Task || (task.set_branch.is_none() && task.lead_id.is_none()) {
        return Ok(None);
    }
    let rows = repo::in_set(c, task.lead_id.as_ref().unwrap_or(&task.id))?;
    if rows.len() < 2 {
        return Ok(None);
    }
    let mut members = vec![];
    for t in rows {
        let p = project_of(c, t.project_id.as_ref())?;
        members.push(SetMember {
            project: p.as_ref().map_or_else(|| "no project".into(), |p| p.name.clone()),
            repository: p.as_ref().map_or_else(|| "none".into(), |p| p.repo_path.clone()),
            worktree: t.worktree_path.clone().filter(|_| t.worktree_state == WorktreeState::Ready),
            branch: t.branch.clone().or_else(|| t.set_branch.clone().filter(|b| !b.is_empty())),
            base: t.base_branch.clone().or_else(|| p.and_then(|p| p.base_branch).and_then(|b| some(&b))),
            status: t.status.as_str().into(),
            closed: t.status == Status::Done && !is_merged(&t),
            lead: t.lead_id.is_none(),
            own: t.id == task.id,
            granted: run.granted.contains(&t.id),
            key: t.key,
            title: t.title,
        });
    }
    Ok(Some(SetBrief { members, no_dirs: run.acp }))
}

fn assistant_project(c: &Connection, id: &str) -> Res<Option<AssistantProject>> {
    let Some(p) = projects::repo::get(c, id)? else { return Ok(None) };
    let is_open = |t: &Task| t.status != Status::Done && kind::of(t).on_board();
    let open = repo::project_tasks(c, id)?.into_iter().filter(is_open);
    let open = open.map(|t| OpenTask { key: t.key, title: t.title, status: t.status.as_str().replace('_', " ") }).collect();
    Ok(Some(AssistantProject { name: p.name, key: p.key, repo_path: p.repo_path, base_branch: p.base_branch, open }))
}

/// The projects a learning thread may read, and the model that builds its pages.
fn learning_of(c: &Connection, thread: &str) -> Res<(Vec<Project>, Option<String>)> {
    #[derive(serde::Deserialize)]
    struct Subject {
        build_model: Option<String>,
        projects: Option<Vec<String>>,
    }
    let Some(subject) = c.row::<Subject>("SELECT build_model, projects FROM learning_subjects WHERE task_id = ?", [thread])? else {
        return Ok((vec![], None));
    };
    let mut reads = vec![];
    for id in subject.projects.unwrap_or_default() {
        reads.extend(projects::repo::get(c, &id)?.filter(|p| p.archived_at.is_none()));
    }
    Ok((reads, subject.build_model.and_then(|m| some(&m))))
}

/// The facts of a prompt that are the board's own; the ones that come from git are added to them.
fn facts(app: &App, c: &Tx<'_>, task: &Task, kind: Thread, run: &Told) -> Res<Facts> {
    let project = project_of(c, task.project_id.as_ref())?;
    let profile = profiles::need(c, &task.profile_id)?;
    let in_group = |p: &Project| p.group_name == task.group_name && p.archived_at.is_none();
    let group = if task.kind == TaskKind::Task && project.is_none() && task.group_name.is_some() {
        projects::repo::of_profile(c, &task.profile_id)?.into_iter().filter(in_group).collect()
    } else {
        vec![]
    };
    let parent = task_of(c, task.parent_id.as_ref())?;
    let (learning_projects, builder) = if kind == Thread::Learning { learning_of(c, &task.id)? } else { (vec![], None) };
    let about = task.assistant_project_id.as_ref().filter(|_| kind == Thread::Assistant);
    Ok(Facts {
        stack_brief: if kind == Thread::Stack { brief_of(&stack_rows(c, task)?, parent.as_ref()) } else { String::new() },
        parent: parent.filter(|_| task.kind == TaskKind::Review),
        group,
        docs: documents(app, task),
        target: task_of(c, task.merges_into.as_ref())?.filter(|t| t.status != Status::Done),
        codex: run.codex,
        acp: run.acp,
        plan: run.mode == PermissionMode::Plan,
        github_account: github_account(project.as_ref(), &profile),
        profiles: profiles::all(c)?,
        profile,
        project,
        pen: if kind == Thread::Pen { pen_of(c, task)? } else { String::new() },
        memory: run.memory.clone(),
        builder: builder.filter(|_| !run.codex),
        learning_projects,
        assistant_project: about.map(|id| assistant_project(c, id)).transpose()?.flatten(),
        desktop_host: run.desktop_host.clone(),
        spaces_host: run.spaces_host.clone(),
        browser_tools: run.browser,
        a2ui: settings::has_experiment(c, "a2ui")?,
        tmp: run.tmp.clone(),
        task: task.clone(),
        ..Facts::default()
    })
}

async fn github(app: &App, task: &Task, project: Option<&Project>) -> Option<Github> {
    let project = project.filter(|_| task.kind == TaskKind::Task && task.branch.is_some())?;
    let base = task.base_branch.clone().or_else(|| project.base_branch.as_deref().and_then(some));
    git::remote::github(app, &expand(&project.repo_path, &app.config.home), base.as_deref()).await
}

async fn system_of(app: &App, mut facts: Facts, kind: Thread, run: &Told) -> Res<String> {
    let given = tools::for_run(app, &facts.task, false)?;
    facts.gh_tools = given.uses(GH_SERVER, true);
    facts.docs_tools = given.uses(DOCS_SERVER, run.docs);
    facts.board_pr = app.read(|t| workflow::board_opens_pr(t, &facts.task))?;
    facts.github = github(app, &facts.task, facts.project.as_ref()).await;
    Ok(system::system(kind, &facts))
}

/// A task as its agent is told of it: once the one it was stacked on has landed, it is on what that one landed on.
fn as_told(c: &Connection, task: &Task) -> Res<Task> {
    let on = match &task.start_from {
        Some(StartFrom::Task { task_id }) => Some(task_id),
        _ => None,
    };
    if (on.is_none() && task.merges_into.is_none()) || task.branch.is_none() {
        return Ok(task.clone());
    }
    let project = project_of(c, task.project_id.as_ref())?;
    let base = git::stacks::base(c, task, project.as_ref())?;
    let landed = task_of(c, on)?.is_some_and(|below| is_merged(&below));
    let moved = base != task.base_branch || landed;
    Ok(if moved { Task { base_branch: base, start_from: None, ..task.clone() } } else { task.clone() })
}

pub async fn system(app: &App, id: &str, run: &Told) -> Res<String> {
    let now = app.read(|t| repo::need(t, id))?;
    let kind = kind::of(&now);
    let level = if kind == Thread::Code { level_of(app, &now)? } else { None };
    let facts = app.read(|t| {
        let mut facts = facts(app, t, &as_told(t, &now)?, kind, run)?;
        facts.stack_level = level;
        facts.set = if kind == Thread::Code { set_of(t, &now, run)? } else { None };
        Ok(facts)
    })?;
    system_of(app, facts, kind, run).await
}

/// What a run starts with, for a message.
pub fn start(app: &App, id: &str, text: &str, lost: &[LostWork]) -> Res<String> {
    app.read(|t| {
        let task = repo::need(t, id)?;
        let project = project_of(t, task.project_id.as_ref())?;
        let workflow = workflow::start_instructions(t, &task)?;
        let facts = start::Facts { kind: kind::of(&task), project: project.as_ref(), docs: &documents(app, &task), workflow, lost, task: &task };
        let mut failed = Ok(());
        let prompt = start::run_prompt(facts, text, |scanned| match mentions::note(t, &task, scanned) {
            Ok(note) => note,
            Err(e) => {
                failed = Err(e);
                String::new()
            }
        });
        failed.map(|()| prompt)
    })
}

/// A message to an agent that is at work.
pub fn steer(app: &App, id: &str, text: &str) -> Res<String> {
    app.read(|t| {
        let task = repo::need(t, id)?;
        if task.kind != TaskKind::Task {
            return Ok(text.to_owned());
        }
        let docs = documents(app, &task);
        let sent = match (start::plan_rest(text), text_in(&docs, "plan")) {
            (Some(rest), Some(file)) => plan_command(file, &rest.to_owned(), false),
            _ => text.to_owned(),
        };
        let note = mentions::note(t, &task, text)?;
        Ok(if note.is_empty() { sent } else { format!("{}{note}", sent.trim_end()) })
    })
}

/// The agent a project's tasks start with.
fn runtime_of(c: &Connection, project: &Project, profile: &Profile) -> Res<Agent> {
    let own = project.claude_config_ids.as_ref().filter(|ids| !ids.is_empty()).unwrap_or(&profile.claude_config_ids);
    for id in own {
        if let Some(config) = profiles::configs::get(c, id)? {
            return Ok(config.agent);
        }
    }
    Ok(Agent::Claude)
}

/// The system prompt that a new task of a project's would get, for its settings to show.
pub async fn preview(app: &App, id: &str, o: &SystemPromptOptions) -> Res<SystemPromptPreview> {
    let project = projects::get(app, id)?;
    let scratch = o.r#type == Some(SystemPromptOptionsType::Scratch);
    let worktree = !scratch && o.worktree.unwrap_or(project.use_worktrees) && project.is_git;
    let base = match project.base_branch.as_deref().and_then(some) {
        _ if !worktree => None,
        Some(base) => Some(base),
        None => git::run::git(app, &project.repo_path).current_branch().await,
    };
    let (mut facts, kind, run) = app.read(|t| {
        let number = t.one::<i64>("SELECT next_number FROM projects WHERE id = ?", [&project.id])?.unwrap_or(1);
        let name = format!("{number}-task-title");
        let given = o.labels.as_deref().unwrap_or_default();
        let task = Task {
            id: "<task id>".into(),
            profile_id: project.profile_id.clone(),
            project_id: Some(project.id.clone()),
            task_type: scratch.then_some(TaskType::Scratch),
            labels: [DocumentLabel::Plan, DocumentLabel::Artifact, DocumentLabel::Diagram].into_iter().filter(|l| given.contains(l)).collect(),
            number,
            title: "Task title".into(),
            use_worktree: worktree,
            worktree_path: worktree.then(|| format!("{}/{name}", project.worktrees_root)),
            branch: worktree.then(|| format!("ia/{}-{name}", project.key.to_lowercase())),
            base_branch: base,
            ..Task::default()
        };
        let profile = profiles::need(t, &project.profile_id)?;
        let runtime = o.runtime.map_or_else(|| runtime_of(t, &project, &profile), Ok)?;
        let mode = o
            .permission_mode
            .or(project.permission_mode)
            .map_or_else(|| Ok(settings::get(t)?.default_permission_mode), |m| Ok::<_, crate::error::Error>(Some(m)))?;
        let run = Told { codex: runtime != Agent::Claude, acp: runtime == Agent::Acp, mode: mode.unwrap_or_default(), ..Told::default() };
        let kind = kind::of(&task);
        Ok((facts(app, t, &task, kind, &run)?, kind, (run, runtime)))
    })?;
    facts.project = Some(project);
    let text = system_of(app, facts, kind, &run.0).await?;
    Ok(SystemPromptPreview { text, runtime: run.1, permission_mode: run.0.mode })
}

//! What a run is started with (docs/plan/07-runs.md): its config, folder and prompts, once the task's worktree is ready.

use std::path::Path;

use rusqlite::Connection;
use serde_json::{Value, json};

use super::background;
use super::dir::Spec;
use super::run::{self, Kind, Run};
use crate::agents::claude::launch::{self as claude, BoardMcp, Claude, Launch};
use crate::agents::prompt::{self, Told};
use crate::agents::{access, approvals, models, tools};
use crate::app::{App, Inner};
use crate::assistant::Started;
use crate::contract::types::*;
use crate::error::{Error, Res, external};
use crate::platform::db::Tx;
use crate::platform::lock::Lock;
use crate::platform::row::Cols;
use crate::platform::text::{some, uuid};
use crate::profiles::{self, configs};
use crate::prompts::lost_background::LostWork;
use crate::settings::host as settings;
use crate::tasks::kind::{self, Thread};
use crate::tasks::repo::{self, Edit, put};
use crate::tasks::{lanes, stack_threads, tmp};
use crate::{assistant, git, learning, mcp, projects, telemetry, threads};

/// A run that is ready to start.
pub struct Prepared {
    pub spec: Spec,
    pub writes_documents: bool,
    pub rewind: Option<Rewind>,
    /// What an assistant's conversation is told by this run.
    pub started: Option<Started>,
    /// What telemetry says of its start.
    pub told: Value,
}

/// What telemetry says of a run's start.
pub(super) fn start_row(runtime: Agent, run: &Run, task: &Task, l: &claude::Launch<'_>) -> Value {
    json!({
        "event": "run_start", "run_id": run.id, "kind": run.kind.as_str(), "runtime": runtime.as_str(), "model": l.model.as_deref().unwrap_or_default(),
        "effort": l.effort.as_deref().unwrap_or_default(), "attrs": {"permission_mode": l.mode, "resume": task.session_id.is_some()},
    })
}

pub(super) fn own(s: Option<&String>) -> Option<String> {
    s.and_then(|s| some(s))
}

/// The config a thread's runs go by: its own, or the first there is while it has no conversation yet.
pub fn config_of(c: &Connection, task: &Task) -> Res<Option<AgentConfig>> {
    if let Some(id) = &task.claude_config_id {
        if let Some(own) = configs::get(c, id)? {
            return Ok(Some(own));
        }
    } else if task.session_id.is_some() {
        return Ok(None);
    }
    match repo::configs(c, &task.profile_id, task.project_id.as_deref())?.first() {
        Some(first) => configs::get(c, first),
        None => Ok(None),
    }
}
/// The folder of the CLI's login, which is the conversation's while that is there still.
fn config_dir_of(app: &Inner, c: &Connection, task: &Task, config: Option<&AgentConfig>) -> Res<Option<String>> {
    let current = config.and_then(|cfg| some(&cfg.config_dir));
    let Some(session) = &task.session_id else { return Ok(current) };
    let was = run::session_start(c, &task.id, session)?.and_then(|r| r.config_dir).map(|d| d.trim().to_owned());
    Ok(match was {
        Some(was) if Some(&was) != current.as_ref() && !was.is_empty() && Path::new(&app.config.expand(&was)).exists() => Some(was),
        Some(was) if was.is_empty() => None,
        _ => current,
    })
}
/// The environment of a config with an API of its own.
pub fn api_env(c: &Connection, config: Option<&AgentConfig>) -> Res<Vec<(String, Option<String>)>> {
    let Some(config) = config.filter(|c| c.agent == Agent::Claude) else { return Ok(vec![]) };
    let Some(url) = own(config.api_url.as_ref()) else { return Ok(vec![]) };
    let key = configs::keys(c, &config.id)?.api_key.unwrap_or_default();
    let set = |name: &str, value: String| (name.to_owned(), Some(value));
    Ok(vec![set("ANTHROPIC_BASE_URL", url.trim_end_matches('/').to_owned()), set("ANTHROPIC_AUTH_TOKEN", key), set("ANTHROPIC_API_KEY", String::new())])
}

fn made(path: String) -> String {
    let _ = std::fs::create_dir_all(&path);
    path
}
/// The folder a thread's agent works in.
pub fn cwd_of(app: &Inner, c: &Connection, task: &Task, repo_path: Option<&str>) -> Res<String> {
    if task.kind == TaskKind::Task {
        if let Some(dir) = task.work_dir.as_ref().filter(|d| !d.is_empty()) {
            let own = if dir.starts_with(['/', '~']) { app.config.expand(dir) } else { app.dir.file(dir).to_string_lossy().into_owned() };
            return Ok(made(own));
        }
        if matches!(task.task_type, Some(TaskType::Pen | TaskType::Scratch | TaskType::Learning)) {
            return Ok(made(app.dir.documents(&task.id).to_string_lossy().into_owned()));
        }
    }
    if let (TaskKind::Review, Some(parent)) = (task.kind, &task.parent_id)
        && let Some(path) = repo::get(c, parent)?.filter(|p| p.worktree_state == WorktreeState::Ready).and_then(|p| p.worktree_path)
    {
        return Ok(path);
    }
    if let Some(path) = task.worktree_path.as_deref().or(repo_path) {
        return Ok(path.to_owned());
    }
    Ok(made(app.dir.profile(&task.profile_id).join("scratch").to_string_lossy().into_owned()))
}

/// The worktrees of a stack's levels, for its own thread.
pub(super) fn stack_dirs(c: &Connection, task: &Task) -> Res<Vec<String>> {
    let (Some(TaskType::Stack), Some(parent), Some(project)) = (task.task_type, &task.parent_id, &task.project_id) else { return Ok(vec![]) };
    let Some(parent) = repo::get(c, parent)? else { return Ok(vec![]) };
    let rows: Vec<Task> = repo::project_tasks(c, project)?.into_iter().filter(|t| t.kind == TaskKind::Task && t.profile_id == task.profile_id).collect();
    let levels = match lanes::stack_of(&rows, &parent) {
        Some(stack) => stack.levels,
        None if stack_threads::is_held(&rows, &parent) => vec![&parent],
        None => vec![],
    };
    let open = levels.iter().filter(|l| l.status != Status::Done && l.worktree_state == WorktreeState::Ready);
    Ok(open.filter_map(|l| l.worktree_path.clone()).collect())
}
fn is_lead(t: &Task) -> bool {
    t.kind == TaskKind::Task && t.lead_id.is_none() && t.set_branch.as_ref().is_some_and(|b| !b.is_empty())
}
fn note(app: &App, task: &str, level: &str, said: &str, detail: &str) {
    let done = app.tx(|t| if detail.is_empty() { threads::notice(t, task, level, said) } else { threads::notice_with(t, task, level, said, detail) });
    if let Err(e) = done {
        crate::warn!("runs", "task={task} a notice: {e}");
    }
}

/// Makes the worktrees of the tasks that a lead works on with its own.
async fn set_up_followers(app: &App, lead: &Task) -> Res<()> {
    if !is_lead(lead) {
        return Ok(());
    }
    for f in app.read(|t| repo::in_set(t, &lead.id))?.into_iter().skip(1) {
        let is_ready = f.worktree_state == WorktreeState::Ready && f.worktree_path.as_ref().is_some_and(|p| Path::new(&app.config.expand(p)).exists());
        if f.status == Status::Done || f.running || is_ready {
            continue;
        }
        note(app, &lead.id, "info", &format!("Setting up {}'s worktree…", f.key), "");
        match git::worktrees::setup(app, &f.id, false).await {
            Ok(_) => {
                let waits = format!("This task waits in To do while its lead, {}, works in this worktree", lead.key);
                let why = "Its own agent starts only for its own work: a review round's fixes, a merge conflict, or a message from the lead or the user.";
                note(app, &f.id, "info", &waits, why);
            }
            Err(Error::NotFound { .. }) => {}
            Err(e) => {
                let project = app.read(|t| f.project_id.as_ref().map_or(Ok(None), |p| projects::repo::get(t, p)))?;
                let of = project.map(|p| format!(" ({}, {})", p.name, p.repo_path)).unwrap_or_default();
                let which = format!("{}'s worktree{of}", f.key);
                note(app, &lead.id, "error", &format!("Couldn't set up {which}"), &e.text());
                return Err(external("git", format!("{which} couldn't be set up: {}", e.text())));
            }
        }
    }
    Ok(())
}
/// Lets a lead's run work in the worktrees of the tasks that wait for it.
async fn grant_set(app: &App, run: &Run, lead: &Task) -> Res<Vec<Task>> {
    let mut given = vec![];
    if !is_lead(lead) || run.kind != Kind::Prompt {
        return Ok(given);
    }
    for f in app.read(|t| repo::in_set(t, &lead.id))?.into_iter().skip(1) {
        let _held = app.lock(Lock::Task, &f.id).await;
        let granted = app.tx(|t| {
            let now = repo::get(t, &f.id)?.filter(|f| super::sets::awaits_lead(f) && f.worktree_state == WorktreeState::Ready && f.worktree_path.is_some());
            let Some(now) = now else { return Ok(None) };
            if run::has_active(t, &now.id)? {
                return Ok(None);
            }
            run::grant(t, &run.id, &now.id)?;
            Ok(Some(now))
        })?;
        given.extend(granted);
    }
    Ok(given)
}

/// Waits until the task's files are as the run needs them.
async fn prepare_work(app: &App, run: &Run, start: Task, project: Option<&Project>) -> Res<Task> {
    let mut task = start;
    let of_review = task.parent_id.clone().filter(|_| task.kind == TaskKind::Review);
    git::restack::settled(app, of_review.as_deref().unwrap_or(&task.id)).await;
    if project.is_some() {
        if let Some(parent) = &of_review {
            let parent = app.read(|t| repo::get(t, parent))?;
            if parent.is_some_and(|p| p.worktree_state != WorktreeState::Ready && p.use_worktree) {
                return Err(external("git", "the task's worktree isn't set up"));
            }
        } else if task.kind == TaskKind::Task && task.use_worktree && task.work_dir.is_none() {
            if task.worktree_state != WorktreeState::Ready {
                note(app, &task.id, "info", "Setting up worktree…", "");
            }
            task = git::worktrees::setup(app, &task.id, false).await?;
            set_up_followers(app, &task).await?;
        }
    }
    git::checkpoints::before_run(app, &task, run).await;
    app.read(|t| repo::need(t, &task.id))
}

/// Writes the config a thread starts with to it, once it has a conversation to go with it.
fn settle_config(t: &Tx<'_>, task: &Task, config: &AgentConfig, at: &str) -> Res<Task> {
    let mut edit = Edit::of(task);
    put!(edit.claude_config_id = Some(config.id.clone()));
    repo::write(t, &task.id, &edit, at)?;
    repo::need(t, &task.id)
}

/// What every CLI's run is made from.
pub(super) struct Common {
    pub(super) task: Task,
    pub(super) project: Option<Project>,
    pub(super) profile: Profile,
    pub(super) host: HostSettings,
    pub(super) config: Option<AgentConfig>,
    pub(super) docs: Option<String>,
    pub(super) granted: Vec<Task>,
    pub(super) started: Option<Started>,
}
fn lost_of(lost: Vec<repo::Lost>) -> Vec<LostWork> {
    lost.into_iter().map(|l| LostWork { kind: l.kind, label: l.label, running: l.running }).collect()
}

/// What an agent is started with, apart from what its CLI takes besides.
pub(super) async fn common<'a>(app: &'a App, run: &'a Run, text: &str, codex: bool, acp: bool) -> Res<(Common, Launch<'a>)> {
    let project_id = app.read(|t| repo::need(t, &run.task_id))?.project_id;
    if let Some(project) = &project_id {
        git::relocation::settled(app, project).await;
    }
    let (task, project, profile, host, config) = app.tx(|t| {
        let mut task = repo::need(t, &run.task_id)?;
        let config = config_of(t, &task)?;
        if let Some(config) = config.as_ref().filter(|_| task.claude_config_id.is_none() && task.session_id.is_none()) {
            task = settle_config(t, &task, config, &run.created_at)?;
        }
        let project = task.project_id.as_ref().map_or(Ok(None), |p| projects::repo::get(t, p))?;
        let profile = profiles::need(t, &task.profile_id)?;
        Ok((task, project, profile, settings::get(t)?, config))
    })?;
    let compact = run.kind == Kind::Compact;
    let task = prepare_work(app, run, task, project.as_ref()).await?;
    let own = assistant::launch(app, &task, (!compact).then_some(text)).await?;
    let (cwd, memory, preface, started) = match own {
        Some(l) => (l.cwd, l.memory, l.preface, Some(l.started)),
        None => (app.read(|t| cwd_of(app, t, &task, project.as_ref().map(|p| p.repo_path.as_str())))?, String::new(), String::new(), None),
    };
    let docs = (task.kind == TaskKind::Task && !task.labels.is_empty()).then(|| made(app.dir.documents(&task.id).to_string_lossy().into_owned()));
    let mode = task.permission_mode.or(project.as_ref().and_then(|p| p.permission_mode)).or(host.default_permission_mode).unwrap_or_default();
    let said = if compact {
        if codex { String::new() } else { text.to_owned() }
    } else {
        let said = prompt::start(app, &task.id, text, &lost_of(background::take_lost(app, &task.id)?))?;
        prompt::start::with_preface(&preface, &said)
    };
    let tmp = tmp::ensure(app, &task);
    crate::plugins::ready(app).await;
    let served = mcp::Served { spaces: crate::spaces::are_available(app).await, ..mcp::served(app) };
    let granted = if acp { vec![] } else { grant_set(app, run, &task).await? };
    let here = |on: bool| on.then(|| app.identity.host_name.clone());
    let told = Told {
        codex,
        acp,
        mode,
        tmp: tmp.clone(),
        desktop_host: here(served.desktop),
        spaces_host: here(served.spaces),
        browser: served.browser,
        docs: served.plugins.iter().any(|p| p.name == access::DOCS_SERVER),
        memory,
        granted: granted.iter().map(|t| t.id.clone()).collect(),
    };
    let system_prompt = prompt::system(app, &task.id, &told).await?;
    let config_dir = app.read(|t| config_dir_of(app, t, &task, config.as_ref()))?;
    let board = BoardMcp {
        url: format!("http://127.0.0.1:{}/api/mcp/{}/", app.port(), run.id),
        secret: app.identity.run_secret(&run.id),
        manifest: mcp::manifest(app, &task),
    };
    let github_account = access::github_account(project.as_ref(), &profile);
    let shared = Launch {
        run: &run.id,
        dir: app.run_dir(&run.id),
        kind: run.kind,
        cwd,
        exe: &app.config.exe,
        home: &app.config.home,
        config_dir,
        tmp,
        model: None,
        effort: None,
        mode,
        tools: tools::for_run(app, &task, true)?,
        served,
        github_account,
        prompt: said,
        prompt_id: uuid(),
        system_prompt,
        mcp: board,
    };
    Ok((Common { task, project, profile, host, config, docs, granted, started }, shared))
}

async fn claude(app: &App, run: &Run, text: &str) -> Res<Prepared> {
    let (c, mut l) = common(app, run, text, false, false).await?;
    let (task, project) = (&c.task, c.project.as_ref());
    let custom = c.config.as_ref().is_some_and(|cfg| own(cfg.api_url.as_ref()).is_some());
    let shared = [project.and_then(|p| p.model.as_ref()), c.profile.default_model.as_ref(), c.host.default_model.as_ref()];
    let fits = |m: &String| custom || !(models::is_codex(m) || models::is_codex_alias(m));
    l.model = own(task.model.as_ref()).or_else(|| shared.into_iter().filter_map(own).find(fits));
    let effort = task.effort.map(|e| e.as_str()).or(c.host.default_effort.map(|e| e.as_str())).map(str::to_owned);
    l.effort.clone_from(&effort);
    let experiment = |id: &str| c.host.experiments.as_ref().is_some_and(|all| all.iter().any(|e| e == id));
    let rewind = task.rewind.clone().filter(|r| task.session_id.as_ref() == Some(&r.session));
    let is_learning = kind::of(task) == Thread::Learning;
    let made = app.read(|t| {
        let mut dirs: Vec<String> = vec![];
        let mut agents = None;
        if let (Some(group), None, TaskKind::Task) = (&task.group_name, project, task.kind) {
            let all = projects::repo::of_profile(t, &c.profile.id)?;
            dirs.extend(all.into_iter().filter(|p| p.group_name.as_ref() == Some(group) && p.archived_at.is_none()).map(|p| p.repo_path));
        }
        if is_learning {
            let reads = learning::reads(app, t, &task.id)?;
            dirs.extend(reads.folders);
            agents = reads.builder.map(|model| claude::builder(&model, project.is_some()));
        }
        dirs.extend(stack_dirs(t, task)?.iter().map(|p| app.config.expand(p)));
        dirs.extend(c.granted.iter().filter_map(|t| t.worktree_path.as_ref()).map(|p| app.config.expand(p)));
        dirs.extend(c.docs.clone().filter(|d| *d != l.cwd));
        let began = task.session_id.as_ref().map_or(Ok(None), |s| run::session_start(t, &task.id, s))?;
        Ok(Claude {
            program: app.config.claude_bin.clone(),
            api_env: api_env(t, c.config.as_ref())?,
            telemetry_env: telemetry::claude_env(app, t, &task.id, &run.id, l.config_dir.as_deref()),
            resume_at: rewind.as_ref().and_then(|r| r.resume_at.clone()),
            output_style: tools::style_of(task, project, Some(&c.profile)),
            code_mode: if task.session_id.is_none() { experiment("code_mode") } else { began.is_some_and(|r| r.code_mode) },
            chrome: experiment("claude_chrome"),
            agents,
            rules: approvals::for_task(t, task)?,
            add_dirs: dirs,
        })
    })?;
    let cols = Cols::new().set("config_dir", l.config_dir.as_deref().unwrap_or_default()).set("effort", claude::recorded_effort(effort.as_deref()));
    app.tx(|t| run::update(t, &run.id, &cols))?;
    let told = start_row(Agent::Claude, run, task, &l);
    Ok(Prepared { told, spec: claude::launch(task, l, made), writes_documents: c.docs.is_some(), rewind, started: c.started })
}

/// Gets a run ready to start on a message.
pub async fn prepare(app: &App, run: &Run, text: &str) -> Res<Prepared> {
    let config = app.read(|t| config_of(t, &repo::need(t, &run.task_id)?))?;
    match config.map_or(Agent::Claude, |c| c.agent) {
        Agent::Claude => claude(app, run, text).await,
        Agent::Codex => super::launch_codex::prepare(app, run, text).await,
        Agent::Acp => super::launch_acp::prepare(app, run, text).await,
    }
}

/// What a thread without a project starts its next conversation with, by its profile's settings.
pub fn thread_start(c: &Connection, task: &Task) -> Res<Option<Edit>> {
    if task.kind != TaskKind::Task || task.project_id.is_some() {
        return Ok(None);
    }
    let assistants = matches!(task.task_type, Some(TaskType::Assistant | TaskType::Routine));
    if !assistants && !matches!(task.task_type, Some(TaskType::Pens | TaskType::Pen)) {
        return Ok(None);
    }
    let profile = profiles::get(c, &task.profile_id)?;
    let picked = profile.as_ref().and_then(|p| if assistants { p.assistant_config_id.clone() } else { p.threads_config_id.clone() });
    let available = repo::configs(c, &task.profile_id, None)?;
    let config = available.iter().find(|id| Some(*id) == picked.as_ref()).or_else(|| available.first()).cloned();
    let mut edit = Edit::of(task);
    put!(edit.claude_config_id = config.clone());
    if assistants {
        let agent = |cfg: Option<AgentConfig>| cfg.map_or(Agent::Claude, |c| c.agent);
        let now = agent(config.map_or(Ok(None), |id| configs::get(c, &id))?);
        let is_gone = match &task.claude_config_id {
            Some(id) => configs::get(c, id)?.is_none(),
            None => false,
        };
        let kept = !is_gone && agent(config_of(c, task)?) == now;
        let model = own(profile.as_ref().and_then(|p| p.assistant_model.as_ref())).or_else(|| task.model.clone().filter(|_| kept));
        let effort = profile.and_then(|p| p.assistant_effort).or(task.effort.filter(|_| kept));
        put!(edit.model = model);
        put!(edit.effort = effort);
    }
    Ok(Some(edit))
}

type Env = Vec<(String, Option<String>)>;
/// Where the user's own terminal in a thread starts, and with what login.
pub fn work_env(app: &Inner, task: &Task) -> Res<(String, Env)> {
    app.read(|t| {
        let project = task.project_id.as_ref().map_or(Ok(None), |p| projects::repo::get(t, p))?;
        let at = app.config.expand(&cwd_of(app, t, task, project.as_ref().map(|p| p.repo_path.as_str()))?);
        let gone = task.worktree_path.as_ref().is_some_and(|w| app.config.expand(w) == at) && !Path::new(&at).exists();
        let cwd = project.filter(|_| gone).map_or(at, |p| app.config.expand(&p.repo_path));
        let config = config_of(t, task)?;
        let mut env = api_env(t, config.as_ref())?;
        let home = match config.as_ref().map(|c| c.agent) {
            Some(Agent::Codex) => "CODEX_HOME",
            Some(Agent::Acp) => "GEMINI_HOME",
            _ => "CLAUDE_CONFIG_DIR",
        };
        if let Some(dir) = config_dir_of(app, t, task, config.as_ref())? {
            env.push((home.to_owned(), Some(app.config.expand(&dir))));
        }
        Ok((cwd, env))
    })
}

//! What a run is told (apps/server/src/agents/Prompts.ts; docs/plan/07-agents.md, Prompts): the facts the prompt
//! builders read ([`PromptContext`]), gathered from the board's rows, and huntaway-prompts' builders called on them.
//! The texts are huntaway-prompts'; this is the gathering.
//!
//! A project's workflows are read through the board's `WorkflowFacts` ([`Prompts::set_areas`]): a column's start text
//! and `boardPr`. A stack's thread is told of its stack and a level of that thread (HE-105, [`stack`]), which is made
//! through what the composition root gives ([`Prompts::set_stack_threads`]). GitHub is read through `TaskBase::github`
//! when the composition root gives a `TaskBase`. `preview` is `projects.systemPrompt`'s.

pub mod stack;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use huntaway_board::tasks::lanes::{stack_of, stack_thread_of};
use huntaway_board::tasks::repo as tasks;

use crate::claude::access::{DOCS_SERVER, GH_SERVER, uses_server};
use huntaway_git::TaskBase;
use huntaway_platform::db::Db;
use huntaway_prompts::build::context::{
    PromptContext, PromptGroupProject, PromptParent, PromptProfile, PromptProfileAccess,
    PromptProject, PromptTask, ThreadKind,
};
use huntaway_prompts::build::mentions::{
    MentionBoard, MentionFor, MentionProject, MentionTask, mention_keys, mentions_note,
};
use huntaway_prompts::build::start::{FirstPromptFacts, mentions_scanned, plan_rest, run_prompt};
use huntaway_prompts::build::system::system_prompt;
use huntaway_prompts::js;
use huntaway_prompts::texts::code_task::{Github, SetBrief, SetMember, StackLevel, Target};
use huntaway_prompts::texts::common::LostWork;
use huntaway_prompts::texts::documents::{DocumentFile, DocumentLabel, plan_command};
use huntaway_prompts::texts::threads::{PenBrief, PenBriefTask, pen_brief};
use huntaway_protocol::contracts::{
    DocumentLabel as WireLabel, PermissionMode, Status, Task, TaskKind,
};
use huntaway_protocol::domain::thread_kind::{
    ThreadKind as Kind, ThreadKindFields, thread_kind_of,
};
use huntaway_store::rows::{pen, profile, project, settings, task as task_rows};
use rusqlite::Connection;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Why the facts couldn't be gathered: the task isn't there, or the database failed.
#[derive(Debug, Clone, PartialEq)]
pub enum PromptError {
    TaskNotFound(String),
    Failed(String),
}

impl std::fmt::Display for PromptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PromptError::TaskNotFound(id) => write!(f, "no task {id}"),
            PromptError::Failed(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for PromptError {}

impl From<huntaway_board::Fail> for PromptError {
    fn from(e: huntaway_board::Fail) -> Self {
        PromptError::Failed(format!("{e:?}"))
    }
}

impl From<huntaway_store::Error> for PromptError {
    fn from(e: huntaway_store::Error) -> Self {
        PromptError::Failed(e.to_string())
    }
}

impl From<rusqlite::Error> for PromptError {
    fn from(e: rusqlite::Error) -> Self {
        PromptError::Failed(e.to_string())
    }
}

type Result<T> = std::result::Result<T, PromptError>;

/// What decides what a run is told besides its thread (`RunTold`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RunTold {
    /// Any agent but Claude Code.
    pub codex: bool,
    pub acp: bool,
    pub permission_mode: Option<PermissionMode>,
    /// The task's temp folder (its `TMPDIR`).
    pub tmp: Option<String>,
    pub desktop_host: Option<String>,
    pub spaces_host: Option<String>,
    pub browser_tools: bool,
    /// HE-42: the board serves a `docs` server.
    pub docs_server: bool,
    /// 6.7: the assistant's memory.
    pub memory: Option<String>,
    /// HE-118: the set's tasks whose worktrees a lead's run was given.
    pub granted: Vec<String>,
}

/// One type through JSON as another, field by field: the rows and wire types name their fields as the builders' facts
/// do (the TypeScript passes the rows themselves).
fn recast<A: Serialize, B: DeserializeOwned>(a: &A) -> Result<B> {
    serde_json::to_value(a)
        .and_then(serde_json::from_value)
        .map_err(|e| PromptError::Failed(format!("the prompt's facts don't read: {e}")))
}

/// The builders' kind of thread.
pub fn prompt_kind(kind: &Kind) -> ThreadKind {
    match kind {
        Kind::Code { .. } => ThreadKind::Code,
        Kind::Document { .. } => ThreadKind::Document,
        Kind::Scratch { .. } => ThreadKind::Scratch,
        Kind::Group { .. } => ThreadKind::Group,
        Kind::Assistant => ThreadKind::Assistant,
        Kind::Routine { .. } => ThreadKind::Routine,
        Kind::PensRoot => ThreadKind::PensRoot,
        Kind::Pen { .. } => ThreadKind::Pen,
        Kind::Stack { .. } => ThreadKind::Stack,
        Kind::Learning { .. } => ThreadKind::Learning,
        Kind::Review { .. } => ThreadKind::Review,
        Kind::Summary { .. } => ThreadKind::Summary,
        Kind::WorkflowStep { .. } => ThreadKind::WorkflowStep,
    }
}

/// What a thread is told to do when it starts (`startInstructions(threadKindOf(task), project, null)`): its project's
/// start prompt for a code task, else the default (the thread shows this, as the TypeScript's does; the agent is sent
/// a workflow's column text, `Prompts::start`).
pub fn start_instructions_for(task: &Task, project: Option<&project::ProjectRow>) -> String {
    let kind = prompt_kind(&thread_kind_of(&ThreadKindFields::from(task)));
    let project: Option<PromptProject> = project.and_then(|p| recast(p).ok());
    huntaway_prompts::build::start::start_instructions(kind, project.as_ref(), None)
}

/// The file of a document label in a task's folder.
fn document_file(label: WireLabel) -> (DocumentLabel, &'static str) {
    match label {
        WireLabel::Plan => (DocumentLabel::Plan, "plan.html"),
        WireLabel::Artifact => (DocumentLabel::Artifact, "artifact.html"),
        WireLabel::Diagram => (DocumentLabel::Diagram, "diagram.mmd"),
    }
}

/// The task's documents by label, in the order the task shows them, in its own folder.
fn documents_of(folder: &Path, task: &Task) -> Vec<DocumentFile> {
    if task.kind != TaskKind::Task {
        return vec![];
    }
    [WireLabel::Plan, WireLabel::Artifact, WireLabel::Diagram]
        .into_iter()
        .filter(|l| task.labels.contains(l))
        .map(|l| {
            let (label, file) = document_file(l);
            (label, format!("{}/{file}", folder.display()))
        })
        .collect()
}

/// Trimmed, or None when blank.
fn set(s: Option<&str>) -> Option<String> {
    s.map(js::trim).filter(|t| !t.is_empty()).map(str::to_owned)
}

/// The thread of the stack a task is in, made if it has none yet (`StackThreads.thread`); None when it can't be.
pub type StackThreadMaker = Arc<dyn Fn(&str) -> Option<Task> + Send + Sync>;

pub struct Prompts {
    db: Arc<Db>,
    /// The data folder (a task's documents are `documents/<task>` in it).
    data_root: PathBuf,
    home: PathBuf,
    /// Where a task's pull request goes (`GithubRemote`) and the base a stacked task is told of (`taskBase`).
    base: Option<Arc<TaskBase>>,
    /// R7.2: the project's agent tools, which may leave out the board's own servers (`agentTools.preview`).
    tools: std::sync::OnceLock<Arc<crate::agent_tools::AgentTools>>,
    /// R7.4: the board's areas, whose workflows' reader (`WorkflowFacts`) gives a column's start text and whether an
    /// `open_pr` step opens the task's pull request.
    areas: std::sync::OnceLock<Arc<huntaway_board::Areas>>,
    /// HE-105: makes a stack's own thread (the flow area's `StackThreads`), which its levels are told of.
    stack_threads: std::sync::OnceLock<StackThreadMaker>,
}

impl Prompts {
    pub fn new(
        db: Arc<Db>,
        data_root: impl Into<PathBuf>,
        home: impl Into<PathBuf>,
        base: Option<Arc<TaskBase>>,
    ) -> Prompts {
        Prompts {
            db,
            data_root: data_root.into(),
            home: home.into(),
            base,
            tools: std::sync::OnceLock::new(),
            areas: std::sync::OnceLock::new(),
            stack_threads: std::sync::OnceLock::new(),
        }
    }

    /// Gives the prompts the agent tools (once): what a run gets of the board's servers follows its project's.
    pub fn set_agent_tools(&self, tools: Arc<crate::agent_tools::AgentTools>) {
        let _ = self.tools.set(tools);
    }

    /// Gives the prompts the board's areas (once): a project's workflows are read through their `WorkflowFacts`.
    pub fn set_areas(&self, areas: Arc<huntaway_board::Areas>) {
        let _ = self.areas.set(areas);
    }

    /// Gives the prompts what makes a stack's own thread (once): without it a level whose stack has none yet isn't told
    /// of one.
    pub fn set_stack_threads(&self, thread: StackThreadMaker) {
        let _ = self.stack_threads.set(thread);
    }

    /// The workflows area's reader, once it's registered (`WorkflowFacts`): None reads as no workflow.
    fn workflow_facts(
        &self,
    ) -> Option<Arc<dyn huntaway_board::workflow_facts::WorkflowFactsReader>> {
        self.areas.get().and_then(|a| a.workflow_facts())
    }

    fn documents_folder(&self, task: &str) -> PathBuf {
        self.data_root.join("documents").join(task)
    }

    fn expand(&self, path: &str) -> String {
        if path == "~" {
            self.home.display().to_string()
        } else if let Some(rest) = path.strip_prefix("~/") {
            format!("{}/{rest}", self.home.display())
        } else {
            path.to_owned()
        }
    }

    fn load(c: &Connection, id: &str) -> Result<Task> {
        tasks::get(c, id)?.ok_or_else(|| PromptError::TaskNotFound(id.to_owned()))
    }

    /// The projects and tasks the keys in `text` may name, for `mentions_note`.
    fn mention_board(c: &Connection, text: &str) -> Result<MentionBoard> {
        let keys = mention_keys(text);
        if keys.is_empty() {
            return Ok(MentionBoard {
                profiles: vec![],
                projects: vec![],
                tasks: vec![],
            });
        }
        let all = profile::list(c)?;
        let mut projects = vec![];
        for p in &all {
            projects.extend(project::list(c, &p.id)?);
        }
        let mut found: Vec<MentionTask> = vec![];
        for key in &keys {
            let Some(n) = key.number else { continue };
            for p in projects.iter().filter(|x| x.key == key.key) {
                if let Some(t) = task_rows::numbered(c, &p.id, n)? {
                    found.push(recast(&t)?);
                }
            }
            if key.key != "S" {
                continue;
            }
            for p in &all {
                if let Some(t) =
                    task_rows::numbered_projectless(c, &p.id, task_rows::Family::Scratch, n)?
                {
                    found.push(recast(&t)?);
                }
            }
        }
        Ok(MentionBoard {
            profiles: all.iter().map(recast).collect::<Result<_>>()?,
            projects: projects
                .iter()
                .map(recast::<_, MentionProject>)
                .collect::<Result<_>>()?,
            tasks: found,
        })
    }

    /// A pen's thread's pen as it is now, with its tasks (`penBrief`).
    fn pen_of(c: &Connection, task: &Task, of: Option<&str>) -> Result<String> {
        let pens = pen::of_profile(c, &task.profile_id)?;
        let Some(found) = pens
            .iter()
            .find(|p| Some(p.id.as_str()) == of || p.thread_id.as_deref() == Some(&task.id))
        else {
            return Ok(pen_brief(None));
        };
        let names: std::collections::HashMap<String, (String, String)> =
            project::list(c, &found.profile_id)?
                .into_iter()
                .map(|p| (p.id.clone(), (p.name, p.key)))
                .collect();
        let keys = project::keys(c)?;
        let tasks = task_rows::of_profile(c, &found.profile_id, false)?
            .into_iter()
            .filter(|t| t.pen_id.as_deref() == Some(&found.id))
            .map(|t| PenBriefTask {
                key: task_rows::key(
                    &t,
                    t.project_id
                        .as_ref()
                        .and_then(|p| keys.get(p))
                        .map(String::as_str),
                ),
                status: t.status.as_str().to_owned(),
                running: t.running,
                project: match &t.project_id {
                    Some(p) => names
                        .get(p)
                        .map(|(n, _)| n.clone())
                        .unwrap_or_else(|| "another project".into()),
                    None => "no project".into(),
                },
                title: t.title.clone(),
            })
            .collect();
        Ok(pen_brief(Some(&PenBrief {
            name: found.name.clone(),
            id: found.id.clone(),
            active: found.active,
            tasks,
        })))
    }

    /// A project's tasks of `task`'s profile, as the stacks read them.
    fn stack_rows(c: &Connection, task: &Task) -> Result<Vec<Task>> {
        let Some(project) = &task.project_id else {
            return Ok(vec![]);
        };
        Ok(tasks::project_tasks(c, project)?
            .into_iter()
            .filter(|t| t.kind == TaskKind::Task && t.profile_id == task.profile_id)
            .collect())
    }

    /// HE-105: a stack thread's stack as it is now (`stackBriefFor`), from the level it's under.
    fn stack_brief_for(c: &Connection, task: &Task) -> Result<String> {
        let parent = match &task.parent_id {
            Some(p) => tasks::get(c, p)?,
            None => None,
        };
        let rows = Self::stack_rows(c, task)?;
        Ok(stack::stack_brief_of(&rows, parent.as_ref()))
    }

    /// HE-105: where a level of a stack is in it, with the stack's thread, which is made for it if there's none yet (so
    /// its agent can hand it stack work; `stackLevelFor`). None for a task in no stack.
    fn stack_level_for(&self, task: &Task) -> Result<Option<StackLevel>> {
        if task.kind != TaskKind::Task || task.project_id.is_none() {
            return Ok(None);
        }
        let rows = self.db.read(|c| Self::stack_rows(c, task))?;
        let Some(st) = stack_of(&rows, task) else {
            return Ok(None);
        };
        let thread = match stack_thread_of(&rows, &st.levels) {
            Some(t) => Some(t.key.clone()),
            // Made in a transaction of its own, so not within the read above.
            None => self
                .stack_threads
                .get()
                .and_then(|make| make(&task.id))
                .map(|t| t.key),
        };
        Ok(thread.and_then(|key| stack::stack_level_of(&rows, task, &key)))
    }

    /// The facts every thread's prompts read.
    async fn context_of(&self, task: &Task, kind: &Kind, run: &RunTold) -> Result<PromptContext> {
        let facts = self.db.read(|c| -> Result<_> {
            let project = match &task.project_id {
                Some(p) => project::get(c, p)?,
                None => None,
            };
            let profile = profile::get(c, &task.profile_id)?
                .ok_or_else(|| PromptError::Failed(format!("no profile {}", task.profile_id)))?;
            let parent = match (&task.kind, &task.parent_id) {
                (TaskKind::Review, Some(p)) => tasks::get(c, p)?,
                _ => None,
            };
            let target = match &task.merges_into {
                Some(m) => tasks::get(c, m)?,
                None => None,
            };
            let group = match (&task.kind, &project, &task.group_name) {
                (TaskKind::Task, None, Some(g)) => project::list(c, &task.profile_id)?
                    .into_iter()
                    .filter(|p| p.group_name.as_deref() == Some(g) && p.archived_at.is_none())
                    .collect(),
                _ => vec![],
            };
            let profiles = profile::list(c)?;
            let a2ui = settings::host_settings(c)?
                .experiments
                .iter()
                .any(|e| e == "a2ui");
            let pen = match kind {
                Kind::Pen { pen } => Self::pen_of(c, task, pen.as_deref())?,
                _ => String::new(),
            };
            let stack_brief = match kind {
                Kind::Stack { .. } => Self::stack_brief_for(c, task)?,
                _ => String::new(),
            };
            // HE-134: a learning thread on Claude Code has its subject's builder (the launch gives it the subagent).
            let builder = match kind {
                Kind::Learning { .. } if !run.codex => {
                    huntaway_store::rows::learning::build_model_of_thread(c, &task.id)?
                }
                _ => None,
            };
            // HE-138: and reads its subject's other projects.
            let reads = match kind {
                Kind::Learning { .. } => {
                    huntaway_store::rows::learning::projects_of_thread(c, &task.id)?
                }
                _ => vec![],
            };
            Ok((
                project,
                profile,
                parent,
                target,
                group,
                profiles,
                a2ui,
                (pen, stack_brief),
                builder,
                reads,
            ))
        })?;
        // What the project's agent tools leave of the board's own servers (6.4).
        let tools = self
            .tools
            .get()
            .map(|t| t.preview(task))
            .unwrap_or_default();
        let (project, profile, parent, target, group, profiles, a2ui, briefs, builder, reads) =
            facts;
        let (pen, stack_brief) = briefs;
        let github = match (&task.kind, &project, &task.branch, &self.base) {
            (TaskKind::Task, Some(p), Some(_), Some(base)) => {
                let base_branch = task
                    .base_branch
                    .clone()
                    .or_else(|| set(p.base_branch.as_deref()));
                base.github(&self.expand(&p.repo_path), base_branch.as_deref())
                    .await
                    .map(|g| Github {
                        remote: g.remote,
                        repo: g.repo,
                    })
            }
            _ => None,
        };
        let github_account = set(project.as_ref().and_then(|p| p.github_account.as_deref()))
            .or_else(|| set(profile.github_account.as_deref()));
        Ok(PromptContext {
            task: recast::<_, PromptTask>(task)?,
            project: project
                .as_ref()
                .map(recast::<_, PromptProject>)
                .transpose()?,
            parent: parent.map(|p| PromptParent {
                number: p.number,
                title: p.title.clone(),
                worktree_path: p.worktree_path.clone(),
                branch: p.branch.clone(),
                worktree_ready: p.worktree_state
                    == huntaway_protocol::contracts::WorktreeState::Ready,
            }),
            group: group
                .iter()
                .map(recast::<_, PromptGroupProject>)
                .collect::<Result<_>>()?,
            docs: documents_of(&self.documents_folder(&task.id), task),
            target: target.filter(|t| t.status != Status::Done).map(|t| Target {
                number: t.number,
                title: t.title.clone(),
                branch: t.branch.clone(),
            }),
            codex: run.codex,
            acp: Some(run.acp),
            plan: run.permission_mode == Some(PermissionMode::Plan),
            profile: recast::<_, PromptProfile>(&profile)?,
            profiles: profiles
                .iter()
                .map(recast::<_, PromptProfileAccess>)
                .collect::<Result<_>>()?,
            github_account,
            pen,
            stack_brief,
            // A code task's, which `system` gives.
            stack_level: None,
            builder,
            learning_projects: reads
                .into_iter()
                .map(|p| PromptGroupProject {
                    id: p.id,
                    name: p.name,
                    key: p.key,
                    repo_path: p.repo_path,
                })
                .collect(),
            set: None,
            github,
            // The board serves gh (4.4), and docs when the docs plugin runs (HE-42), unless the project's own tools
            // turn them off or have a server of the name (6.4).
            gh_tools: uses_server(&tools, GH_SERVER, true),
            // 6.6: an `open_pr` step follows In progress's done, so the agent isn't told to push and open one itself.
            board_pr: self
                .workflow_facts()
                .is_some_and(|f| f.board_opens_pr(task)),
            workflow_start: None,
            docs_tools: uses_server(&tools, DOCS_SERVER, run.docs_server),
            desktop_host: run.desktop_host.clone(),
            spaces_host: run.spaces_host.clone(),
            browser_tools: run.browser_tools,
            a2ui,
            tmp: run.tmp.clone(),
            memory: run.memory.clone().unwrap_or_default(),
        })
    }

    /// 4.8: the task as its agent is told of it (`asTold`): one stacked on (or merging into) a task that's merged by
    /// now goes where that one went, and isn't stacked any more.
    fn as_told(&self, task: Task) -> Result<Task> {
        let stacked = task
            .start_from
            .as_ref()
            .is_some_and(|s| matches!(s, huntaway_protocol::contracts::StartFrom::Task { .. }));
        let Some(base) = &self.base else {
            return Ok(task);
        };
        if (!stacked && task.merges_into.is_none()) || task.branch.is_none() {
            return Ok(task);
        }
        let (row, project, below) = self.db.read(|c| -> Result<_> {
            let row = task_rows::get(c, &task.id)?;
            let project = match &task.project_id {
                Some(p) => project::get(c, p)?,
                None => None,
            };
            let below = match &task.start_from {
                Some(huntaway_protocol::contracts::StartFrom::Task { task_id }) => {
                    tasks::get(c, task_id)?
                }
                _ => None,
            };
            Ok((row, project, below))
        })?;
        let Some(row) = row else {
            return Ok(task);
        };
        let told = base.task_base(&row, project.as_ref());
        let merged = below.is_some_and(|b| {
            huntaway_board::tasks::dependencies::is_merged(b.status, b.resolution)
        });
        if told != task.base_branch || merged {
            let mut t = task;
            t.base_branch = told;
            t.start_from = None;
            return Ok(t);
        }
        Ok(task)
    }

    /// What a run of `task` is told on top of its agent's own system prompt.
    pub async fn system(&self, id: &str, run: &RunTold) -> Result<String> {
        let now = self.db.read(|c| Self::load(c, id))?;
        let task = self.as_told(now.clone())?;
        let kind = thread_kind_of(&ThreadKindFields::from(&task));
        let mut context = self.context_of(&task, &kind, run).await?;
        if matches!(kind, Kind::Code { .. }) {
            context.set = self.set_for(&now, run)?;
            // From the task as it is: one told it's no longer stacked (its level below merged) is still in the stack.
            context.stack_level = self.stack_level_for(&now)?;
        }
        Ok(system_prompt(prompt_kind(&kind), &context))
    }

    /// HE-118: the set across repositories a task is in, as its run is told of it (`setFor`); None for a task in none.
    fn set_for(&self, task: &Task, run: &RunTold) -> Result<Option<SetBrief>> {
        use huntaway_board::tasks::columns::{lead_id, set_branch};
        let lead = lead_id(task);
        if task.kind != TaskKind::Task || (set_branch(task).is_none() && lead.is_none()) {
            return Ok(None);
        }
        let of = lead.unwrap_or(&task.id).to_owned();
        self.db.read(|c| -> Result<Option<SetBrief>> {
            let rows = tasks::in_set(c, &of)?;
            if rows.len() < 2 {
                return Ok(None);
            }
            let mut members = vec![];
            for t in &rows {
                let p = match &t.project_id {
                    Some(p) => project::get(c, p)?,
                    None => None,
                };
                let own_branch = set_branch(t).filter(|b| !b.is_empty()).map(str::to_owned);
                members.push(SetMember {
                    key: t.key.clone(),
                    title: t.title.clone(),
                    project: p.as_ref().map_or("no project".into(), |p| p.name.clone()),
                    repository: p.as_ref().map_or("none".into(), |p| p.repo_path.clone()),
                    worktree: (t.worktree_state
                        == huntaway_protocol::contracts::WorktreeState::Ready)
                        .then(|| t.worktree_path.clone())
                        .flatten(),
                    branch: t.branch.clone().or(own_branch),
                    base: t
                        .base_branch
                        .clone()
                        .or_else(|| set(p.as_ref().and_then(|p| p.base_branch.as_deref()))),
                    status: t.status.as_str().to_owned(),
                    closed: t.status == Status::Done
                        && !huntaway_board::tasks::dependencies::is_merged(t.status, t.resolution),
                    lead: lead_id(t).is_none(),
                    is_self: t.id == task.id,
                    granted: run.granted.contains(&t.id),
                });
            }
            Ok(Some(SetBrief {
                members,
                no_dirs: run.acp,
            }))
        })
    }

    /// What the agent of a new thread in `project` would be told (`preview`, `projects.systemPrompt`): a task numbered as
    /// the project's next, titled "Task title", with `options` and the project's settings as they are now. Its worktree,
    /// if it has one, is where setup would put it, on a branch from the project's base branch, else `current_branch`
    /// (the one checked out in its repository); its agent is what a new task in the project runs on, and its permission
    /// mode the one given, else the project's, else the host's, else Ask.
    pub async fn preview(
        &self,
        project: &huntaway_protocol::domain::Project,
        options: &huntaway_protocol::contracts::SystemPromptOptions,
        current_branch: Option<String>,
    ) -> Result<huntaway_protocol::contracts::SystemPromptPreview> {
        use huntaway_protocol::contracts::{Agent, SystemPromptOptionsType, SystemPromptPreview};
        use huntaway_store::rows::{agent_config, json as row_json};
        let scratch = options.r#type == Some(SystemPromptOptionsType::Scratch);
        let (profile_configs, configs, number, host_mode) = self.db.read(|c| -> Result<_> {
            let profile = profile::get(c, &project.profile_id)?
                .ok_or_else(|| PromptError::Failed(format!("no profile {}", project.profile_id)))?;
            let configs = agent_config::list(c)?;
            let number: i64 = c.query_row(
                "SELECT next_number FROM projects WHERE id = ?1",
                [&project.id],
                |r| r.get(0),
            )?;
            let host_mode: Option<PermissionMode> = settings::host_settings(c)?
                .default_permission_mode
                .and_then(|m| recast(&m).ok());
            Ok((
                profile.claude_config_ids.clone(),
                configs,
                number,
                host_mode,
            ))
        })?;
        let use_worktree =
            !scratch && options.worktree.unwrap_or(project.use_worktrees) && project.is_git;
        let name = format!("{number}-task-title");
        let base_branch = if use_worktree {
            set(project.base_branch.as_deref()).or(current_branch)
        } else {
            None
        };
        let mut row =
            task_rows::TaskRow::new("<task id>", project.profile_id.clone(), "Task title", "");
        row.project_id = Some(project.id.clone());
        row.number = number;
        row.task_type = scratch.then_some(row_json::TaskType::Scratch);
        row.labels = [WireLabel::Plan, WireLabel::Artifact, WireLabel::Diagram]
            .into_iter()
            .filter(|l| options.labels.as_ref().is_some_and(|ls| ls.contains(l)))
            .map(|l| match l {
                WireLabel::Plan => row_json::DocumentLabel::Plan,
                WireLabel::Artifact => row_json::DocumentLabel::Artifact,
                WireLabel::Diagram => row_json::DocumentLabel::Diagram,
            })
            .collect();
        row.use_worktree = use_worktree;
        row.worktree_path = use_worktree.then(|| format!("{}/{name}", project.worktrees_root));
        row.branch = use_worktree.then(|| format!("ia/{}-{name}", project.key.to_lowercase()));
        row.base_branch = base_branch;
        let task = self
            .db
            .read(|c| huntaway_board::wire::one_task(c, row))
            .map_err(PromptError::from)?;
        // What a new task in the project runs on: its own configs, else its profile's; the first one known.
        let own = project
            .claude_config_ids
            .clone()
            .filter(|ids| !ids.is_empty())
            .unwrap_or(profile_configs);
        let runtime = options.runtime.unwrap_or_else(|| {
            own.iter()
                .find_map(|id| configs.iter().find(|c| &c.id == id))
                .and_then(|c| recast::<_, Agent>(&c.agent).ok())
                .unwrap_or(Agent::Claude)
        });
        let permission_mode = options
            .permission_mode
            .or(project.permission_mode)
            .or(host_mode)
            .unwrap_or(PermissionMode::Default);
        let kind = thread_kind_of(&ThreadKindFields::from(&task));
        let run = RunTold {
            codex: runtime != Agent::Claude,
            acp: runtime == Agent::Acp,
            permission_mode: Some(permission_mode),
            ..RunTold::default()
        };
        let context = self.context_of(&task, &kind, &run).await?;
        Ok(SystemPromptPreview {
            text: system_prompt(prompt_kind(&kind), &context),
            runtime,
            permission_mode,
        })
    }

    /// What a prompt run (not a `/compact`) of `task` is sent for `text`: a task's first prompt when its agent has no
    /// session yet, `/plan` rewritten, and the note on what the keys in it name.
    pub fn start(&self, id: &str, text: &str, lost: Vec<LostWork>) -> Result<String> {
        // 6.6: the project's workflow's In progress text, in place of its start prompt (read on a connection of its
        // own, before this one).
        let workflow_start = match self.workflow_facts() {
            Some(f) => f.start_instructions(&self.db.read(|c| Self::load(c, id))?),
            None => None,
        };
        self.db.read(|c| {
            let task = Self::load(c, id)?;
            let kind = thread_kind_of(&ThreadKindFields::from(&task));
            let project = match &task.project_id {
                Some(p) => project::get(c, p)?,
                None => None,
            };
            let ctx = PromptContext {
                workflow_start,
                ..self.start_context(&task, project.as_ref())?
            };
            let board = if task.kind == TaskKind::Task {
                Self::mention_board(c, &mentions_scanned(&ctx, text))?
            } else {
                MentionBoard {
                    profiles: vec![],
                    projects: vec![],
                    tasks: vec![],
                }
            };
            let who = MentionFor {
                id: task.id.clone(),
                profile_id: task.profile_id.clone(),
            };
            Ok(run_prompt(
                prompt_kind(&kind),
                &ctx,
                &FirstPromptFacts {
                    text: text.to_owned(),
                    lost,
                    mentions: Box::new(move |scanned: &str| mentions_note(&who, scanned, &board)),
                },
            ))
        })
    }

    /// The context `start` reads: the task, its project and documents, the rest as with their features off.
    fn start_context(
        &self,
        task: &Task,
        project: Option<&project::ProjectRow>,
    ) -> Result<PromptContext> {
        Ok(PromptContext {
            task: recast(task)?,
            project: project.map(recast).transpose()?,
            parent: None,
            group: vec![],
            docs: documents_of(&self.documents_folder(&task.id), task),
            target: None,
            codex: false,
            acp: None,
            plan: false,
            profile: PromptProfile {
                id: task.profile_id.clone(),
                name: String::new(),
            },
            profiles: vec![],
            github_account: None,
            pen: String::new(),
            stack_brief: String::new(),
            stack_level: None,
            builder: None,
            learning_projects: vec![],
            set: None,
            github: None,
            gh_tools: false,
            board_pr: false,
            workflow_start: None,
            docs_tools: false,
            desktop_host: None,
            spaces_host: None,
            browser_tools: false,
            a2ui: false,
            tmp: None,
            memory: String::new(),
        })
    }

    /// What a message steered into `task`'s running agent is sent as: a `/plan` says how to write the plan, and the note
    /// on what the keys in it name follows.
    pub fn steer(&self, id: &str, text: &str) -> Result<String> {
        self.db.read(|c| {
            let task = Self::load(c, id)?;
            let docs = documents_of(&self.documents_folder(&task.id), &task);
            let plan_file = docs.iter().find(|(l, _)| *l == DocumentLabel::Plan);
            let plan = if task.kind == TaskKind::Task {
                plan_rest(text)
            } else {
                None
            };
            let sent = match (&plan, plan_file) {
                (Some(rest), Some((_, file))) => plan_command(file, rest, false),
                _ => text.to_owned(),
            };
            if task.kind != TaskKind::Task {
                return Ok(sent);
            }
            let who = MentionFor {
                id: task.id.clone(),
                profile_id: task.profile_id.clone(),
            };
            let note = mentions_note(&who, text, &Self::mention_board(c, text)?);
            Ok(if note.is_empty() {
                sent
            } else {
                js::trim_end(&sent).to_owned() + &note
            })
        })
    }
}

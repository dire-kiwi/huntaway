//! What a run's launch is made of (apps/server/src/runs/LaunchFacts.ts; inventory 01, section 2 "Prepare"): the facts
//! gathered from the areas for `claude_launch`, which is pure. The worktree is set up first (`Worktrees::setup`), and a
//! checkpoint of it taken before the agent changes it (`Checkpoints::before_run`).
//!
//! Claude runs only: a thread whose config is Codex's or an ACP agent's is refused (R6.1, R6.2). Not ported with it,
//! each left as the TypeScript is with the area off: the assistant's workspace, memory and routines' reports
//! (`AssistantLaunch`, 6.7: the assistant works in its profile's scratch folder), a set's lead's followers' worktrees
//! (HE-118: none are set up or granted), a learning subject's builder (HE-134), telemetry's environment (6.9), the
//! project's agent tools (`AgentTools.forRun`, R7.2: none), restacks and relocations settling first (R5.5, 6.11), and
//! the approval rules (R4.5: [`LaunchRules`], none by default, which is what every thread but the assistant has).

use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use huntaway_agents::claude::access::RunTools;
use huntaway_agents::claude::launch::{
    BoardMcp, ClaudeLaunchInput, LaunchSpec, LaunchTask, claude_launch, recorded_effort,
};
use huntaway_agents::prompts::{Prompts, RunTold};
use huntaway_git::Worktrees;
use huntaway_git::checkpoints::{Checkpoints, StartedRun};
use huntaway_git::worktrees::WorktreeError;
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{PermissionMode, Task, TaskKind, TaskType, WorktreeState};
use huntaway_shared::approval_rules::Rules;
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::json::Rewind;
use huntaway_store::rows::{profile, project, run as run_rows, settings, task as task_rows};
use huntaway_threads::threads::Threads;

use crate::dir::RunDir;
use crate::hooks::Background;
use crate::requests::AgentRequests;
use crate::{Run, RunColumns, RunKind};

/// Why a launch was given up before its agent started: its text is what the run's end says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchFailed(pub String);

impl std::fmt::Display for LaunchFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LaunchFailed {}

fn failed(e: impl std::fmt::Display) -> LaunchFailed {
    LaunchFailed(e.to_string())
}

/// A run's approval rules (`ApprovalRules.forTask`, R4.5).
pub trait LaunchRules: Send + Sync + 'static {
    fn for_task(&self, _task: &Task) -> Option<Rules> {
        None
    }
}

/// No rules (until R4.5).
pub struct NoRules;

impl LaunchRules for NoRules {}

/// 6.7: where a run of the assistant (or a routine thread) works, and what it's told of its memory
/// (`AssistantLaunch.WorkspaceRun`).
pub struct WorkspaceRun {
    pub cwd: String,
    /// Last in its instructions.
    pub memory: String,
    /// Before its message: what changed since its conversation was last told ("" for nothing).
    pub update: String,
    /// Once its agent has started: its conversation was told its memory.
    pub told: Option<Box<dyn FnOnce() + Send>>,
}

/// 6.7: the routines' reports a prompt run of the assistant starts with, and what marks them read once its agent has
/// started (`AssistantLaunch.ReportsRun`).
pub struct ReportsRun {
    pub preface: String,
    pub started: Box<dyn FnOnce() + Send>,
}

/// 6.7: what the assistant area offers a launch (`AssistantLaunch`). The assistant area sits below the runs in the
/// dependency order of 06-server.md but its crate is above this one, so it registers here when the composition root
/// builds it (`LaunchFacts::register_assistant`). Until it does, a launch is as any thread's.
pub trait AssistantLauncher: Send + Sync + 'static {
    /// For the assistant or one of its routine threads: its workspace and memory (for a run: whether it's a
    /// compaction, and its message). None for other threads; `Err` (why) when its workspace isn't its own.
    fn workspace<'a>(
        &'a self,
        task: &'a Task,
        compact: bool,
        message: Option<&'a str>,
    ) -> crate::output::BoxFuture<'a, Result<Option<WorkspaceRun>, String>>;
    /// For the assistant's prompt run (not a compaction): the routines' reports it hasn't read, if any.
    fn reports(&self, task: &Task) -> Option<ReportsRun>;
}

/// What a launch is prepared with.
pub struct Prepared {
    pub spec: LaunchSpec,
    /// The run may write its task's documents folder (it started with labels).
    pub writes_documents: bool,
    /// The conversation rollback a rewind asked for that the run makes (`Checkpoints::rewound` once its agent starts).
    pub rewind: Option<Rewind>,
    /// 6.7: what's done once its agent has started (its conversation was told its memory, and has read its routines'
    /// reports).
    pub started: Vec<Box<dyn FnOnce() + Send>>,
}

/// What a launch takes from the server's configuration and identity.
#[derive(Clone)]
pub struct LaunchConfig {
    pub claude_bin: String,
    /// The launcher the hooks run (`HUNTAWAY_EXE`).
    pub exe: Option<String>,
    pub home: PathBuf,
    pub data_root: PathBuf,
    /// The system's temp folder, and the tasks' temp folders' root when it isn't the usual one in it.
    pub tmp_dir: PathBuf,
    pub task_tmp_root: Option<PathBuf>,
    /// The port this server listens on, once it does (the run's MCP URL).
    pub port: Arc<AtomicU16>,
    /// The board token, which each run's MCP secret is made from.
    pub token: String,
    pub host_name: String,
}

/// FNV-1a (64-bit): the same across builds, so a new build finds the folders an older one made (`fnv1a`).
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The tasks' temp folders' root for data folder `data` in temp folder `temp` (`rootIn`).
pub fn tmp_root_in(temp: &str, data: &str) -> String {
    let h = fnv1a(data.as_bytes()) & 0xffff_ffff;
    format!("{}/ha-{h:08x}", if temp == "/" { "" } else { temp })
}

/// The name of task `id`'s temp folder: the first 12 letters and digits of its id (`folder`).
pub fn tmp_folder(id: &str) -> String {
    id.chars()
        .filter(char::is_ascii_alphanumeric)
        .take(12)
        .collect()
}

/// A stored permission mode as the wire's.
fn wire_mode(m: huntaway_store::rows::json::PermissionMode) -> Option<PermissionMode> {
    serde_json::to_value(m)
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
}

/// Trimmed, or None when blank.
fn non_blank(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
}

/// The thread types that pick their config from their profile (`threadConfigKey`): the assistant's and the pens'.
fn thread_config_key(task: &Task) -> Option<bool> {
    if task.kind != TaskKind::Task || task.project_id.is_some() {
        return None;
    }
    match task.task_type {
        Some(TaskType::Assistant | TaskType::Routine) => Some(true),
        Some(TaskType::Pens | TaskType::Pen) => Some(false),
        _ => None,
    }
}

pub struct LaunchFacts {
    db: Arc<Db>,
    dir: Arc<RunDir>,
    threads: Arc<Threads>,
    prompts: Arc<Prompts>,
    requests: Arc<AgentRequests>,
    background: Arc<dyn Background>,
    worktrees: Option<Arc<Worktrees>>,
    checkpoints: Option<Arc<Checkpoints>>,
    rules: Arc<dyn LaunchRules>,
    config: LaunchConfig,
    assistant: std::sync::RwLock<Option<Arc<dyn AssistantLauncher>>>,
}

impl LaunchFacts {
    /// 6.7: the assistant area's, from now on.
    pub fn register_assistant(&self, launcher: Arc<dyn AssistantLauncher>) {
        *self.assistant.write().unwrap_or_else(|e| e.into_inner()) = Some(launcher);
    }

    fn assistant(&self) -> Option<Arc<dyn AssistantLauncher>> {
        self.assistant
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 6.7: the assistant's (or a routine thread's) workspace, for its terminal: None for any other thread, or one
    /// whose workspace isn't its own.
    pub async fn workspace_of(&self, task: &Task) -> Option<String> {
        let l = self.assistant()?;
        l.workspace(task, false, None)
            .await
            .ok()
            .flatten()
            .map(|w| w.cwd)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: Arc<Db>,
        dir: Arc<RunDir>,
        threads: Arc<Threads>,
        prompts: Arc<Prompts>,
        requests: Arc<AgentRequests>,
        background: Arc<dyn Background>,
        worktrees: Option<Arc<Worktrees>>,
        checkpoints: Option<Arc<Checkpoints>>,
        rules: Arc<dyn LaunchRules>,
        config: LaunchConfig,
    ) -> LaunchFacts {
        LaunchFacts {
            db,
            dir,
            threads,
            prompts,
            requests,
            background,
            worktrees,
            checkpoints,
            rules,
            config,
            assistant: std::sync::RwLock::new(None),
        }
    }

    pub fn checkpoints(&self) -> Option<&Arc<Checkpoints>> {
        self.checkpoints.as_ref()
    }

    fn expand(&self, path: &str) -> String {
        if path == "~" {
            self.config.home.display().to_string()
        } else if let Some(rest) = path.strip_prefix("~/") {
            format!("{}/{rest}", self.config.home.display())
        } else {
            path.to_owned()
        }
    }

    fn load(&self, id: &str) -> Result<Task, LaunchFailed> {
        self.db
            .read(|c| huntaway_board::tasks::repo::get(c, id))
            .map_err(|e| failed(format!("{e:?}")))?
            .ok_or_else(|| LaunchFailed(format!("TaskNotFound: {id}")))
    }

    fn row(&self, id: &str) -> Result<task_rows::TaskRow, LaunchFailed> {
        self.db
            .read(|c| task_rows::get(c, id))
            .map_err(failed)?
            .ok_or_else(|| LaunchFailed(format!("TaskNotFound: {id}")))
    }

    /// A task's documents folder.
    pub fn documents_of(&self, task: &str) -> PathBuf {
        self.config.data_root.join("documents").join(task)
    }

    /// The config a thread runs on (`task_claude_config`): its own, else (with no conversation yet) its first.
    pub fn config(&self, task: &Task) -> Option<AgentConfigRow> {
        self.db
            .read(|c| -> huntaway_store::Result<Option<AgentConfigRow>> {
                if let Some(own) = &task.claude_config_id {
                    if let Some(row) = agent_config::get(c, own)? {
                        return Ok(Some(row));
                    }
                } else if task.session_id.is_some() {
                    return Ok(None);
                }
                let project = match &task.project_id {
                    Some(p) => huntaway_board::tasks::repo::project(c, p).ok().flatten(),
                    None => None,
                };
                let ids =
                    huntaway_board::tasks::repo::configs(c, &task.profile_id, project.as_ref())
                        .unwrap_or_default();
                match ids.first() {
                    Some(id) => agent_config::get(c, id),
                    None => Ok(None),
                }
            })
            .ok()
            .flatten()
    }

    /// The config a new conversation of the assistant's or the pens' threads starts with (`thread_config`): the one
    /// its profile picks, if still one of its configs, else its first; None for other threads (they keep theirs).
    pub fn thread_config(&self, task: &Task) -> Option<Option<String>> {
        let assistant = thread_config_key(task)?;
        Some(
            self.db
                .read(|c| -> huntaway_store::Result<Option<String>> {
                    let available = huntaway_board::tasks::repo::configs(c, &task.profile_id, None)
                        .unwrap_or_default();
                    let profile = profile::get(c, &task.profile_id)?;
                    let picked = profile.and_then(|p| {
                        if assistant {
                            p.assistant_config_id
                        } else {
                            p.threads_config_id
                        }
                    });
                    Ok(available
                        .iter()
                        .find(|id| Some(*id) == picked.as_ref())
                        .or(available.first())
                        .cloned())
                })
                .unwrap_or(None),
        )
    }

    /// The config folder for the thread (`task_config_dir`): a thread with a conversation goes on in the folder it
    /// started in, unless that folder is gone or not known; else its config's. None for the agent's default.
    fn config_dir_of(&self, task: &Task, cfg: Option<&AgentConfigRow>) -> Option<String> {
        let current = non_blank(cfg.map(|c| c.config_dir.as_str()));
        let session = task.session_id.as_deref()?;
        let was = self
            .db
            .read(|c| run_rows::session_start(c, &task.id, session))
            .ok()
            .flatten()
            .and_then(|s| s.config_dir)
            .map(|d| d.trim().to_owned());
        let Some(was) = was else {
            return current;
        };
        if was == current.clone().unwrap_or_default() {
            return current;
        }
        if was.is_empty() {
            return None;
        }
        if Path::new(&self.expand(&was)).exists() {
            Some(was)
        } else {
            current
        }
    }

    /// The proxy a config sends its agents through (its own `api_url`): its URL and key.
    fn api_env(cfg: Option<&AgentConfigRow>) -> Vec<(String, String)> {
        let Some(cfg) = cfg else { return vec![] };
        if cfg.agent != huntaway_store::rows::json::Agent::Claude {
            return vec![];
        }
        let Some(url) = non_blank(cfg.api_url.as_deref()) else {
            return vec![];
        };
        // ANTHROPIC_API_KEY is emptied: Claude Code would send it to the proxy instead of the proxy's key.
        vec![
            (
                "ANTHROPIC_BASE_URL".into(),
                url.trim_end_matches('/').to_owned(),
            ),
            (
                "ANTHROPIC_AUTH_TOKEN".into(),
                cfg.api_key.clone().unwrap_or_default(),
            ),
            ("ANTHROPIC_API_KEY".into(), String::new()),
        ]
    }

    fn mkdir(path: &Path) {
        let _ = std::fs::create_dir_all(path);
    }

    /// Where the thread's agent works (`work_dir`): a task's own `work_dir`; a scratch task's, a pen's or a learning
    /// thread's own folder; a review thread's task's worktree; its worktree; its project's repository; or its
    /// profile's scratch folder.
    fn cwd_of(&self, task: &Task, repo: Option<&str>) -> String {
        if task.kind == TaskKind::Task
            && let Some(own) = task.work_dir.as_deref().filter(|w| !w.is_empty())
        {
            let own = if own.starts_with('/') || own.starts_with('~') {
                self.expand(own)
            } else {
                format!("{}/{own}", self.config.data_root.display())
            };
            Self::mkdir(Path::new(&own));
            return own;
        }
        if task.kind == TaskKind::Task
            && matches!(
                task.task_type,
                Some(TaskType::Pen | TaskType::Scratch | TaskType::Learning)
            )
        {
            let own = self.documents_of(&task.id);
            Self::mkdir(&own);
            return own.display().to_string();
        }
        if task.kind == TaskKind::Review
            && let Some(parent) = &task.parent_id
            && let Ok(p) = self.load(parent)
            && p.worktree_state == WorktreeState::Ready
            && let Some(w) = p.worktree_path
        {
            return w;
        }
        if let Some(w) = &task.worktree_path {
            return w.clone();
        }
        if let Some(r) = repo {
            return r.to_owned();
        }
        let scratch = huntaway_store::datadir::DataDir::at(&self.config.data_root)
            .profile_dir(&task.profile_id)
            .join("scratch");
        Self::mkdir(&scratch);
        scratch.display().to_string()
    }

    /// The task's own temp folder (`TaskTmp.ensure`): `<temp>/ha-<data folder's hash>/<start of its id>`, readable
    /// only by this user; None, with a warning, if it can't be made.
    pub fn task_tmp(&self, task: &Task) -> Option<String> {
        let owner = match (&task.kind, &task.parent_id) {
            (TaskKind::Review, Some(p)) => p.clone(),
            _ => task.id.clone(),
        };
        let root = match &self.config.task_tmp_root {
            Some(r) => r.display().to_string(),
            None => tmp_root_in(
                &self.config.tmp_dir.display().to_string(),
                &self.config.data_root.display().to_string(),
            ),
        };
        let dir = format!("{root}/{}", tmp_folder(&owner));
        let made = (|| -> Result<(), String> {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&root)
                .map_err(|e| e.to_string())?;
            let meta = std::fs::symlink_metadata(&root).map_err(|e| e.to_string())?;
            // SAFETY: geteuid has no preconditions.
            let me = unsafe { libc::geteuid() };
            if !meta.is_dir() || meta.uid() != me || meta.permissions().mode() & 0o022 != 0 {
                return Err(format!(
                    "{root} isn't a folder of this user's that only they can write to"
                ));
            }
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .map_err(|e| e.to_string())
        })();
        match made {
            Ok(()) => Some(dir),
            Err(reason) => {
                tracing::warn!(
                    module = "tasks",
                    "task {}: couldn't set up the task's temp folder {dir}: {reason}",
                    task.id
                );
                None
            }
        }
    }

    /// What the agent works in, made ready: its worktree set up, then a checkpoint of it before the agent changes it.
    /// The task as it is after.
    async fn prepare_work(
        &self,
        run: &Run,
        start: Task,
        in_project: bool,
    ) -> Result<Task, LaunchFailed> {
        let task = start;
        if in_project
            && task.kind == TaskKind::Review
            && let Some(parent) = &task.parent_id
        {
            if let Ok(p) = self.load(parent)
                && p.worktree_state != WorktreeState::Ready
                && p.use_worktree
            {
                return Err(LaunchFailed("the task's worktree isn't set up".into()));
            }
        } else if in_project
            && task.kind == TaskKind::Task
            && task.use_worktree
            && task.work_dir.is_none()
            && let Some(worktrees) = &self.worktrees
        {
            if task.worktree_state != WorktreeState::Ready {
                let _ = self.threads.notice(
                    &task.id,
                    huntaway_protocol::thread::NoticeLevel::Info,
                    "Setting up worktree…",
                    None,
                );
            }
            match worktrees.setup(&task.id, false).await {
                Ok(_) => {}
                Err(WorktreeError::AgentInWorktree) => {
                    return Err(failed(WorktreeError::AgentInWorktree));
                }
                Err(WorktreeError::Failed(f)) => return Err(LaunchFailed(f.reason)),
                Err(WorktreeError::TaskNotFound(t)) => {
                    return Err(LaunchFailed(format!("TaskNotFound: {}", t.id)));
                }
            }
        }
        // A checkpoint of the worktree before the agent changes it, after any rewind asked for meanwhile.
        if let Some(checkpoints) = &self.checkpoints {
            let row = self.row(&task.id)?;
            checkpoints
                .before_run(
                    &row,
                    &StartedRun {
                        id: run.id.clone(),
                        kind: run.kind.as_str().to_owned(),
                        created_at: run.created_at.clone(),
                    },
                )
                .await;
        }
        self.load(&task.id)
    }

    /// Everything a run is launched with, by its thread's config's agent: Claude's only on this host.
    pub async fn launch(&self, run: &Run, text: &str) -> Result<Prepared, LaunchFailed> {
        let task = self.load(&run.task_id)?;
        let cfg = self.config(&task);
        match cfg.as_ref().map(|c| c.agent) {
            None | Some(huntaway_store::rows::json::Agent::Claude) => self.claude(run, text).await,
            Some(other) => Err(LaunchFailed(format!(
                "{} runs aren't on the Rust host yet",
                match other {
                    huntaway_store::rows::json::Agent::Codex => "Codex",
                    _ => "ACP agents'",
                }
            ))),
        }
    }

    async fn claude(&self, run: &Run, text: &str) -> Result<Prepared, LaunchFailed> {
        let mut task = self.load(&run.task_id)?;
        let (project, profile, host) = self
            .db
            .read(|c| -> huntaway_store::Result<_> {
                let project = match &task.project_id {
                    Some(p) => project::get(c, p)?,
                    None => None,
                };
                Ok((
                    project,
                    profile::get(c, &task.profile_id)?,
                    settings::host_settings(c)?,
                ))
            })
            .map_err(failed)?;
        let cfg = self.config(&task);
        // A thread created while its profile had no configs takes the default it has now, and keeps it.
        if task.claude_config_id.is_none()
            && task.session_id.is_none()
            && let Some(cfg) = &cfg
        {
            let columns = huntaway_board::tasks::columns::TaskColumns {
                claude_config_id: Some(Some(cfg.id.clone())),
                ..Default::default()
            };
            self.db
                .tx(|tx| {
                    huntaway_board::tasks::repo::write(tx, &task.id, &columns, &run.created_at)
                })
                .map_err(|e| failed(format!("{e:?}")))?;
            task = self.load(&task.id)?;
        }
        let compact = run.kind == RunKind::Compact;
        task = self.prepare_work(run, task, project.is_some()).await?;
        // 6.7: the assistant and its routine threads work in its workspace, with its memory.
        let launcher = self.assistant();
        let workspace = match &launcher {
            Some(l) => l
                .workspace(&task, compact, Some(text))
                .await
                .map_err(LaunchFailed)?,
            None => None,
        };
        let cwd = match &workspace {
            Some(w) => w.cwd.clone(),
            None => self.cwd_of(&task, project.as_ref().map(|p| p.repo_path.as_str())),
        };
        let row = self.row(&task.id)?;
        let rewind = huntaway_git::checkpoints::conversation::pending_rewind(&row).cloned();
        // A labelled task's agent writes its documents in the task's own folder, wherever it works.
        let docs = (task.kind == TaskKind::Task && !task.labels.is_empty())
            .then(|| self.documents_of(&task.id));
        if let Some(d) = &docs {
            Self::mkdir(d);
        }
        // A group task plans across its group's projects, so it can read their repositories.
        let group: Vec<String> = match (&task.group_name, &project, task.kind, &profile) {
            (Some(g), None, TaskKind::Task, Some(p)) => self
                .db
                .read(|c| project::list(c, &p.id))
                .unwrap_or_default()
                .into_iter()
                .filter(|p| p.group_name.as_deref() == Some(g) && p.archived_at.is_none())
                .map(|p| p.repo_path)
                .collect(),
            _ => vec![],
        };
        let permission_mode = task
            .permission_mode
            .or(project
                .as_ref()
                .and_then(|p| p.permission_mode)
                .and_then(wire_mode))
            .or(host.default_permission_mode.and_then(wire_mode))
            .unwrap_or(PermissionMode::Default);
        let model = non_blank(task.model.as_deref())
            .or_else(|| non_blank(project.as_ref().and_then(|p| p.model.as_deref())))
            .or_else(|| non_blank(profile.as_ref().and_then(|p| p.default_model.as_deref())))
            .or_else(|| non_blank(host.default_model.as_deref()));
        let effort = non_blank(task.effort.map(|e| e.as_str()))
            .or_else(|| non_blank(host.default_effort.map(|e| e.as_str())));
        // 6.7: the assistant reads its routines' reports since its last turn with the next message.
        let reports = match (&launcher, compact) {
            (Some(l), false) => l.reports(&task),
            _ => None,
        };
        let prompt = if compact {
            text.to_owned()
        } else {
            // HE-25: what changed in its memory since its conversation was told, first (after a command).
            let preface = format!(
                "{}{}",
                workspace.as_ref().map_or("", |w| w.update.as_str()),
                reports.as_ref().map_or("", |r| r.preface.as_str())
            );
            huntaway_prompts::build::start::with_preface(
                &preface,
                &self
                    .prompts
                    .start(&task.id, text, self.background.take_lost(&task.id))
                    .map_err(failed)?,
            )
        };
        let tmp = self.task_tmp(&task);
        let served = self.requests.served().await;
        let system_prompt = self
            .prompts
            .system(
                &task.id,
                &RunTold {
                    codex: false,
                    acp: false,
                    permission_mode: Some(permission_mode),
                    tmp: tmp.clone(),
                    desktop_host: served.desktop.then(|| self.config.host_name.clone()),
                    spaces_host: served.spaces.then(|| self.config.host_name.clone()),
                    browser_tools: served.browser,
                    docs_server: served
                        .plugins
                        .iter()
                        .any(|p| p.name == huntaway_agents::claude::access::DOCS_SERVER),
                    memory: workspace.as_ref().map(|w| w.memory.clone()),
                    granted: vec![],
                },
            )
            .await
            .map_err(failed)?;
        let config_dir = self.config_dir_of(&task, cfg.as_ref());
        let output_style = launch_style(&task, project.as_ref(), profile.as_ref());
        let session_code_mode = match &task.session_id {
            Some(s) => self
                .db
                .read(|c| run_rows::session_start(c, &task.id, s))
                .ok()
                .flatten()
                .is_some_and(|s| s.code_mode),
            None => false,
        };
        let mut add_dirs = group;
        if let Some(d) = &docs
            && d.display().to_string() != cwd
        {
            add_dirs.push(d.display().to_string());
        }
        let port = self.config.port.load(Ordering::Relaxed);
        let input = ClaudeLaunchInput {
            run: run.id.clone(),
            run_dir: self.dir.path(&run.id).display().to_string(),
            kind: run.kind.as_str().to_owned(),
            task: LaunchTask {
                id: task.id.clone(),
                kind: match task.kind {
                    TaskKind::Task => "task",
                    TaskKind::Review => "review",
                }
                .into(),
                merging: task.merging,
                session_id: task.session_id.clone(),
                task_type: task
                    .task_type
                    .and_then(|t| serde_json::to_value(t).ok())
                    .and_then(|v| v.as_str().map(str::to_owned)),
            },
            cwd: cwd.clone(),
            program: self.config.claude_bin.clone(),
            exe: self.config.exe.clone(),
            home: self.config.home.display().to_string(),
            config_dir: config_dir.clone(),
            api_env: Self::api_env(cfg.as_ref()),
            telemetry_env: vec![],
            tmp,
            resume_at: rewind.as_ref().and_then(|r| r.resume_at.clone()),
            model: model.clone(),
            effort: effort.clone(),
            permission_mode,
            output_style,
            code_mode: Some(host.experiments.iter().any(|e| e == "code_mode")),
            session_code_mode: Some(task.session_id.is_some() && session_code_mode),
            builder: None,
            rules: self.rules.for_task(&task),
            tools: RunTools::default(),
            served,
            github_account: non_blank(project.as_ref().and_then(|p| p.github_account.as_deref()))
                .or_else(|| non_blank(profile.as_ref().and_then(|p| p.github_account.as_deref()))),
            add_dirs,
            attachment_dirs: vec![],
            prompt,
            prompt_id: huntaway_board::new_id(),
            system_prompt,
            mcp: BoardMcp {
                url: format!("http://127.0.0.1:{port}/api/mcp/{}/", run.id),
                secret: huntaway_store::datadir::identity::run_secret(&self.config.token, &run.id),
                manifest: self.requests.manifest(&row),
            },
        };
        let spec = claude_launch(&input);
        // Where its conversation is kept, if it starts one, and the effort it was given (review statistics).
        self.db
            .tx(|tx| {
                run_rows::update(
                    tx,
                    &run.id,
                    &RunColumns {
                        config_dir: Some(Some(config_dir.unwrap_or_default())),
                        effort: Some(Some(recorded_effort(effort.as_deref()))),
                        ..RunColumns::default()
                    },
                )
            })
            .map_err(failed)?;
        let mut started: Vec<Box<dyn FnOnce() + Send>> = vec![];
        if let Some(told) = workspace.and_then(|w| w.told) {
            started.push(told);
        }
        if let Some(r) = reports {
            started.push(r.started);
        }
        Ok(Prepared {
            spec,
            writes_documents: docs.is_some(),
            rewind,
            started,
        })
    }
}

/// HE-111: the style a task's runs are given (`launchStyle`): its own, else its project's, else its profile's; a
/// review thread takes only its own.
pub fn launch_style(
    task: &Task,
    project: Option<&project::ProjectRow>,
    profile: Option<&profile::ProfileRow>,
) -> Option<String> {
    let named = |s: Option<&str>| non_blank(s);
    if let Some(own) = named(task.output_style.clone().flatten().as_deref()) {
        return Some(own);
    }
    if task.kind == TaskKind::Review {
        return None;
    }
    named(project.and_then(|p| p.output_style.as_deref()))
        .or_else(|| named(profile.and_then(|p| p.default_output_style.as_deref())))
}

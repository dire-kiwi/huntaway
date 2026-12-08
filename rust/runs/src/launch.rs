//! What a run's launch is made of (apps/server/src/runs/LaunchFacts.ts; inventory 01, section 2 "Prepare"): the facts
//! gathered from the areas for `claude_launch`, which is pure. The worktree is set up first (`Worktrees::setup`), and a
//! checkpoint of it taken before the agent changes it (`Checkpoints::before_run`).
//!
//! By the thread's config's agent: Claude's, Codex's (R6.1: the model and effort Codex takes, the git directory and
//! package caches as writable roots, a reviewer's read-only sandbox, the session's dynamic tools, a rewind's turn) or an
//! ACP agent's (R6.2: the task's own model and effort, no compaction, no rewind of the conversation). The assistant's
//! workspace, memory and routines' reports are the assistant area's, through [`AssistantLauncher`] (R7.5).
//!
//! As the TypeScript's: a set's lead sets up its followers' worktrees with its own and is granted those still in To do
//! (HE-118: `set_up_followers`, `grant_set`; Claude's `--add-dir`s, Codex's writable roots with their repositories' git
//! directories; an ACP launch takes no other folders, so none); a stack's own thread reads and writes its open levels'
//! worktrees (HE-105, `stack_dirs`); every agent's launch waits for its project's relocation (6.11) and its task's
//! restack (4.8) to settle. What the composition root gives: the agent tools (`set_agent_tools`, R7.2), the relocation
//! (`set_relocation`), the task locks a grant takes (`set_locks`), and the approval rules (R4.5: [`LaunchRules`], none
//! by default, which is what every thread but the assistant has).

use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use huntaway_agents::acp::launch::{AcpLaunchInput, AcpTask, acp_launch};
use huntaway_agents::claude::launch::{
    BoardMcp, ClaudeLaunchInput, LaunchSpec, LaunchTask, claude_launch, recorded_effort,
};
use huntaway_agents::codex::launch::{CodexLaunchInput, CodexTask, codex_launch};
use huntaway_agents::codex::queries::CodexQueries;
use huntaway_agents::prompts::{Prompts, RunTold};
use huntaway_git::Worktrees;
use huntaway_git::checkpoints::{Checkpoints, StartedRun};
use huntaway_git::worktrees::WorktreeError;
use huntaway_platform::db::Db;
use huntaway_platform::keyed_lock::{KeyedLock, LockKey};
use huntaway_protocol::contracts::{
    PermissionMode, Status, Task, TaskKind, TaskType, WorktreeState,
};
use huntaway_protocol::thread::NoticeLevel;
use huntaway_shared::approval_rules::Rules;
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::json::Rewind;
use huntaway_store::rows::{profile, project, run as run_rows, settings, task as task_rows};
use huntaway_threads::threads::Threads;

use crate::dir::RunDir;
use crate::hooks::Background;
use crate::requests::AgentRequests;
use crate::sets::{is_lead, takes_grant};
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
    /// 6.9: what telemetry's `run_start` says of it: its agent, model, effort and mode, and whether it resumes a
    /// session (`runStart`).
    pub run_start: Option<RunStart>,
    /// 6.7: what's done once its agent has started (its conversation was told its memory, and has read its routines'
    /// reports).
    pub started: Vec<Box<dyn FnOnce() + Send>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunStart {
    pub runtime: String,
    pub model: String,
    pub effort: String,
    pub permission_mode: String,
    pub resume: bool,
}

impl RunStart {
    fn of(
        runtime: &str,
        model: Option<&str>,
        effort: Option<&str>,
        mode: PermissionMode,
        task: &Task,
    ) -> RunStart {
        RunStart {
            runtime: runtime.into(),
            model: model.unwrap_or_default().into(),
            effort: effort.unwrap_or_default().into(),
            permission_mode: serde_json::to_value(mode)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default(),
            resume: task.session_id.is_some(),
        }
    }
}

/// What a launch takes from the server's configuration and identity.
#[derive(Clone)]
pub struct LaunchConfig {
    pub claude_bin: String,
    /// The `codex` a Codex run's adapter starts (`--codex-bin`).
    pub codex_bin: String,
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
    before_work: std::sync::RwLock<Option<BeforeWork>>,
    /// A Codex config's models, for the effort a run is given (`CodexQueries.models`); none: the effort as asked.
    codex_queries: Option<Arc<CodexQueries>>,
    /// R7.2: the project's skills and servers a run gets (`AgentTools.forRun`); none until given.
    agent_tools: std::sync::OnceLock<Arc<huntaway_agents::agent_tools::AgentTools>>,
    /// R7.14: a launch waits while its project's folder moves (`Relocation.settled`, given the project's id); none
    /// until given.
    relocation: std::sync::OnceLock<BeforeWork>,
    /// HE-118: a set's lead is given its followers' worktrees under each follower's task lock; none until given (then
    /// each grant is its transaction alone).
    locks: std::sync::OnceLock<Arc<KeyedLock>>,
    assistant: std::sync::RwLock<Option<Arc<dyn AssistantLauncher>>>,
}

/// 4.8: what a launch waits for before it readies the task's work (`Restack.settled` of the task, or of a review
/// thread's task), given the task's id.
pub type BeforeWork = Arc<dyn Fn(String) -> crate::output::BoxFuture<'static, ()> + Send + Sync>;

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

    /// The agent tools, once given.
    pub fn agent_tools(&self) -> Option<&Arc<huntaway_agents::agent_tools::AgentTools>> {
        self.agent_tools.get()
    }

    /// Gives the launches the agent tools (once).
    pub fn set_agent_tools(&self, tools: Arc<huntaway_agents::agent_tools::AgentTools>) {
        let _ = self.agent_tools.set(tools);
    }

    /// R7.14: gives the launches what they wait on while a project's folder moves (once).
    pub fn set_relocation(&self, relocation: Arc<huntaway_git::relocation::Relocation>) {
        self.set_relocation_wait(Arc::new(move |project: String| {
            let relocation = relocation.clone();
            Box::pin(async move { relocation.settled(&project).await })
        }));
    }

    /// R7.14: what a launch waits on while its project's folder moves, given the project's id (once).
    pub fn set_relocation_wait(&self, settled: BeforeWork) {
        let _ = self.relocation.set(settled);
    }

    /// HE-118: the board's task locks, which a lead's grants take (once).
    pub fn set_locks(&self, locks: Arc<KeyedLock>) {
        let _ = self.locks.set(locks);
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
            before_work: std::sync::RwLock::new(None),
            codex_queries: None,
            agent_tools: std::sync::OnceLock::new(),
            relocation: std::sync::OnceLock::new(),
            locks: std::sync::OnceLock::new(),
            assistant: std::sync::RwLock::new(None),
        }
    }

    /// 4.8: a launch waits for `f` of its task (a review thread's task) before it readies its work (`main.rs` gives
    /// `Restack::settled`).
    pub fn set_before_work(&self, f: BeforeWork) {
        *self.before_work.write().unwrap_or_else(|e| e.into_inner()) = Some(f);
    }

    /// Codex's models, for a Codex run's effort.
    pub fn with_codex(mut self, queries: Arc<CodexQueries>) -> LaunchFacts {
        self.codex_queries = Some(queries);
        self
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
        let Some(session) = task.session_id.as_deref() else {
            return current;
        };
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

    /// Whether `path` (`~` its home) is there.
    fn exists(&self, path: &str) -> bool {
        Path::new(&self.expand(path)).exists()
    }

    /// HE-118: the worktrees of the tasks a lead's run was given.
    fn dirs_of(&self, granted: &[Task]) -> Vec<String> {
        granted
            .iter()
            .filter_map(|t| t.worktree_path.as_deref().map(|w| self.expand(w)))
            .collect()
    }

    /// HE-105: the worktrees a stack's own thread restacks in (its stack's open levels' that are set up), besides the
    /// project's repository it works in; none for any other thread (`stackDirs`).
    pub fn stack_dirs(&self, task: &Task) -> Vec<String> {
        use huntaway_board::tasks::lanes::{StackState, stack_of, stack_state};
        if task.kind != TaskKind::Task || task.task_type != Some(TaskType::Stack) {
            return vec![];
        }
        let (Some(parent), Some(project)) = (&task.parent_id, &task.project_id) else {
            return vec![];
        };
        let Ok(parent) = self.load(parent) else {
            return vec![];
        };
        let rows: Vec<Task> = self
            .db
            .read(|c| huntaway_board::tasks::repo::project_tasks(c, project))
            .unwrap_or_default()
            .into_iter()
            .filter(|t| t.kind == TaskKind::Task && t.profile_id == task.profile_id)
            .collect();
        // A level held on a deleted or closed one below is all that's left of its stack until the user says where it
        // goes (`heldLevel`).
        let held = |t: &Task| {
            t.status != Status::Done
                && matches!(
                    stack_state(&rows, t),
                    StackState::Deleted | StackState::Closed
                )
        };
        let levels: Vec<&Task> = match stack_of(&rows, &parent) {
            Some(s) => s.levels,
            None if held(&parent) => vec![&parent],
            None => vec![],
        };
        levels
            .into_iter()
            .filter(|l| l.status != Status::Done && l.worktree_state == WorktreeState::Ready)
            .filter_map(|l| l.worktree_path.as_deref().map(|w| self.expand(w)))
            .collect()
    }

    /// HE-118: a set's lead's worktree comes with the set's others: each open one not running is set up too (nothing
    /// for one that's ready). A failure in one is the lead's, its thread saying which; the follower's own thread says
    /// why (`setUpFollowers`).
    async fn set_up_followers(
        &self,
        lead: &Task,
        worktrees: &Arc<Worktrees>,
    ) -> Result<(), LaunchFailed> {
        if !is_lead(lead) {
            return Ok(());
        }
        let set = self
            .db
            .read(|c| huntaway_board::tasks::repo::in_set(c, &lead.id))
            .map_err(|e| failed(format!("{e:?}")))?;
        for f in set.iter().skip(1) {
            if f.status == Status::Done
                || f.running
                || (f.worktree_state == WorktreeState::Ready
                    && f.worktree_path.as_deref().is_some_and(|w| self.exists(w)))
            {
                continue;
            }
            let _ = self.threads.notice(
                &lead.id,
                NoticeLevel::Info,
                &format!("Setting up {}'s worktree…", f.key),
                None,
            );
            let reason = match worktrees.setup(&f.id, false).await {
                Ok(_) => {
                    let _ = self.threads.notice(
                        &f.id,
                        NoticeLevel::Info,
                        &format!(
                            "This task waits in To do while its lead, {}, works in this worktree",
                            lead.key
                        ),
                        Some(
                            "Its own agent starts only for its own work: a review round's fixes, a merge conflict, or a message from the lead or the user.",
                        ),
                    );
                    continue;
                }
                Err(WorktreeError::TaskNotFound(_)) => continue,
                Err(e @ WorktreeError::AgentInWorktree) => e.to_string(),
                Err(WorktreeError::Failed(e)) => e.reason,
            };
            let project = f
                .project_id
                .as_ref()
                .and_then(|p| self.db.read(|c| project::get(c, p)).ok().flatten());
            let which = match project {
                Some(p) => format!("{}'s worktree ({}, {})", f.key, p.name, p.repo_path),
                None => format!("{}'s worktree", f.key),
            };
            let _ = self.threads.notice(
                &lead.id,
                NoticeLevel::Error,
                &format!("Couldn't set up {which}"),
                Some(&reason),
            );
            return Err(LaunchFailed(format!(
                "{which} couldn't be set up: {reason}"
            )));
        }
        Ok(())
    }

    /// HE-118: the worktrees a set's lead's run is given as it starts: those of the set's tasks in To do with no run
    /// of their own, set up. Each is recorded on the run (`run_rows::grant`) under its task's lock, so its own agent
    /// can't start, nor the task leave To do, between the look and the grant. None for a compaction, which does no
    /// work (`grantSet`).
    async fn grant_set(&self, run: &Run, lead: &Task) -> Vec<Task> {
        use huntaway_board::Fail;
        if !is_lead(lead) || run.kind != RunKind::Prompt {
            return vec![];
        }
        let set = self
            .db
            .read(|c| huntaway_board::tasks::repo::in_set(c, &lead.id))
            .unwrap_or_default();
        let mut given = vec![];
        for f in set.iter().skip(1) {
            let _held = match self.locks.get() {
                Some(l) => Some(l.lock(LockKey::Task(f.id.clone())).await),
                None => None,
            };
            let granted = self.db.tx(|tx| -> Result<Option<Task>, Fail> {
                let Some(now) = huntaway_board::tasks::repo::get(tx, &f.id)? else {
                    return Ok(None);
                };
                let active =
                    run_rows::has_active(tx, &now.id).map_err(|e| Fail::Defect(e.to_string()))?;
                if !takes_grant(&now) || active {
                    return Ok(None);
                }
                run_rows::grant(tx, &run.id, &now.id).map_err(|e| Fail::Defect(e.to_string()))?;
                Ok(Some(now))
            });
            match granted {
                Ok(Some(t)) => given.push(t),
                Ok(None) => {}
                Err(e) => tracing::warn!(
                    module = "runs",
                    "run={} giving it {}'s worktree: {e:?}",
                    run.id,
                    f.id
                ),
            }
        }
        given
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
        // Under the lock `TaskTmp` decides and renames a folder away under.
        let _held = crate::task_tmp::LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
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
        // 4.8: a run doesn't launch in the middle of a restack of the task's branch (or its task's, for a review
        // thread).
        let wait = self
            .before_work
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(wait) = wait {
            let of = match (&task.kind, &task.parent_id) {
                (TaskKind::Review, Some(parent)) => parent.clone(),
                _ => task.id.clone(),
            };
            wait(of).await;
        }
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
            // HE-118: a set's lead sets up the set's other worktrees with its own.
            let lead = self.load(&task.id)?;
            self.set_up_followers(&lead, worktrees).await?;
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

    /// Everything a run is launched with, by its thread's config's agent: Claude's, Codex's (R6.1) or an ACP agent's
    /// (R6.2).
    pub async fn launch(&self, run: &Run, text: &str) -> Result<Prepared, LaunchFailed> {
        let task = self.load(&run.task_id)?;
        let Some(cfg) = self
            .config(&task)
            .filter(|c| c.agent != huntaway_store::rows::json::Agent::Claude)
        else {
            return self.claude(run, text).await;
        };
        // A thread created while its profile had no configs takes the default it has now, and keeps it with its
        // conversation.
        if task.claude_config_id.is_none() && task.session_id.is_none() {
            let columns = huntaway_board::tasks::columns::TaskColumns {
                claude_config_id: Some(Some(cfg.id.clone())),
                ..Default::default()
            };
            self.db
                .tx(|tx| {
                    huntaway_board::tasks::repo::write(tx, &task.id, &columns, &run.created_at)
                })
                .map_err(|e| failed(format!("{e:?}")))?;
        }
        match cfg.agent {
            huntaway_store::rows::json::Agent::Acp => self.acp(run, text, &cfg).await,
            _ => self.codex(run, text, &cfg).await,
        }
    }

    /// The facts both of a run's launches read: its project, profile and the host's settings.
    fn places(
        &self,
        task: &Task,
    ) -> Result<
        (
            Option<project::ProjectRow>,
            Option<profile::ProfileRow>,
            settings::HostSettings,
        ),
        LaunchFailed,
    > {
        self.db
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
            .map_err(failed)
    }

    /// The thread's permission mode: its own, else its project's, else the host's default.
    fn mode_of(
        task: &Task,
        project: Option<&project::ProjectRow>,
        host: &settings::HostSettings,
    ) -> PermissionMode {
        task.permission_mode
            .or(project.and_then(|p| p.permission_mode).and_then(wire_mode))
            .or(host.default_permission_mode.and_then(wire_mode))
            .unwrap_or(PermissionMode::Default)
    }

    /// What a run is told of the board's servers it has (`RunTold`'s server facts).
    fn told(
        &self,
        codex: bool,
        acp: bool,
        mode: PermissionMode,
        tmp: Option<String>,
        served: &huntaway_agents::claude::launch::ServedServers,
    ) -> RunTold {
        RunTold {
            codex,
            acp,
            permission_mode: Some(mode),
            tmp,
            desktop_host: served.desktop.then(|| self.config.host_name.clone()),
            spaces_host: served.spaces.then(|| self.config.host_name.clone()),
            browser_tools: served.browser,
            docs_server: served
                .plugins
                .iter()
                .any(|p| p.name == huntaway_agents::claude::access::DOCS_SERVER),
            memory: None,
            granted: vec![],
        }
    }

    /// 6.7: the assistant's (or a routine thread's) workspace and memory for this run, and for a prompt run the
    /// routines' reports it hasn't read; none for any other thread.
    async fn assistant_run(
        &self,
        task: &Task,
        compact: bool,
        text: &str,
    ) -> Result<(Option<WorkspaceRun>, Option<ReportsRun>), LaunchFailed> {
        let Some(l) = self.assistant() else {
            return Ok((None, None));
        };
        let workspace = l
            .workspace(task, compact, Some(text))
            .await
            .map_err(LaunchFailed)?;
        let reports = if compact { None } else { l.reports(task) };
        Ok((workspace, reports))
    }

    /// HE-25: what changed in its memory since its conversation was told, and its routines' reports, before its
    /// message (after a command).
    fn prefaced(
        workspace: Option<&WorkspaceRun>,
        reports: Option<&ReportsRun>,
        prompt: &str,
    ) -> String {
        let preface = format!(
            "{}{}",
            workspace.map_or("", |w| w.update.as_str()),
            reports.map_or("", |r| r.preface.as_str())
        );
        huntaway_prompts::build::start::with_preface(&preface, prompt)
    }

    /// What's done once the run's agent has started: its conversation was told its memory, and its reports are read.
    fn started(
        workspace: Option<WorkspaceRun>,
        reports: Option<ReportsRun>,
    ) -> Vec<Box<dyn FnOnce() + Send>> {
        let mut started: Vec<Box<dyn FnOnce() + Send>> = vec![];
        if let Some(told) = workspace.and_then(|w| w.told) {
            started.push(told);
        }
        if let Some(r) = reports {
            started.push(r.started);
        }
        started
    }

    /// The board's MCP servers for `run`: its URL, its secret, and the board server's handshake for its task.
    fn board_mcp(&self, run: &Run, task: &Task) -> Result<BoardMcp, LaunchFailed> {
        let row = self.row(&task.id)?;
        let port = self.config.port.load(Ordering::Relaxed);
        Ok(BoardMcp {
            url: format!("http://127.0.0.1:{port}/api/mcp/{}/", run.id),
            secret: huntaway_store::datadir::identity::run_secret(&self.config.token, &run.id),
            manifest: self.requests.manifest(&row),
        })
    }

    /// Git run in `cwd` (with `stdin`): its output, or None if it failed.
    async fn git(cwd: &str, args: &[&str], stdin: Option<&str>) -> Option<String> {
        use tokio::io::AsyncWriteExt;
        let mut cmd = tokio::process::Command::new("git");
        cmd.args(args)
            .current_dir(cwd)
            .stdin(if stdin.is_some() {
                std::process::Stdio::piped()
            } else {
                std::process::Stdio::null()
            })
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let mut child = cmd.spawn().ok()?;
        if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
            let _ = pipe.write_all(text.as_bytes()).await;
        }
        let out =
            tokio::time::timeout(std::time::Duration::from_secs(30), child.wait_with_output())
                .await
                .ok()?
                .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// The repository's git directory (shared by its worktrees) that `cwd` is in, absolute; None outside one.
    async fn git_common_dir(cwd: &str) -> Option<String> {
        Self::git(
            cwd,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            None,
        )
        .await
        .and_then(|d| non_blank(Some(&d)))
    }

    /// 6.11: not while the task's project's folder moves, so what's read of the project says where it is now.
    async fn relocation_settled(&self, task: &Task) {
        if let (Some(settled), Some(p)) = (self.relocation.get(), &task.project_id) {
            settled(p.clone()).await;
        }
    }

    /// The directories in `cwd` that git ignores as a whole (build output, installed packages): a Codex reviewer may
    /// write them without changing the work. Agents' own settings stay read-only. At most 200, absolute.
    async fn ignored_dirs(&self, cwd: &str) -> Vec<String> {
        const AGENT_DIRS: [&str; 4] = [".git", ".claude", ".codex", ".agents"];
        let root = self.expand(cwd);
        let Some(listed) = Self::git(
            &root,
            &[
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
                "-z",
            ],
            None,
        )
        .await
        else {
            return vec![];
        };
        let candidates: Vec<&str> = listed
            .split('\0')
            .filter_map(|p| p.strip_suffix('/'))
            .filter(|p| !p.split('/').any(|c| AGENT_DIRS.contains(&c)))
            .take(200)
            .collect();
        if candidates.is_empty() {
            return vec![];
        }
        let Some(ignored) = Self::git(
            &root,
            &["check-ignore", "-z", "--stdin"],
            Some(&candidates.join("\0")),
        )
        .await
        else {
            return vec![];
        };
        ignored
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(|p| format!("{root}/{p}"))
            .collect()
    }

    /// Package managers' caches, made if missing (those that can't be made are left out).
    fn cache_dirs(&self) -> Vec<String> {
        let home = self.config.home.display().to_string();
        huntaway_agents::claude::access::cache_dirs_in(&home, |name| std::env::var(name).ok())
            .into_iter()
            .filter(|d| std::fs::create_dir_all(d).is_ok())
            .collect()
    }

    /// A Codex run's launch (5.2, R6.1: `LaunchFacts.codex`): the old launch's Codex half.
    async fn codex(
        &self,
        run: &Run,
        text: &str,
        cfg: &AgentConfigRow,
    ) -> Result<Prepared, LaunchFailed> {
        let before = self.load(&run.task_id)?;
        // 6.11: as Claude's launch.
        self.relocation_settled(&before).await;
        let (project, profile, host) = self.places(&before)?;
        let task = self.prepare_work(run, before, project.is_some()).await?;
        let compact = run.kind == RunKind::Compact;
        let review = task.kind == TaskKind::Review;
        // 6.7: the assistant and its routine threads work in its workspace, with its memory.
        let (workspace, reports) = self.assistant_run(&task, compact, text).await?;
        let cwd = match &workspace {
            Some(w) => w.cwd.clone(),
            None => self.cwd_of(&task, project.as_ref().map(|p| p.repo_path.as_str())),
        };
        let docs = (task.kind == TaskKind::Task && !task.labels.is_empty())
            .then(|| self.documents_of(&task.id));
        if let Some(d) = &docs {
            Self::mkdir(d);
        }
        let permission_mode = Self::mode_of(&task, project.as_ref(), &host);
        // Claude's models don't run on Codex; a thread's own pick is used as given.
        let model = non_blank(task.model.as_deref()).or_else(|| {
            [
                project.as_ref().and_then(|p| p.model.as_deref()),
                profile.as_ref().and_then(|p| p.default_model.as_deref()),
                host.default_model.as_deref(),
            ]
            .into_iter()
            .map(non_blank)
            .find_map(|m| m.filter(|m| !huntaway_agents::codex::spec::is_claude_model(m)))
        });
        // Not every Codex model takes every effort: one the model doesn't take gives way to the model's own default
        // (when its models can be listed).
        let asked = non_blank(task.effort.map(|e| e.as_str()))
            .or_else(|| non_blank(host.default_effort.map(|e| e.as_str())));
        let effort = match &asked {
            None => None,
            Some(asked) => {
                let models = match &self.codex_queries {
                    Some(q) => q.models(cfg).await.unwrap_or_default(),
                    None => vec![],
                };
                let models: Vec<huntaway_agents::claude::access::CodexModel> = models
                    .into_iter()
                    .map(|m| huntaway_agents::claude::access::CodexModel {
                        id: m.id,
                        is_default: m.is_default,
                        efforts: m.efforts,
                        default_effort: m.default_effort,
                    })
                    .collect();
                huntaway_agents::claude::access::codex_effort(
                    Some(asked),
                    model.as_deref(),
                    &models,
                )
            }
        };
        let prompt = if compact {
            String::new()
        } else {
            Self::prefaced(
                workspace.as_ref(),
                reports.as_ref(),
                &self
                    .prompts
                    .start(&task.id, text, self.background.take_lost(&task.id))
                    .map_err(failed)?,
            )
        };
        let tmp = self.task_tmp(&task);
        let served = self.requests.served().await;
        // HE-118: as Claude's launch, as writable roots.
        let granted = self.grant_set(run, &task).await;
        let system_prompt = self
            .prompts
            .system(
                &task.id,
                &RunTold {
                    memory: workspace.as_ref().map(|w| w.memory.clone()),
                    granted: granted.iter().map(|t| t.id.clone()).collect(),
                    ..self.told(true, false, permission_mode, tmp.clone(), &served)
                },
            )
            .await
            .map_err(failed)?;
        let config_dir = self.config_dir_of(&task, Some(cfg));
        let git_dir = Self::git_common_dir(&self.expand(&cwd)).await;
        let caches = self.cache_dirs();
        let mut work = vec![self.expand(&cwd)];
        work.extend(git_dir.iter().cloned());
        // HE-118: a follower's worktree is another repository's, whose commits are written in that repository's git
        // directory (its index, objects and refs), so that is writable too, as the run's own is.
        let mut granted_dirs: Vec<String> = vec![];
        for d in self.dirs_of(&granted) {
            let common = Self::git_common_dir(&d).await;
            for x in [Some(d), common].into_iter().flatten() {
                if Some(&x) != git_dir.as_ref() && !granted_dirs.contains(&x) {
                    granted_dirs.push(x);
                }
            }
        }
        let mut work_dirs = self.stack_dirs(&task);
        work_dirs.extend(granted_dirs);
        let review_fs = if review && permission_mode != PermissionMode::BypassPermissions {
            let mut write: Vec<String> = caches.clone();
            write.extend(self.ignored_dirs(&cwd).await);
            let write: Vec<&str> = write.iter().map(String::as_str).collect();
            let work: Vec<&str> = work.iter().map(String::as_str).collect();
            let mut m = serde_json::Map::new();
            for (k, v) in huntaway_agents::claude::access::review_filesystem(&write, &work) {
                m.insert(k, v.into());
            }
            Some(m)
        } else {
            None
        };
        // A rewind's conversation rollback, for the session it was made in.
        let row = self.row(&task.id)?;
        let rewind = huntaway_git::checkpoints::conversation::pending_rewind(&row).cloned();
        let session_board_tools = match &task.session_id {
            Some(s) => self
                .db
                .read(|c| run_rows::session_start(c, &task.id, s))
                .ok()
                .flatten()
                .is_some_and(|s| s.board_tools),
            None => false,
        };
        let input = CodexLaunchInput {
            run: run.id.clone(),
            run_dir: self.dir.path(&run.id).display().to_string(),
            kind: run.kind.as_str().to_owned(),
            task: CodexTask {
                id: task.id.clone(),
                kind: match task.kind {
                    TaskKind::Task => "task",
                    TaskKind::Review => "review",
                }
                .into(),
                session_id: task.session_id.clone(),
                task_type: task
                    .task_type
                    .and_then(|t| serde_json::to_value(t).ok())
                    .and_then(|v| v.as_str().map(str::to_owned)),
            },
            cwd: cwd.clone(),
            exe: self.config.exe.clone(),
            codex_bin: self.config.codex_bin.clone(),
            home: self.config.home.display().to_string(),
            config_dir: config_dir.clone(),
            tmp,
            model: model.clone(),
            effort: effort.clone(),
            permission_mode,
            rules: self.rules.for_task(&task),
            tools: self
                .agent_tools
                .get()
                .map(|t| t.for_run(&task))
                .unwrap_or_default(),
            served,
            github_account: non_blank(project.as_ref().and_then(|p| p.github_account.as_deref()))
                .or_else(|| non_blank(profile.as_ref().and_then(|p| p.github_account.as_deref()))),
            system_prompt,
            prompt,
            prompt_id: huntaway_board::new_id(),
            git_dir,
            cache_dirs: caches,
            work_dirs: Some(work_dirs),
            documents_dir: docs
                .as_ref()
                .map(|d| d.display().to_string())
                .filter(|d| *d != cwd),
            review_filesystem: review_fs,
            session_board_tools,
            revert_before_turn: rewind.as_ref().and_then(|r| r.before_turn.clone()),
            // 6.9: the overrides that send its app-server's own events here, when its profile sends.
            config_overrides: self
                .db
                .telemetry()
                .map(|t| t.codex_overrides(&task.id, &run.id, config_dir.as_deref()))
                .unwrap_or_default(),
            mcp: self.board_mcp(run, &task)?,
        };
        let run_start = RunStart::of(
            "codex",
            input.model.as_deref(),
            effort.as_deref(),
            permission_mode,
            &task,
        );
        let launched = codex_launch(&input).map_err(|e| LaunchFailed(e.0))?;
        self.db
            .tx(|tx| {
                run_rows::update(
                    tx,
                    &run.id,
                    &RunColumns {
                        config_dir: Some(Some(config_dir.unwrap_or_default())),
                        effort: Some(Some(
                            effort
                                .as_deref()
                                .map(|e| e.trim().to_owned())
                                .unwrap_or_default(),
                        )),
                        board_tools: Some(launched.board_tools),
                        ..RunColumns::default()
                    },
                )
            })
            .map_err(failed)?;
        Ok(Prepared {
            spec: launched.spec,
            writes_documents: docs.is_some(),
            rewind,
            run_start: Some(run_start),
            started: Self::started(workspace, reports),
        })
    }

    /// An ACP agent's run's launch (HE-69, R6.2): Codex's half without Codex's sandbox, rules, dynamic tools or
    /// compaction.
    async fn acp(
        &self,
        run: &Run,
        text: &str,
        cfg: &AgentConfigRow,
    ) -> Result<Prepared, LaunchFailed> {
        // ACP has no compaction (a `/compact` sent is refused before any work is made ready).
        if run.kind == RunKind::Compact {
            return Err(LaunchFailed(
                "an ACP agent's conversation can't be compacted".into(),
            ));
        }
        let before = self.load(&run.task_id)?;
        // 6.11: as Claude's launch.
        self.relocation_settled(&before).await;
        let (project, profile, host) = self.places(&before)?;
        let task = self.prepare_work(run, before, project.is_some()).await?;
        // 6.7: the assistant and its routine threads work in its workspace, with its memory.
        let (workspace, reports) = self.assistant_run(&task, false, text).await?;
        let cwd = match &workspace {
            Some(w) => w.cwd.clone(),
            None => self.cwd_of(&task, project.as_ref().map(|p| p.repo_path.as_str())),
        };
        let docs = (task.kind == TaskKind::Task && !task.labels.is_empty())
            .then(|| self.documents_of(&task.id));
        if let Some(d) = &docs {
            Self::mkdir(d);
        }
        let permission_mode = Self::mode_of(&task, project.as_ref(), &host);
        // The thread's own pick and effort as given: the adapter selects the model if the agent offers it.
        let model = non_blank(task.model.as_deref());
        let effort = non_blank(task.effort.map(|e| e.as_str()));
        let prompt = Self::prefaced(
            workspace.as_ref(),
            reports.as_ref(),
            &self
                .prompts
                .start(&task.id, text, self.background.take_lost(&task.id))
                .map_err(failed)?,
        );
        let tmp = self.task_tmp(&task);
        let served = self.requests.served().await;
        // The text for an agent other than Claude Code: its tools are MCP tools.
        let system_prompt = self
            .prompts
            .system(
                &task.id,
                &RunTold {
                    memory: workspace.as_ref().map(|w| w.memory.clone()),
                    ..self.told(true, true, permission_mode, tmp.clone(), &served)
                },
            )
            .await
            .map_err(failed)?;
        let config_dir = self.config_dir_of(&task, Some(cfg));
        let input = AcpLaunchInput {
            run: run.id.clone(),
            run_dir: self.dir.path(&run.id).display().to_string(),
            kind: run.kind.as_str().to_owned(),
            task: AcpTask {
                id: task.id.clone(),
                kind: match task.kind {
                    TaskKind::Task => "task",
                    TaskKind::Review => "review",
                }
                .into(),
                session_id: task.session_id.clone(),
                task_type: task
                    .task_type
                    .and_then(|t| serde_json::to_value(t).ok())
                    .and_then(|v| v.as_str().map(str::to_owned)),
            },
            cwd,
            exe: self.config.exe.clone(),
            home: self.config.home.display().to_string(),
            config_dir: config_dir.clone(),
            command: cfg.command.clone(),
            tmp,
            model,
            effort: effort.clone(),
            permission_mode,
            tools: self
                .agent_tools
                .get()
                .map(|t| t.for_run(&task))
                .unwrap_or_default(),
            served,
            github_account: non_blank(project.as_ref().and_then(|p| p.github_account.as_deref()))
                .or_else(|| non_blank(profile.as_ref().and_then(|p| p.github_account.as_deref()))),
            system_prompt,
            prompt,
            prompt_id: huntaway_board::new_id(),
            mcp: self.board_mcp(run, &task)?,
        };
        let run_start = RunStart::of(
            "acp",
            input.model.as_deref(),
            input.effort.as_deref(),
            permission_mode,
            &task,
        );
        let spec = acp_launch(&input).map_err(|e| LaunchFailed(e.0))?;
        self.db
            .tx(|tx| {
                run_rows::update(
                    tx,
                    &run.id,
                    &RunColumns {
                        config_dir: Some(Some(config_dir.unwrap_or_default())),
                        effort: Some(Some(effort.unwrap_or_default())),
                        ..RunColumns::default()
                    },
                )
            })
            .map_err(failed)?;
        // No conversation rollback: an ACP agent can't make one.
        Ok(Prepared {
            spec,
            writes_documents: docs.is_some(),
            rewind: None,
            run_start: Some(run_start),
            started: Self::started(workspace, reports),
        })
    }

    /// Whether `task` is a subject's learning thread (`threadKindOf`'s `Learning`).
    fn is_learning(task: &Task) -> bool {
        task.task_type == Some(TaskType::Learning)
            && task.learning_subject_id.clone().flatten().is_some()
    }

    /// HE-138: a learning thread reads its subject's other projects too (as a group task its group's):
    /// `TaskRepo.learningProjects`' repositories.
    fn learning_dirs(&self, task: &Task) -> Vec<String> {
        if !Self::is_learning(task) {
            return vec![];
        }
        self.db
            .read(|c| huntaway_store::rows::learning::projects_of_thread(c, &task.id))
            .unwrap_or_default()
            .iter()
            .map(|p| self.expand(&p.repo_path))
            .collect()
    }

    /// HE-134: a learning thread's builder (`TaskRepo.learningBuildModel`): its subject's `build_model`, if it has one.
    fn builder_of(
        &self,
        task: &Task,
        in_project: bool,
    ) -> Option<huntaway_agents::claude::launch::Builder> {
        if !Self::is_learning(task) {
            return None;
        }
        let model = self
            .db
            .read(|c| huntaway_store::rows::learning::build_model_of_thread(c, &task.id))
            .ok()
            .flatten()?;
        Some(huntaway_agents::claude::launch::Builder { model, in_project })
    }

    async fn claude(&self, run: &Run, text: &str) -> Result<Prepared, LaunchFailed> {
        let mut task = self.load(&run.task_id)?;
        self.relocation_settled(&task).await;
        let (project, profile, host) = self.places(&task)?;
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
        // HE-118: a set's lead works in its followers' worktrees that are still in To do.
        let granted = self.grant_set(run, &task).await;
        let system_prompt = self
            .prompts
            .system(
                &task.id,
                &RunTold {
                    memory: workspace.as_ref().map(|w| w.memory.clone()),
                    granted: granted.iter().map(|t| t.id.clone()).collect(),
                    ..self.told(false, false, permission_mode, tmp.clone(), &served)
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
        add_dirs.extend(self.learning_dirs(&task));
        add_dirs.extend(self.stack_dirs(&task));
        add_dirs.extend(self.dirs_of(&granted));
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
            // 6.9: the variables that send its agent's own events here, when its profile sends.
            telemetry_env: self
                .db
                .telemetry()
                .map(|t| t.claude_env(&task.id, &run.id, config_dir.as_deref()))
                .unwrap_or_default(),
            tmp,
            resume_at: rewind.as_ref().and_then(|r| r.resume_at.clone()),
            model: model.clone(),
            effort: effort.clone(),
            permission_mode,
            output_style,
            code_mode: Some(host.experiments.iter().any(|e| e == "code_mode")),
            // HE-145: Claude in Chrome, while its experiment is on.
            chrome: Some(host.experiments.iter().any(|e| e == "claude_chrome")),
            session_code_mode: Some(task.session_id.is_some() && session_code_mode),
            // HE-134: a learning thread whose subject builds on a model of its own has the builder on it.
            builder: self.builder_of(&task, project.is_some()),
            rules: self.rules.for_task(&task),
            tools: self
                .agent_tools
                .get()
                .map(|t| t.for_run(&task))
                .unwrap_or_default(),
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
            run_start: Some(RunStart::of(
                "claude",
                model.as_deref(),
                effort.as_deref(),
                permission_mode,
                &task,
            )),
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

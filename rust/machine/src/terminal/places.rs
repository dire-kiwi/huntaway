//! Where a task's terminal starts and with what (`LaunchFacts.workEnv` and `TaskTmp.ensure`, which the runs and tasks
//! areas own in the TypeScript host): the [`Places`] trait, and [`StorePlaces`], which reads them from the database and
//! the data folder as those do. When the runs area ports `LaunchFacts`, the composition root gives `Terminals` its
//! implementation instead.

use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::Path;
use std::sync::{Arc, Mutex};

use huntaway_platform::db::Db;
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::json::{Agent, TaskKind, TaskType, WorktreeState};
use huntaway_store::rows::profile;
use huntaway_store::rows::project::{self, ProjectRow};
use huntaway_store::rows::task::{self, TaskRow};
use rusqlite::OptionalExtension;

/// Where a task's agent works, and the variables of its config (`LaunchFacts.workEnv`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkEnv {
    pub cwd: String,
    /// In the TypeScript's order: the proxy's (`ANTHROPIC_*`), then the config folder's.
    pub env: Vec<(String, String)>,
}

/// What `Terminals` asks of the areas that know where a task works.
pub trait Places: Send + Sync {
    /// Where the task's terminal starts, and its config's variables.
    fn work_env(&self, task: &TaskRow) -> WorkEnv;
    /// The task's temp folder, made (`TaskTmp.ensure`); None, with a warning logged, if it can't be.
    fn task_tmp(&self, task: &TaskRow) -> Option<String>;
}

/// FNV-1a (64-bit): a hash that stays the same across builds, so a new build finds the folders an older one made.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h = (h ^ u64::from(*b)).wrapping_mul(0x100000001b3);
    }
    h
}

/// The root of data folder `data`'s tasks' temp folders in the system's temp folder `temp` (`TaskTmp.rootIn`).
pub fn tmp_root_in(temp: &str, data: &str) -> String {
    let h = fnv1a(data.as_bytes()) & 0xffff_ffff;
    format!("{}/ha-{h:08x}", if temp == "/" { "" } else { temp })
}

/// The name of task `id`'s folder: the first 12 letters and digits of its id (`TaskTmp.folder`).
pub fn tmp_folder(id: &str) -> String {
    id.chars()
        .filter(char::is_ascii_alphanumeric)
        .take(12)
        .collect()
}

/// The task whose temp folder `task`'s agent uses: a review thread's is the task it reviews.
fn tmp_owner(task: &TaskRow) -> &str {
    match (&task.kind, &task.parent_id) {
        (TaskKind::Review, Some(parent)) => parent,
        _ => &task.id,
    }
}

fn non_blank(s: Option<&str>) -> Option<&str> {
    s.filter(|s| !s.trim().is_empty())
}

/// `LaunchFacts.workEnv` and `TaskTmp.ensure` over the store. Left out until their areas come: an assistant's
/// workspace as its place (R7.5; it opens where `LaunchFacts` would put any other task's agent).
pub struct StorePlaces {
    db: Arc<Db>,
    data: DataDir,
    home: String,
    tmp_root: String,
    /// `ensure` makes folders one at a time, as `TaskTmp`'s lock does.
    lock: Mutex<()>,
}

impl StorePlaces {
    /// `tmp_root` is where the tasks' temp folders go (`TaskTmp`'s root: [`tmp_root_in`] of the server's temp folder
    /// and the data folder, unless a test gives its own).
    pub fn new(db: Arc<Db>, data: DataDir, home: &Path, tmp_root: String) -> StorePlaces {
        StorePlaces {
            db,
            data,
            home: home.to_string_lossy().into_owned(),
            tmp_root,
            lock: Mutex::new(()),
        }
    }

    /// The task's temp folder (made or not).
    pub fn tmp_dir(&self, task: &TaskRow) -> String {
        format!("{}/{}", self.tmp_root, tmp_folder(tmp_owner(task)))
    }

    fn expand(&self, path: &str) -> String {
        if path == "~" {
            self.home.clone()
        } else if let Some(rest) = path.strip_prefix("~/") {
            format!("{}/{rest}", self.home)
        } else {
            path.to_owned()
        }
    }

    fn exists(&self, path: &str) -> bool {
        Path::new(&self.expand(path)).exists()
    }

    fn mkdir(path: &Path) {
        let _ = std::fs::create_dir_all(path);
    }

    fn read<A, E: From<rusqlite::Error> + std::fmt::Display>(
        &self,
        f: impl FnOnce(&rusqlite::Connection) -> Result<A, E>,
    ) -> Option<A> {
        self.db
            .read(f)
            .map_err(|e| tracing::warn!(module = "terminal", "reading the task's facts: {e}"))
            .ok()
    }

    /// The config a thread runs on: its own, else (with no conversation yet) the first its project or profile has.
    fn config_of(&self, task: &TaskRow, project: Option<&ProjectRow>) -> Option<AgentConfigRow> {
        if let Some(id) = &task.claude_config_id {
            if let Some(own) = self.read(|c| agent_config::get(c, id)).flatten() {
                return Some(own);
            }
        } else if task.session_id.is_some() {
            return None;
        }
        let own = project
            .and_then(|p| p.claude_config_ids.clone())
            .unwrap_or_default();
        let ids = if own.is_empty() {
            self.read(|c| profile::get(c, &task.profile_id))
                .flatten()
                .map(|p| p.claude_config_ids)
                .unwrap_or_default()
        } else {
            own
        };
        ids.iter()
            .find_map(|id| self.read(|c| agent_config::get(c, id)).flatten())
    }

    /// The config folder for the thread: a conversation goes on in the folder it started in, unless that folder is
    /// gone or not known; else its config's. None for the agent's default.
    fn config_dir_of(&self, task: &TaskRow, cfg: Option<&AgentConfigRow>) -> Option<String> {
        let current = non_blank(cfg.map(|c| c.config_dir.as_str())).map(str::to_owned);
        let Some(session) = &task.session_id else {
            return current;
        };
        let was: Option<String> = self
            .read(|c| {
                c.query_row(
                    "SELECT config_dir FROM runs WHERE task_id = ?1 AND session_id = ?2 ORDER BY seq LIMIT 1",
                    [&task.id, session],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()
            })
            .flatten()
            .flatten()
            .map(|d| d.trim().to_owned());
        match was {
            None => current,
            Some(w) if w == current.as_deref().unwrap_or("") => current,
            Some(w) if w.is_empty() => None,
            Some(w) => {
                if self.exists(&w) {
                    Some(w)
                } else {
                    current
                }
            }
        }
    }

    /// The proxy a config sends its agents through (its own `api_url`): its URL and key; nothing without one.
    fn api_env(cfg: Option<&AgentConfigRow>) -> Vec<(String, String)> {
        let Some(cfg) = cfg.filter(|c| c.agent == Agent::Claude) else {
            return vec![];
        };
        let Some(url) = non_blank(cfg.api_url.as_deref()) else {
            return vec![];
        };
        vec![
            (
                "ANTHROPIC_BASE_URL".into(),
                url.trim_end_matches('/').to_owned(),
            ),
            (
                "ANTHROPIC_AUTH_TOKEN".into(),
                cfg.api_key.clone().unwrap_or_default(),
            ),
            // Emptied: Claude Code would send it to the proxy instead of the proxy's key.
            ("ANTHROPIC_API_KEY".into(), String::new()),
        ]
    }

    /// Where the thread's agent works (`LaunchFacts.cwdOf`).
    fn cwd_of(&self, task: &TaskRow, repo: Option<&str>) -> String {
        if task.kind == TaskKind::Task
            && let Some(own) = task.work_dir.as_deref().filter(|d| !d.is_empty())
        {
            let own = if own.starts_with('/') || own.starts_with('~') {
                self.expand(own)
            } else {
                format!("{}/{own}", self.data.root.to_string_lossy())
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
            let own = self.data.documents(&task.id);
            Self::mkdir(&own);
            return own.to_string_lossy().into_owned();
        }
        if task.kind == TaskKind::Review
            && let Some(parent) = &task.parent_id
            && let Some(parent) = self.read(|c| task::get(c, parent)).flatten()
            && parent.worktree_state == WorktreeState::Ready
            && let Some(wt) = parent.worktree_path
        {
            return wt;
        }
        if let Some(wt) = &task.worktree_path {
            return wt.clone();
        }
        if let Some(repo) = repo {
            return repo.to_owned();
        }
        let scratch = self.data.profile_dir(&task.profile_id).join("scratch");
        Self::mkdir(&scratch);
        scratch.to_string_lossy().into_owned()
    }

    /// In a temp folder others can write to, the root must be a folder of this user's, not a link someone left there,
    /// and no one else may write to it.
    fn root_problem(&self) -> Option<String> {
        match std::fs::symlink_metadata(&self.tmp_root) {
            Err(e) => Some(e.to_string()),
            Ok(m) => {
                // SAFETY: geteuid never fails.
                let me = unsafe { libc::geteuid() };
                (!m.is_dir() || m.uid() != me || m.permissions().mode() & 0o022 != 0).then(|| {
                    format!(
                        "{} isn't a folder of this user's that only they can write to",
                        self.tmp_root
                    )
                })
            }
        }
    }
}

impl Places for StorePlaces {
    fn work_env(&self, task: &TaskRow) -> WorkEnv {
        let project = task
            .project_id
            .as_ref()
            .and_then(|id| self.read(|c| project::get(c, id)).flatten());
        let at = self.cwd_of(task, project.as_ref().map(|p| p.repo_path.as_str()));
        // A worktree that's gone (being set up, or removed by hand) is no place to start: the repository is.
        let at = match &project {
            Some(p) if task.worktree_path.as_deref() == Some(at.as_str()) && !self.exists(&at) => {
                p.repo_path.clone()
            }
            _ => at,
        };
        let cwd = self.expand(&at);
        let cfg = self.config_of(task, project.as_ref());
        let config_dir = self.config_dir_of(task, cfg.as_ref());
        let mut env = Self::api_env(cfg.as_ref());
        let home_var = match cfg.as_ref().map(|c| c.agent) {
            Some(Agent::Codex) => "CODEX_HOME",
            Some(Agent::Acp) => "GEMINI_HOME",
            _ => "CLAUDE_CONFIG_DIR",
        };
        if let Some(dir) = config_dir {
            env.push((home_var.to_owned(), self.expand(&dir)));
        }
        WorkEnv { cwd, env }
    }

    fn task_tmp(&self, task: &TaskRow) -> Option<String> {
        let d = self.tmp_dir(task);
        let _held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let made = (|| {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&self.tmp_root)
                .map_err(|e| e.to_string())?;
            if let Some(problem) = self.root_problem() {
                return Err(problem);
            }
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&d)
                .map_err(|e| e.to_string())
        })();
        match made {
            Ok(()) => Some(d),
            Err(reason) => {
                tracing::warn!(
                    module = "terminal",
                    "task {}: couldn't set up the task's temp folder {d}: {reason}",
                    task.id
                );
                None
            }
        }
    }
}

/// The server's temp folder root for `data` (`TaskTmp`'s, unless the config gives its own).
pub fn tmp_root(tmp_dir: &Path, task_tmp_root: Option<&Path>, data: &Path) -> String {
    match task_tmp_root {
        Some(root) => root.to_string_lossy().into_owned(),
        None => tmp_root_in(&tmp_dir.to_string_lossy(), &data.to_string_lossy()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // TaskTmp.test.ts' names: the hash, the root and the folder are the TypeScript's, so both hosts use one folder.
    #[test]
    fn names_the_temp_folders_as_the_typescript_does() {
        assert_eq!(fnv1a(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a(b"a"), 0xaf63dc4c8601ec8c);
        // What TaskTmp.ts' rootIn gives for these.
        assert_eq!(tmp_root_in("/tmp", "/data"), "/tmp/ha-e2d9239e");
        assert_eq!(
            tmp_root_in("/tmp/x", "/home/me/.local/share/huntaway"),
            "/tmp/x/ha-6f45418a"
        );
        assert!(tmp_root_in("/", "/data").starts_with("/ha-"));
        assert_eq!(
            tmp_folder("0123abcd-4567-89ef-0123-456789abcdef"),
            "0123abcd4567"
        );
    }
}

//! Each profile's assistant (apps/server/src/assistant/Assistant.ts; docs/plan/06-server.md, Assistant; inventory 02,
//! section 2.12): one long-lived thread in no project, keyed `A-<n>`, that the user talks to from the sidebar. It is a
//! task (`task_type` "assistant"), so it has the thread, runs, steering, compaction, prompts and board tools of any
//! other, but it works in a workspace of its own (`assistants/<task id>` in the data folder, [`memory::Memory`]) and
//! never goes to review or merge. It is made the first time it's asked for (`get`), in one transaction that looks for
//! it first, so two first opens make one; it goes only with its profile.
//!
//! A profile can name another host for its assistant (`assistant_host`). Then `get` and `send` are refused here unless
//! asked for this host's own (`here`); its memory, Google and brief are refused here unless this host has the
//! assistant.

pub mod brief;
pub mod connections;
pub mod google;
pub mod hooks;
pub mod memory;
pub mod suggestions;

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use huntaway_board::Fail;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::facts::{NewRow, NumberFamily};
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{
    MemoryCommit, MemoryDiff, MemoryFileContent, MemoryOverview, MemoryWrite, Status, Task,
    TaskKind, TaskType,
};
use huntaway_protocol::errors::{ConflictReason, RpcError};
use huntaway_store::rows::profile::ProfileRow;

use memory::Memory;
use memory::text::{MAX_IMPORT, import_message};

/// The assistant's folder, relative to the data folder (so it moves with it).
pub fn work_dir_of(task: &str) -> String {
    format!("assistants/{task}")
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What the assistant needs of the runs area, which sits above it: a message sent to a task's agent.
pub trait Sender: Send + Sync + 'static {
    /// The user's message (starting its agent or steering it): its questions are settled and its prompts skipped, as
    /// `tasks.send` does (`UserMessages`).
    fn user<'a>(&'a self, task: &'a str, text: &'a str) -> BoxFuture<'a, Result<Task, Fail>>;
    /// The board's message (a connection card settled).
    fn board<'a>(&'a self, task: &'a str, text: &'a str) -> BoxFuture<'a, Result<Task, Fail>>;
}

/// The profile's assistant and its workspace, ready.
pub struct Opened {
    pub task: Task,
    pub dir: String,
}

fn not_found(what: &str, id: &str) -> Fail {
    Fail::Error(RpcError::not_found(what, id))
}

pub fn unavailable(what: &str, reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::Unavailable {
        what: what.to_owned(),
        reason: reason.into(),
    })
}

pub fn is_assistant(t: &Task) -> bool {
    t.kind == TaskKind::Task && t.task_type == Some(TaskType::Assistant)
}

pub struct Assistant {
    pub db: Arc<Db>,
    pub areas: Arc<huntaway_board::Areas>,
    pub host_id: String,
    pub memory: Arc<Memory>,
    sender: OnceLock<Arc<dyn Sender>>,
}

impl Assistant {
    pub fn new(
        areas: Arc<huntaway_board::Areas>,
        host_id: String,
        memory: Arc<Memory>,
    ) -> Arc<Assistant> {
        Arc::new(Assistant {
            db: areas.db.clone(),
            areas,
            host_id,
            memory,
            sender: OnceLock::new(),
        })
    }

    /// The runs area's, once it's built.
    pub fn set_sender(&self, s: Arc<dyn Sender>) {
        let _ = self.sender.set(s);
    }

    pub fn sender(&self) -> Result<&Arc<dyn Sender>, Fail> {
        self.sender
            .get()
            .ok_or_else(|| unavailable("agents", "this server runs no agents"))
    }

    /// The profile's assistant, if it has one (none is made).
    pub fn find(&self, profile: &str) -> Result<Option<Task>, Fail> {
        self.db.read(|c| find_in(c, profile))
    }

    fn profile_of(&self, profile: &str) -> Result<ProfileRow, Fail> {
        self.db
            .read(|c| huntaway_store::rows::profile::get(c, profile))?
            .ok_or_else(|| not_found("profile", profile))
    }

    /// Another host this profile's assistant runs on, if it names one.
    fn host_elsewhere(&self, p: &ProfileRow) -> Option<String> {
        p.assistant_host.clone().filter(|h| *h != self.host_id)
    }

    /// Made in one transaction that looks for it first, so two first opens make one.
    fn make(&self, p: &ProfileRow) -> Result<Task, Fail> {
        let id = uuid::Uuid::new_v4().to_string();
        let at = huntaway_board::now();
        let configs = self
            .db
            .read(|c| huntaway_board::tasks::repo::configs(c, &p.id, None))?;
        let config = configs
            .iter()
            .find(|c| Some(*c) == p.assistant_config_id.as_ref())
            .or_else(|| configs.first())
            .cloned();
        self.db.tx(|tx| -> Result<Task, Fail> {
            if let Some(there) = find_in(tx, &p.id)? {
                return Ok(there);
            }
            huntaway_board::tasks::repo::insert(
                tx,
                &id,
                &NewRow {
                    family: NumberFamily::Assistant,
                    profile_id: p.id.clone(),
                    project_id: None,
                    generate_title: false,
                    columns: TaskColumns {
                        title: Some("Assistant".into()),
                        description: Some(String::new()),
                        status: Some(Status::Todo),
                        use_worktree: Some(false),
                        task_type: Some(Some(TaskType::Assistant)),
                        work_dir: Some(Some(work_dir_of(&id))),
                        // Its title stays: it isn't renamed after the user's prompts.
                        title_pinned: Some(true),
                        claude_config_id: Some(config),
                        ..TaskColumns::default()
                    },
                },
                &at,
            )?;
            let task = huntaway_board::tasks::repo::get(tx, &id)?
                .ok_or_else(|| Fail::Defect("the assistant's row is gone".into()))?;
            if let Ok(v) = serde_json::to_value(&task) {
                tx.emit("task", [("task".to_owned(), v)]);
            }
            Ok(task)
        })
    }

    /// The profile's assistant, made the first time it's asked for (with its workspace and memory files).
    /// `Unavailable` when the profile's assistant runs on another host and this one has none, unless `here`.
    pub async fn get(&self, profile: &str, here: bool) -> Result<Task, Fail> {
        let task = self.find_or_make(profile, here)?;
        // Its workspace with its memory files, made again if it went missing (its history comes with its first run).
        let ready = match self.memory.checked(&task) {
            Ok(dir) => self.memory.ensure(&dir).await,
            Err(e) => Err(e),
        };
        if let Err(e) = ready {
            tracing::warn!(
                module = "assistant",
                "task={} the assistant's folder: {}",
                task.id,
                memory::reason_of(&e)
            );
        }
        Ok(task)
    }

    fn find_or_make(&self, profile: &str, here: bool) -> Result<Task, Fail> {
        let p = self.profile_of(profile)?;
        match self.find(profile)? {
            Some(t) => Ok(t),
            None => {
                if !here && let Some(elsewhere) = self.host_elsewhere(&p) {
                    return Err(unavailable(
                        "assistant host",
                        format!("{}'s assistant runs on another host ({elsewhere})", p.name),
                    ));
                }
                self.make(&p)
            }
        }
    }

    /// `get` without the workspace's history (which comes with its first run): what routines are given, from code
    /// that doesn't wait.
    pub fn get_now(&self, profile: &str) -> Result<Task, Fail> {
        let task = self.find_or_make(profile, false)?;
        if let Ok(dir) = self.memory.checked(&task)
            && let Err(e) = memory::workspace::seed(&dir)
        {
            tracing::warn!(
                module = "assistant",
                "task={} the assistant's folder: {e}",
                task.id
            );
        }
        Ok(task)
    }

    /// Sends the user's message to the assistant (starting its agent or steering it); a message settles its open
    /// questions.
    pub async fn send(&self, profile: &str, text: &str, here: bool) -> Result<Task, Fail> {
        let task = self.get(profile, here).await?;
        self.sender()?.user(&task.id, text).await
    }

    /// The profile's assistant is on this host: `Conflict` when it runs on another (and this one has none).
    pub fn here(&self, profile: &str) -> Result<Option<Task>, Fail> {
        let p = self.profile_of(profile)?;
        // One this host has is its own, whatever its profile says now.
        let there = self.find(profile)?;
        if there.is_none()
            && let Some(elsewhere) = self.host_elsewhere(&p)
        {
            return Err(Fail::Error(RpcError::Conflict {
                reason: ConflictReason::InUse,
                detail: format!(
                    "{}'s assistant runs on another host ({elsewhere}): its memory is there",
                    p.name
                ),
            }));
        }
        Ok(there)
    }

    /// The assistant and its workspace, made ready (checked, seeded, with history).
    pub async fn open(&self, profile: &str) -> Result<Opened, Fail> {
        let task = match self.here(profile)? {
            Some(t) => t,
            None => self.get(profile, false).await?,
        };
        let dir = self.memory.checked(&task)?;
        self.memory.ensure(&dir).await?;
        Ok(Opened { task, dir })
    }

    pub async fn memory_overview(&self, profile: &str) -> Result<MemoryOverview, Fail> {
        let o = self.open(profile).await?;
        Ok(self.memory.overview(&o.task.id, &o.dir))
    }

    pub async fn memory_file(
        &self,
        profile: &str,
        path: &str,
        rev: Option<&str>,
    ) -> Result<MemoryFileContent, Fail> {
        let o = self.open(profile).await?;
        self.memory.read(&o.dir, path, rev).await
    }

    pub async fn write_memory_file(
        &self,
        profile: &str,
        path: &str,
        content: &str,
        expected: Option<String>,
        force: bool,
    ) -> Result<MemoryWrite, Fail> {
        let o = self.open(profile).await?;
        self.memory
            .write(&o.dir, path, content, expected, force)
            .await
    }

    pub async fn memory_history(
        &self,
        profile: &str,
        path: Option<&str>,
    ) -> Result<Vec<MemoryCommit>, Fail> {
        let o = self.open(profile).await?;
        self.memory.history(&o.dir, path).await
    }

    pub async fn memory_diff(
        &self,
        profile: &str,
        rev: &str,
        path: Option<&str>,
    ) -> Result<MemoryDiff, Fail> {
        let o = self.open(profile).await?;
        self.memory.diff(&o.dir, rev, path).await
    }

    pub async fn restore_memory(
        &self,
        profile: &str,
        path: &str,
        rev: &str,
    ) -> Result<MemoryWrite, Fail> {
        let o = self.open(profile).await?;
        self.memory.restore(&o.dir, path, rev).await
    }

    /// Sends another assistant's answer to the import prompt to the assistant, as data, to fold into its memory.
    pub async fn import_memory(&self, profile: &str, text: &str) -> Result<Task, Fail> {
        if text.trim().is_empty() {
            return Err(Fail::Error(RpcError::invalid(
                "text",
                "paste what the other assistant answered",
            )));
        }
        if text.len() > MAX_IMPORT {
            return Err(Fail::Error(RpcError::invalid(
                "text",
                format!(
                    "that's more than {} characters: paste the most useful part",
                    huntaway_prompts::texts::memory::format_number(MAX_IMPORT as i64)
                ),
            )));
        }
        self.open(profile).await?;
        self.send(profile, &import_message(text), false).await
    }

    /// The assistant whose workspace a run of `task` works in: the assistant itself, and a routine thread's assistant
    /// (its parent, in the same folder). None for other threads; `Unavailable` for a routine whose assistant or
    /// workspace is gone.
    pub fn whose_workspace(&self, task: &Task) -> Result<Option<Task>, Fail> {
        if task.kind != TaskKind::Task {
            return Ok(None);
        }
        if task.task_type == Some(TaskType::Assistant) {
            return Ok(Some(task.clone()));
        }
        if task.task_type != Some(TaskType::Routine) {
            return Ok(None);
        }
        let parent = match &task.parent_id {
            Some(p) => self.db.read(|c| huntaway_board::tasks::repo::get(c, p))?,
            None => None,
        };
        match parent {
            Some(p) if is_assistant(&p) && p.work_dir == task.work_dir => Ok(Some(p)),
            _ => Err(unavailable(
                "assistant workspace",
                "this routine thread's assistant, or its workspace, is gone",
            )),
        }
    }

    pub fn task(&self, id: &str) -> Result<Option<Task>, Fail> {
        self.db.read(|c| huntaway_board::tasks::repo::get(c, id))
    }
}

/// The profile's assistant in this transaction or read.
fn find_in(c: &rusqlite::Connection, profile: &str) -> Result<Option<Task>, Fail> {
    let id: Option<String> = c
        .query_row(
            "SELECT id FROM tasks WHERE profile_id = ?1 AND kind = 'task' AND task_type = 'assistant' ORDER BY rowid LIMIT 1",
            [profile],
            |r| r.get(0),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            e => Err(e),
        })?;
    match id {
        Some(id) => huntaway_board::tasks::repo::get(c, &id),
        None => Ok(None),
    }
}

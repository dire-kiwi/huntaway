//! A task's documents (`docs/TaskDocuments.ts`; docs/plan/06-server.md, Documents and docs): a task's labels each
//! asked its agent for a document besides its other work, an HTML page (a plan or an artifact) or a Mermaid diagram,
//! written to a file in the task's own folder (`<data>/documents/<task>`). The board keeps each version in the
//! `documents` table and shows it in a tab of the task (`tasks.document`).
//!
//! A version follows the file while the agent's turn goes on ([`TaskDocuments::follow`]) and is closed when the turn
//! ends ([`TaskDocuments::turn_ended`]): the next change starts a new version. HE-122: a label's document is published
//! with the docs server now, so the runs no longer keep the files (nothing calls `follow` or `turn_ended` on a run's
//! turns); the documents older tasks have stay as they were, to read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Local, Utc};
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{DocumentLabel, Task, TaskKind};
use huntaway_protocol::rpc::task_documents::{DocumentVersion, TaskDocument, TaskDocumentLabel};
use huntaway_protocol::thread::NoticeLevel;
use huntaway_store::columns::timestamp;
use huntaway_store::rows::document::{self, DocumentRow, VersionRow};
use huntaway_threads::threads::Threads;

/// A bigger file isn't kept, so a runaway agent can't fill the database.
pub const MAX_SIZE: u64 = 5 << 20;

/// The file a task with each label writes its document to, in its folder.
pub fn document_file(label: DocumentLabel) -> &'static str {
    match label {
        DocumentLabel::Plan => "plan.html",
        DocumentLabel::Artifact => "artifact.html",
        DocumentLabel::Diagram => "diagram.mmd",
    }
}

/// The task's labels that ask for a document, in the order the task shows them.
pub fn labels_of(task: &Task) -> Vec<DocumentLabel> {
    if task.kind != TaskKind::Task {
        return vec![];
    }
    DocumentLabel::ALL
        .into_iter()
        .filter(|l| task.labels.contains(l))
        .collect()
}

/// The host's date (`YYYY-MM-DD`, in its time zone) at `at`.
pub fn local_day(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format("%Y-%m-%d").to_string()
}

pub(crate) fn day_of(text: &str) -> Option<String> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| local_day(t.with_timezone(&Utc)))
}

/// A version as `tasks.document` lists it.
pub(crate) fn listed_version(v: VersionRow) -> DocumentVersion {
    DocumentVersion {
        version: v.version,
        open: v.open,
        created_at: v.created_at,
        updated_at: v.updated_at,
        size: v.size,
    }
}

/// A file kept as a document. `daily`: a change goes into the day's version (one made today, in the host's zone).
#[derive(Debug, Clone, Copy, Default)]
pub struct KeepOptions {
    pub end_of_turn: bool,
    pub daily: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DocumentError {
    TaskNotFound(String),
    VersionNotFound { id: String, version: i64 },
    Defect(String),
}

impl From<rusqlite::Error> for DocumentError {
    fn from(e: rusqlite::Error) -> Self {
        DocumentError::Defect(e.to_string())
    }
}

impl From<huntaway_store::Error> for DocumentError {
    fn from(e: huntaway_store::Error) -> Self {
        DocumentError::Defect(e.to_string())
    }
}

impl From<huntaway_board::Fail> for DocumentError {
    fn from(e: huntaway_board::Fail) -> Self {
        DocumentError::Defect(format!("{e:?}"))
    }
}

/// The time now (a test's clock in tests).
pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

pub struct TaskDocuments {
    db: Arc<Db>,
    threads: Arc<Threads>,
    root: PathBuf,
    /// The size and modification time each file had when last looked at, by `<task>\0<label>`.
    seen: Mutex<HashMap<String, String>>,
    /// One keep at a time: a turn's end can't interleave with a follow.
    one: Mutex<()>,
    clock: Clock,
}

impl TaskDocuments {
    pub fn new(db: Arc<Db>, threads: Arc<Threads>, data_root: impl Into<PathBuf>) -> TaskDocuments {
        TaskDocuments {
            db,
            threads,
            root: data_root.into(),
            seen: Mutex::new(HashMap::new()),
            one: Mutex::new(()),
            clock: Arc::new(Utc::now),
        }
    }

    /// With another clock (a test's).
    pub fn with_clock(mut self, clock: Clock) -> TaskDocuments {
        self.clock = clock;
        self
    }

    /// The task's own folder, which holds its documents.
    pub fn folder(&self, task: &str) -> PathBuf {
        self.root.join("documents").join(task)
    }

    fn task(&self, id: &str) -> Result<Option<Task>, DocumentError> {
        Ok(self.db.read(|c| huntaway_board::tasks::repo::get(c, id))?)
    }

    /// Keep the document `label` from `file` if it changed: whether it did.
    fn keep_one(&self, task: &str, label: &str, file: &Path, options: KeepOptions) -> bool {
        let meta = std::fs::metadata(file).ok();
        let size = meta.as_ref().map(|m| m.len());
        let modified: Option<DateTime<Utc>> = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .map(DateTime::<Utc>::from);
        let stamp = meta.as_ref().map(|m| {
            let ms = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis().to_string())
                .unwrap_or_default();
            format!("{}:{ms}", m.len())
        });
        let key = format!("{task}\u{0}{label}");
        let before = {
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            match &stamp {
                None => seen.remove(&key),
                Some(s) => seen.insert(key, s.clone()),
            }
        };
        if stamp.is_some() && before == stamp && !options.end_of_turn {
            return false;
        }
        let mut content: Option<String> = None;
        match size {
            Some(size) if size > MAX_SIZE => {
                if options.end_of_turn {
                    let name = file
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let text = format!(
                        "{name} is over {} MB, so this version isn't kept",
                        MAX_SIZE >> 20
                    );
                    let _ = self.threads.notice(task, NoticeLevel::Warning, &text, None);
                }
            }
            Some(_) => {
                content = std::fs::read(file).ok().map(|b| {
                    let s = String::from_utf8_lossy(&b).into_owned();
                    s.strip_prefix('\u{feff}').map(str::to_owned).unwrap_or(s)
                })
            }
            None => {}
        }
        let Some(text) = content else { return false };
        let now = (self.clock)();
        let at = timestamp(now);
        let today = local_day(now);
        let done = self.db.tx(|tx| -> Result<bool, DocumentError> {
            if huntaway_store::rows::task::get(tx, task)?.is_none() {
                return Ok(false);
            }
            let latest = document::latest(tx, task, label)?;
            let open = latest.as_ref().is_some_and(|l| {
                l.open || (options.daily && day_of(&l.created_at).as_deref() == Some(&today))
            });
            let written_today = options.daily && modified.is_some_and(|m| local_day(m) == today);
            if let Some(l) = &latest
                && l.content == text
                && (open || !written_today)
            {
                return Ok(false);
            }
            match &latest {
                Some(l) if open => {
                    document::update(tx, task, label, l.version, &text, !options.end_of_turn, &at)?
                }
                _ => document::insert(
                    tx,
                    &DocumentRow {
                        task_id: task.into(),
                        label: label.into(),
                        version: latest.as_ref().map_or(1, |l| l.version + 1),
                        content: text.clone(),
                        open: !options.end_of_turn,
                        created_at: at.clone(),
                        updated_at: at.clone(),
                    },
                )?,
            }
            Ok(true)
        });
        match done {
            Ok(changed) => changed,
            Err(e) => {
                tracing::error!(module = "docs", "task={task} keeping {label}: {e:?}");
                false
            }
        }
    }

    /// Closes the task's open versions (`label`'s only, if given): the next change starts a new one.
    pub(crate) fn close(&self, task: &str, label: Option<&str>) {
        let done = self
            .db
            .tx(|tx| -> Result<(), DocumentError> { Ok(document::close(tx, task, label)?) });
        if let Err(e) = done {
            tracing::error!(module = "docs", "task={task} closing its versions: {e:?}");
        }
    }

    /// The task's `document_at`, now, published.
    pub(crate) fn touched(&self, task: &str) {
        let at = timestamp((self.clock)());
        let done = self.db.tx(|tx| -> Result<(), DocumentError> {
            tx.execute(
                "UPDATE tasks SET document_at = ?2, updated_at = ?2 WHERE id = ?1",
                rusqlite::params![task, at],
            )?;
            if let Some(t) = huntaway_board::tasks::repo::get(tx, task)?
                && let Ok(v) = serde_json::to_value(&t)
            {
                tx.emit("task", [("task".to_owned(), v)]);
            }
            Ok(())
        });
        if let Err(e) = done {
            tracing::error!(module = "docs", "task={task} its document_at: {e:?}");
        }
    }

    fn keep(&self, task: &str, end_of_turn: bool) {
        let _one = self.one.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(Some(t)) = self.task(task) else { return };
        let mut changed = false;
        for label in labels_of(&t) {
            let file = self.folder(task).join(document_file(label));
            changed |= self.keep_one(
                task,
                label.as_str(),
                &file,
                KeepOptions {
                    end_of_turn,
                    daily: false,
                },
            );
        }
        // A label taken off during the turn leaves its version as it was, closed.
        if end_of_turn {
            self.close(task, None);
        }
        if changed {
            self.touched(task);
        }
    }

    /// During a turn, after a tool call: keep the task's documents that the agent changed.
    pub fn follow(&self, task: &str) {
        self.keep(task, false)
    }

    /// At the end of a turn (or of the run): keep the documents that changed, and close their versions.
    pub fn turn_ended(&self, task: &str) {
        self.keep(task, true)
    }

    /// Keep `file` as the task's document `label` if it changed (whether it did), without the task's `document_at`:
    /// for a document that isn't a label's (the assistant's brief, 6.7, `daily`).
    pub fn keep_file(&self, task: &str, label: &str, file: &Path, options: KeepOptions) -> bool {
        let _one = self.one.lock().unwrap_or_else(|e| e.into_inner());
        self.keep_one(task, label, file, options)
    }

    /// A version of the task's document for `label` (its first label's unless given; the latest version unless
    /// given), and the list of its versions.
    pub fn get(
        &self,
        id: &str,
        asked: Option<DocumentLabel>,
        asked_version: Option<i64>,
    ) -> Result<TaskDocument, DocumentError> {
        let task = self
            .task(id)?
            .ok_or_else(|| DocumentError::TaskNotFound(id.into()))?;
        let label = asked
            .or_else(|| labels_of(&task).first().copied())
            .unwrap_or(DocumentLabel::Plan);
        let (versions, content, version) = self.db.read(|c| -> Result<_, DocumentError> {
            let versions = document::versions(c, id, label.as_str())?;
            let version = asked_version.or(versions.last().map(|v| v.version));
            let content = match version {
                Some(v) => document::content(c, id, label.as_str(), v)?,
                None => None,
            };
            Ok((versions, content, version))
        })?;
        if let Some(v) = asked_version
            && content.is_none()
        {
            return Err(DocumentError::VersionNotFound {
                id: id.into(),
                version: v,
            });
        }
        Ok(TaskDocument {
            label: TaskDocumentLabel::parse(label.as_str()).unwrap_or(TaskDocumentLabel::Plan),
            file: Some(
                self.folder(id)
                    .join(document_file(label))
                    .display()
                    .to_string(),
            ),
            versions: versions.into_iter().map(listed_version).collect(),
            version: if content.is_none() { None } else { version },
            content,
            items: None,
        })
    }

    /// A deleted task's folder goes (its versions went with its row).
    pub fn removed(&self, task: &str) {
        let prefix = format!("{task}\u{0}");
        self.seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|k, _| !k.starts_with(&prefix));
        let folder = self.folder(task);
        if let Err(e) = std::fs::remove_dir_all(&folder)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                module = "docs",
                "task={task} removing the task's document folder failed: {e}"
            );
        }
    }

    /// The folders of tasks that are gone (a deleted project's), removed.
    pub fn sweep(&self) {
        let Ok(rd) = std::fs::read_dir(self.root.join("documents")) else {
            return;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let exists = self
                .db
                .read(|c| huntaway_store::rows::task::get(c, &name))
                .map(|t| t.is_some())
                .unwrap_or(true);
            if !exists {
                self.removed(&name);
            }
        }
    }
}

#[cfg(test)]
mod tests;

//! The assistant's memory (apps/server/src/assistant/Memory.ts; docs/plan/06-server.md, Assistant): files in its
//! workspace (`assistants/<task id>` in the data folder) that the board loads into each run's instructions:
//!
//! - `USER.md`: who the user is and their preferences; `MEMORY.md`: lasting facts and decisions;
//! - `memory/YYYY-MM-DD.md`: a log for each day, in the host's time zone;
//! - `memory/<topic>.md` with `keywords` in its frontmatter: notes by topic (HE-36), listed, not loaded.
//!
//! The workspace's history is a git repository beside it (`assistants/<task id>.git`), not in it, so the assistant
//! can't set the config, hooks or filters the board's git runs with. The board commits after each of the assistant's
//! turns that changed it (as the assistant) and when the user edits a file from the Memory tab (as the user). The
//! workspace's folders are real ones, never symlinks, and its git work is under a lock per workspace
//! (`LockKey::Workspace(dir)`).
//!
//! A later run of a conversation is told its memory before its message when it changed since the conversation was
//! last told it (HE-25); what each conversation was told is kept in memory, so a restart tells it all once.

pub mod notes;
pub mod text;
pub mod workspace;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use huntaway_board::Fail;
use huntaway_platform::db::Db;
use huntaway_platform::keyed_lock::{KeyedGuard, KeyedLock, LockKey};
use huntaway_prompts::texts::memory::{
    MEMORY_CAP, MEMORY_CAP_BYTES, MEMORY_FILE, MemoryChange, MemoryFacts, MemoryFile, MemoryLog,
    Note, NoteLoaded, USER_FILE, memory as memory_prompt, memory_not_loaded, memory_update,
    notes_before, notes_index,
};
use huntaway_protocol::contracts::{
    MemoryCommit, MemoryDiff, MemoryFileContent, MemoryOverview, MemoryWrite, Task, TaskKind,
    TaskType,
};
use huntaway_protocol::errors::{ConflictReason, RpcError};

use notes::{MAX_NOTES_LOADED, notes_named};
use text::{
    IMPORT_PROMPT, LOG_FORMAT, MAX_FILE, Who, check_rev, day_in, loaded, log_name, memory_file,
    parse_log, same_file, with_weekday,
};
use workspace::{Git, unavailable};

/// What a file write is checked against: what the editor opened (None: that it wasn't there), or nothing (a restore).
enum Seen {
    Opened(Option<String>),
    Any,
}

/// What a conversation was last told of its memory: in which session, when, on which day, and the files as shown.
#[derive(Clone)]
pub struct Told {
    session: Option<String>,
    at: i64,
    day: String,
    files: HashMap<String, MemoryFile>,
    /// The notes' list as shown, and the notes it was shown, by path.
    index: String,
    notes: HashMap<String, MemoryFile>,
}

/// The run a memory is for: its thread, whether it's a compaction, and its message (which may name notes' keywords).
pub struct MemoryRun<'a> {
    pub thread: &'a Task,
    pub compact: bool,
    pub message: Option<&'a str>,
}

/// What a run in an assistant's workspace is told of its memory.
pub struct MemoryForRun {
    /// Last in its instructions.
    pub system: String,
    /// Before its message: what changed since its conversation was last told ("" for nothing).
    pub update: String,
    /// Once its agent has started with them: its conversation was told them (`Memory::mark_told`).
    pub told: Option<(String, Told)>,
}

/// The files a run is told, by path.
fn files_of(t: &MemoryFacts) -> [(String, MemoryFile); 4] {
    [
        (USER_FILE.to_owned(), t.user.clone()),
        (MEMORY_FILE.to_owned(), t.memory.clone()),
        (t.yesterday_log.rel.clone(), t.yesterday_log.file.clone()),
        (t.today_log.rel.clone(), t.today_log.file.clone()),
    ]
}

/// What changed in `now` since `before`: whole lines added at a file's end, or the file as it is now.
pub fn memory_changes(
    before: &HashMap<String, MemoryFile>,
    now: &MemoryFacts,
) -> HashMap<String, MemoryChange> {
    let mut out = HashMap::new();
    for (rel, f) in files_of(now) {
        let was = before.get(&rel);
        if was.is_some_and(|w| same_file(w, &f)) {
            continue;
        }
        let appended = match (was, &f) {
            (
                Some(MemoryFile::Shown {
                    shown: w,
                    cut: false,
                    ..
                }),
                MemoryFile::Shown {
                    shown: n,
                    cut: false,
                    ..
                },
            ) if w.ends_with('\n') && n.starts_with(w.as_str()) => Some(n[w.len()..].to_owned()),
            _ => None,
        };
        let change = match appended {
            Some(added) if !added.trim().is_empty() => MemoryChange::Added { added },
            _ => MemoryChange::Whole { file: f },
        };
        out.insert(rel, change);
    }
    out
}

/// The notes a run is told before its message: those `message` names a keyword of, and those its conversation was
/// told (`had`) that changed since, unless it has them as they are; at most `MAX_NOTES_LOADED`, and the others it
/// names.
pub fn notes_for(
    notes: &[(Note, String)],
    message: &str,
    had: &HashMap<String, MemoryFile>,
) -> (Vec<NoteLoaded>, Vec<Note>) {
    let all: Vec<Note> = notes.iter().map(|(n, _)| n.clone()).collect();
    let named: Vec<String> = notes_named(&all, message)
        .into_iter()
        .map(|n| n.rel.clone())
        .collect();
    let mut due = vec![];
    for (note, body) in notes {
        let file = memory_file(Some(body), false, MEMORY_CAP, MEMORY_CAP_BYTES);
        let is_due = match had.get(&note.rel) {
            Some(was) => !same_file(was, &file),
            None => named.contains(&note.rel),
        };
        if is_due {
            due.push(NoteLoaded {
                note: note.clone(),
                file,
            });
        }
    }
    let more = due
        .iter()
        .skip(MAX_NOTES_LOADED)
        .filter(|n| named.contains(&n.note.rel))
        .map(|n| n.note.clone())
        .collect();
    due.truncate(MAX_NOTES_LOADED);
    (due, more)
}

fn conflict(detail: impl Into<String>) -> Fail {
    Fail::Error(RpcError::Conflict {
        reason: ConflictReason::ChangedMeanwhile,
        detail: detail.into(),
    })
}

fn invalid(field: &str, reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::invalid(field, reason))
}

/// A commit's id, checked.
fn rev(r: &str) -> Result<String, Fail> {
    check_rev(r).map_err(|reason| invalid("rev", reason))
}

/// Steps that belong together, run to their end in a task of their own: a request that goes away (the page left, its
/// socket closed) drops the caller, and steps cut between two of them would leave a repository without its first commit
/// (seen in CI: the assistant opened and left at once), or a user's edit for the next commit to take as the assistant's.
async fn to_its_end<T: Send + 'static>(
    steps: impl Future<Output = Result<T, Fail>> + Send + 'static,
) -> Result<T, Fail> {
    tokio::spawn(steps)
        .await
        .map_err(|e| unavailable("assistant memory", e.to_string()))?
}

/// The lock of a workspace's git work: by its folder's real path, so two spellings of one folder share it.
fn workspace_key(dir: &str) -> LockKey {
    let real = std::fs::canonicalize(dir)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| dir.to_owned());
    LockKey::Workspace(real)
}

/// The time now, in epoch milliseconds (a test gives its own).
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| jiff::Timestamp::now().as_millisecond())
}

pub struct Memory {
    db: Arc<Db>,
    data_root: String,
    locks: Arc<KeyedLock>,
    git: Git,
    zone: jiff::tz::TimeZone,
    clock: Clock,
    told_by: Mutex<HashMap<String, Told>>,
    /// An imported board's assistants keep their workspaces in the old folder, where their sessions ran: the one other
    /// place a workspace may be. Not on a rehearsal, which changes nothing outside its own folder.
    imported_from: Option<String>,
    rehearsal: bool,
    background: Mutex<tokio::task::JoinSet<()>>,
}

impl Memory {
    pub fn new(
        db: Arc<Db>,
        data_root: &std::path::Path,
        locks: Arc<KeyedLock>,
        zone: jiff::tz::TimeZone,
        clock: Clock,
    ) -> Arc<Memory> {
        let data = huntaway_store::datadir::DataDir::at(data_root);
        let imported = huntaway_store::datadir::files::import_record(&data)
            .ok()
            .flatten();
        Arc::new(Memory {
            db,
            data_root: data_root.display().to_string(),
            locks,
            git: Git::default(),
            zone,
            clock,
            told_by: Mutex::new(HashMap::new()),
            imported_from: imported.as_ref().map(|r| r.from.clone()),
            rehearsal: imported.is_some_and(|r| r.rehearsal),
            background: Mutex::new(tokio::task::JoinSet::new()),
        })
    }

    /// The host's date now (`YYYY-MM-DD`), in its time zone.
    pub fn today(&self) -> String {
        day_in((self.clock)(), &self.zone)
    }

    pub fn now(&self) -> i64 {
        (self.clock)()
    }

    /// The assistant's workspace, made if it isn't there, once it's checked to be its own (real folders, no symlinks).
    pub fn checked(&self, assistant: &Task) -> Result<String, Fail> {
        if assistant.kind != TaskKind::Task || assistant.task_type != Some(TaskType::Assistant) {
            return Err(unavailable(
                "assistant workspace",
                format!("{} isn't an assistant", assistant.id),
            ));
        }
        let own = format!("assistants/{}", assistant.id);
        let work_dir = assistant.work_dir.as_deref();
        let in_old_folder = self
            .imported_from
            .as_ref()
            .is_some_and(|from| work_dir == Some(format!("{from}/{own}").as_str()));
        if in_old_folder && self.rehearsal {
            return Err(unavailable(
                "assistant workspace",
                "the assistant's workspace is in the old board's folder, which a rehearsal leaves alone",
            ));
        }
        if work_dir != Some(own.as_str())
            && work_dir != Some(format!("{}/{own}", self.data_root).as_str())
            && !in_old_folder
        {
            return Err(unavailable(
                "assistant workspace",
                format!(
                    "the assistant's folder isn't its own workspace (\"{}\")",
                    work_dir.unwrap_or("")
                ),
            ));
        }
        // The data folder itself may be a symlink; the folders under it may not.
        let mut dir = if in_old_folder {
            self.imported_from.clone().unwrap_or_default()
        } else {
            self.data_root.clone()
        };
        for part in ["assistants", assistant.id.as_str()] {
            dir = format!("{dir}/{part}");
            workspace::real_dir(&dir)?;
        }
        Ok(dir)
    }

    /// The workspace seeded, with a repository and a first commit if it has none yet.
    pub async fn ensure(&self, dir: &str) -> Result<(), Fail> {
        workspace::seed(dir).map_err(|e| {
            unavailable(
                "assistant memory",
                format!("making the memory files in {dir}: {e}"),
            )
        })?;
        if workspace::is_repo(dir) {
            return Ok(());
        }
        // A symlink or a file there would point git at another repository: left for the user to look at.
        if workspace::lstat(&format!("{dir}.git")).is_some() {
            return Err(unavailable(
                "assistant memory",
                format!("{dir}.git isn't a folder of its own, so the workspace has no history"),
            ));
        }
        let held = self.locks.lock(workspace_key(dir)).await;
        if workspace::is_repo(dir) {
            return Ok(());
        }
        let (git, dir) = (self.git.clone(), dir.to_owned());
        to_its_end(async move {
            let _held = held;
            git.ok(&dir, Who::Assistant, &["init", "-q"], None).await?;
            git.commit_all_locked(&dir, Who::Assistant, Some("Start the assistant's memory"))
                .await?;
            Ok(())
        })
        .await
    }

    /// Writes `content` to `rel` and commits it as the user's, with the workspace's lock `held` until it's done.
    async fn save(
        &self,
        held: KeyedGuard,
        (dir, path, rel): (&str, &str, &str),
        content: &str,
        message: &str,
    ) -> Result<Option<String>, Fail> {
        let git = self.git.clone();
        let [dir, path, rel, content, message] =
            [dir, path, rel, content, message].map(str::to_owned);
        to_its_end(async move {
            let _held = held;
            workspace::write_file(&dir, &path, &rel, &content)?;
            git.commit_file_locked(&dir, Who::User, &rel, &message)
                .await
        })
        .await
    }

    fn last_compaction(&self, task: &str) -> Option<i64> {
        let at: Option<String> = self
            .db
            .read(|c| {
                c.query_row(
                    "SELECT MAX(at) AS at FROM context_stats WHERE task_id = ?1 AND kind = 'compact'",
                    [task],
                    |r| r.get(0),
                )
            })
            .ok()
            .flatten();
        at.and_then(|a| a.parse::<jiff::Timestamp>().ok())
            .map(|t| t.as_millisecond())
    }

    fn pending_rewind(&self, task: &str) -> bool {
        self.db
            .read(|c| huntaway_store::rows::task::get(c, task))
            .ok()
            .flatten()
            .is_some_and(|row| {
                huntaway_git::checkpoints::conversation::pending_rewind(&row).is_some()
            })
    }

    /// What a run in the assistant `assistant`'s workspace is told about its memory, its workspace made ready first (or
    /// why it isn't loaded): `run`'s thread is told before its message what changed since its conversation was last
    /// told, and the notes its message names; a compaction is told nothing before it. None: not a run (its terminal).
    pub async fn for_run(&self, assistant: &Task, run: Option<MemoryRun<'_>>) -> MemoryForRun {
        let dir = match self.checked(assistant) {
            Ok(d) => d,
            Err(e) => {
                let reason = reason_of(&e);
                tracing::warn!(
                    module = "assistant",
                    "task={} the assistant's memory: {reason}",
                    assistant.id
                );
                return MemoryForRun {
                    system: memory_not_loaded(&reason),
                    update: String::new(),
                    told: None,
                };
            }
        };
        if let Err(e) = self.ensure(&dir).await {
            tracing::warn!(
                module = "assistant",
                "task={} setting up the assistant's memory: {}",
                assistant.id,
                reason_of(&e)
            );
        }
        let at = self.now();
        let day = day_in(at, &self.zone);
        let [_, _, y, t] = loaded(&day);
        let read = |rel: &str, tail: bool| {
            memory_file(
                workspace::read_for_prompt(&dir, rel).as_deref(),
                tail,
                MEMORY_CAP,
                MEMORY_CAP_BYTES,
            )
        };
        let notes = workspace::read_notes(&dir);
        let facts = MemoryFacts {
            dir: dir.clone(),
            today: with_weekday(&day),
            user: read(USER_FILE, false),
            memory: read(MEMORY_FILE, false),
            yesterday_log: MemoryLog {
                file: read(&y, true),
                rel: y,
            },
            today_log: MemoryLog {
                file: read(&t, true),
                rel: t,
            },
            notes: notes.iter().map(|(n, _)| n.clone()).collect(),
        };
        let system = memory_prompt(&facts);
        let Some(run) = run.filter(|r| !r.compact) else {
            return MemoryForRun {
                system,
                update: String::new(),
                told: None,
            };
        };
        let thread = run.thread;
        let session = thread.session_id.clone();
        let index = notes_index(&facts.notes);
        let mut update = String::new();
        let mut notes_had: HashMap<String, MemoryFile> = HashMap::new();
        // A new conversation is told them in its instructions; a later run, what its conversation doesn't have.
        if let Some(s) = &session {
            let was = self
                .told_by
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&thread.id)
                .cloned();
            let compacted = self.last_compaction(&thread.id);
            let unsure = match &was {
                None => true,
                Some(w) => {
                    w.session.as_ref().is_some_and(|ws| ws != s)
                        || w.day != day
                        || self.pending_rewind(&thread.id)
                        // A compaction since it was told (in a run after, or later in that run).
                        || compacted.is_some_and(|c| c > w.at)
                }
            };
            match (&was, unsure) {
                (Some(w), false) => {
                    let changes = memory_changes(&w.files, &facts);
                    update = memory_update(&facts, Some(&changes), w.index != index);
                    notes_had = w.notes.clone();
                }
                _ => update = memory_update(&facts, None, false),
            }
        }
        let (loaded_notes, more) = notes_for(&notes, run.message.unwrap_or(""), &notes_had);
        update += &notes_before(&loaded_notes, &more);
        let mut told_notes = notes_had;
        for n in &loaded_notes {
            told_notes.insert(n.note.rel.clone(), n.file.clone());
        }
        let told = Told {
            session,
            at,
            day,
            files: files_of(&facts).into_iter().collect(),
            index,
            notes: told_notes,
        };
        MemoryForRun {
            system,
            update,
            told: Some((thread.id.clone(), told)),
        }
    }

    /// The run's agent started with what it was told.
    pub fn mark_told(&self, thread: String, told: Told) {
        self.told_by
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(thread, told);
    }

    /// Commit everything that changed (tests, and `turn_ended`'s work): the commit, if there was one.
    pub async fn commit_all(&self, dir: &str) -> Result<Option<String>, Fail> {
        if !workspace::is_repo(dir) {
            return Ok(None);
        }
        let _held = self.locks.lock(workspace_key(dir)).await;
        self.git.commit_all_locked(dir, Who::Assistant, None).await
    }

    /// One of the assistant's turns ended (or a run in its workspace did): what changed is committed, in the
    /// background.
    pub fn turn_ended(self: &Arc<Self>, assistant: &Task) {
        let dir = match self.checked(assistant) {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!(
                    module = "assistant",
                    "task={} not committing the assistant's memory: {}",
                    assistant.id,
                    reason_of(&e)
                );
                return;
            }
        };
        let me = self.clone();
        let id = assistant.id.clone();
        let mut set = self.background.lock().unwrap_or_else(|e| e.into_inner());
        // Finished ones are let go.
        while set.try_join_next().is_some() {}
        set.spawn(async move {
            if let Err(e) = me.commit_all(&dir).await {
                tracing::warn!(
                    module = "assistant",
                    "task={id} committing the assistant's memory: {}",
                    reason_of(&e)
                );
            }
        });
    }

    /// Waits for the commits going on in the background (tests).
    pub async fn idle(&self) {
        loop {
            let mut set =
                std::mem::take(&mut *self.background.lock().unwrap_or_else(|e| e.into_inner()));
            if set.is_empty() {
                return;
            }
            while set.join_next().await.is_some() {}
        }
    }

    /// The workspace's files, and how much of each a run is told.
    pub fn overview(&self, task: &str, dir: &str) -> MemoryOverview {
        let day = self.today();
        MemoryOverview {
            task_id: task.to_owned(),
            dir: dir.to_owned(),
            cap: MEMORY_CAP as f64,
            cap_bytes: MEMORY_CAP_BYTES as f64,
            today: log_name(&day),
            history: workspace::is_repo(dir),
            files: workspace::list(dir, &day),
            import_prompt: IMPORT_PROMPT.to_owned(),
        }
    }

    /// The file `rel` as it was in commit `r`.
    async fn at_rev(&self, dir: &str, r: &str, rel: &str) -> Result<String, Fail> {
        let o = self
            .git
            .run(
                dir,
                Who::User,
                &["show", "--no-textconv", &format!("{r}:{rel}")],
                None,
            )
            .await?;
        if !o.ok {
            return Err(Fail::Error(RpcError::not_found(
                "file",
                format!("{rel} in {r}"),
            )));
        }
        Ok(o.stdout)
    }

    pub async fn read(
        &self,
        dir: &str,
        rel: &str,
        at: Option<&str>,
    ) -> Result<MemoryFileContent, Fail> {
        let path = workspace::resolve(dir, rel)?;
        let content = match at {
            Some(a) if !a.is_empty() => self.at_rev(dir, &rev(a)?, rel).await?,
            _ => workspace::read_text(&path, rel)?,
        };
        Ok(MemoryFileContent {
            path: rel.to_owned(),
            content,
            rev: at.filter(|a| !a.is_empty()).map(str::to_owned),
        })
    }

    /// Write `content` to `rel` and commit it as the user's, under the lock from the check to the commit. What the file
    /// says now, if that isn't committed (the assistant's edit since its last turn), is committed first as the
    /// assistant's, so a restore or an overwrite never loses it. One the history leaves out (`.gitignore`) is only
    /// written over when it's what the user saw, forced or not.
    #[allow(clippy::too_many_arguments)]
    async fn put(
        &self,
        dir: &str,
        path: &str,
        rel: &str,
        content: &str,
        seen: Seen,
        force: bool,
        message: &str,
    ) -> Result<Option<String>, Fail> {
        let held = self.locks.lock(workspace_key(dir)).await;
        let now = match workspace::lstat(path) {
            Some(_) => Some(workspace::read_text(path, rel)?),
            None => None,
        };
        let saw_now = matches!(&seen, Seen::Opened(c) if *c == now);
        if !force && matches!(seen, Seen::Opened(_)) && !saw_now {
            return Err(conflict(format!("{rel} changed since you opened it")));
        }
        if let Some(n) = &now
            && n != content
        {
            self.git
                .commit_file_locked(dir, Who::Assistant, rel, &format!("Update {rel}"))
                .await?;
            if workspace::is_repo(dir) && !self.git.in_history(dir, rel).await? && !saw_now {
                return Err(conflict(format!(
                    "{rel} isn't kept in the memory's history (its .gitignore leaves it out), so what it says now couldn't be restored, and that isn't what you opened: load it again first"
                )));
            }
        }
        self.save(held, (dir, path, rel), content, message).await
    }

    pub async fn write(
        &self,
        dir: &str,
        rel: &str,
        content: &str,
        expected: Option<String>,
        force: bool,
    ) -> Result<MemoryWrite, Fail> {
        let path = workspace::resolve(dir, rel)?;
        if content.len() as u64 > MAX_FILE {
            return Err(invalid("content", "that's too big for a memory file"));
        }
        let commit = self
            .put(
                dir,
                &path,
                rel,
                content,
                Seen::Opened(expected),
                force,
                &format!("Edit {rel}"),
            )
            .await?;
        Ok(MemoryWrite {
            path: rel.to_owned(),
            content: content.to_owned(),
            commit,
        })
    }

    pub async fn history(&self, dir: &str, rel: Option<&str>) -> Result<Vec<MemoryCommit>, Fail> {
        let mut args = vec![
            "log",
            "-n",
            "200",
            "--no-textconv",
            "--no-ext-diff",
            LOG_FORMAT,
            "--name-only",
        ];
        if let Some(r) = rel.filter(|r| !r.is_empty()) {
            workspace::resolve(dir, r)?;
            args.extend(["--follow", "--", r]);
        }
        let o = self.git.run(dir, Who::User, &args, None).await?;
        // A repository with no commits yet has no history.
        Ok(parse_log(if o.ok { &o.stdout } else { "" }))
    }

    pub async fn diff(&self, dir: &str, r: &str, rel: Option<&str>) -> Result<MemoryDiff, Fail> {
        let checked = rev(r)?;
        let mut args = vec![
            "show",
            "--format=",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            checked.as_str(),
        ];
        if let Some(r) = rel.filter(|r| !r.is_empty()) {
            workspace::resolve(dir, r)?;
            args.extend(["--", r]);
        }
        let o = self.git.run(dir, Who::User, &args, None).await?;
        if !o.ok {
            return Err(Fail::Error(RpcError::not_found("commit", checked)));
        }
        Ok(MemoryDiff {
            rev: checked,
            diff: o.stdout,
        })
    }

    pub async fn restore(&self, dir: &str, rel: &str, r: &str) -> Result<MemoryWrite, Fail> {
        let path = workspace::resolve(dir, rel)?;
        let checked = rev(r)?;
        let content = self.at_rev(dir, &checked, rel).await?;
        let short: String = checked.chars().take(7).collect();
        let commit = self
            .put(
                dir,
                &path,
                rel,
                &content,
                Seen::Any,
                true,
                &format!("Restore {rel} as it was in {short}"),
            )
            .await?;
        Ok(MemoryWrite {
            path: rel.to_owned(),
            content,
            commit,
        })
    }

    /// Changes file `rel` with `edit` (given what it says now, "" if it isn't there) and commits it as the user's,
    /// under the workspace's lock from the read to the commit. What it says now is committed first, as the
    /// assistant's.
    pub async fn change(
        &self,
        dir: &str,
        rel: &str,
        message: &str,
        edit: impl FnOnce(&str) -> String,
    ) -> Result<(String, Option<String>), Fail> {
        let path = workspace::resolve(dir, rel)?;
        let held = self.locks.lock(workspace_key(dir)).await;
        let now = match workspace::lstat(&path) {
            Some(_) => Some(workspace::read_text(&path, rel)?),
            None => None,
        };
        if now.is_some() {
            self.git
                .commit_file_locked(dir, Who::Assistant, rel, &format!("Update {rel}"))
                .await?;
        }
        let content = edit(now.as_deref().unwrap_or(""));
        let commit = self
            .save(held, (dir, &path, rel), &content, message)
            .await?;
        Ok((content, commit))
    }
}

/// A failure's reason, as a log line says it.
pub fn reason_of(e: &Fail) -> String {
    match e {
        Fail::Error(RpcError::Unavailable { reason, .. }) => reason.clone(),
        Fail::Error(RpcError::Invalid { reason, .. }) => reason.clone(),
        Fail::Error(RpcError::Conflict { detail, .. }) => detail.clone(),
        Fail::Error(RpcError::NotFound { what, id }) => format!("no {what} {id}"),
        Fail::Error(other) => format!("{other:?}"),
        Fail::Defect(d) => d.clone(),
    }
}

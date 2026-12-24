//! An assistant's memory: the files its runs are told, its conversations told what changed since, and their history.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Deserialize;

use super::notes::{self, MAX_LOADED};
use super::text::*;
use super::workspace::{Workspace, lstat, read_text, real_dir};
use crate::agents::context;
use crate::app::{App, Inner};
use crate::automations::zone;
use crate::contract::types::*;
use crate::error::{Res, conflict, invalid, not_found, unavailable};
use crate::platform::json;
use crate::platform::lock::{Lock, held};
use crate::platform::time;
use crate::prompts::memory::*;
use crate::warn;

/// What a conversation has been told, and when.
#[derive(Clone, Debug)]
struct Told {
    session: Option<String>,
    at: i64,
    day: String,
    files: HashMap<String, MemoryFile>,
    index: String,
    notes: HashMap<String, MemoryFile>,
}

/// What threads have been told of their memory, while the server runs.
#[derive(Default)]
pub struct State(Mutex<HashMap<String, Told>>);

/// What a run says of the memory.
#[derive(Default)]
pub struct ForRun {
    pub system: String,
    pub update: String,
    told: Option<(String, Told)>,
}
impl ForRun {
    /// The run started: its thread knows this from now on.
    pub fn remember(self, app: &Inner) {
        if let Some((thread, told)) = self.told {
            held(&app.memory.0).insert(thread, told);
        }
    }
}

pub fn today(app: &Inner) -> String {
    jiff::Timestamp::from_millisecond(time::now_ms()).unwrap_or_default().to_zoned(zone(app)).date().to_string()
}

/// Where the board's data was imported from, whose folders its assistants may be in still.
fn imported_from(app: &Inner) -> Option<String> {
    #[derive(Deserialize)]
    struct Imported {
        from: String,
    }
    let text = std::fs::read_to_string(app.dir.file("import.json")).ok()?;
    json::from_str::<Imported>(&text).ok().map(|i| i.from)
}
/// The assistant's folder, when it is its own.
pub fn checked(app: &Inner, assistant: &Task) -> Res<String> {
    let refuse = |why: String| Err(unavailable("assistant workspace", why));
    if assistant.kind != TaskKind::Task || assistant.task_type != Some(TaskType::Assistant) {
        return refuse(format!("{} isn't an assistant", assistant.id));
    }
    let own = super::work_dir_of(&assistant.id);
    let dir = assistant.work_dir.as_deref().unwrap_or_default();
    let root = app.dir.text();
    let base = if dir == own || dir == format!("{root}/{own}") {
        root
    } else if let Some(from) = imported_from(app).filter(|from| dir == format!("{from}/{own}")) {
        from
    } else {
        return refuse(format!("the assistant's folder isn't its own workspace (\"{dir}\")"));
    };
    real_dir(&format!("{base}/assistants"))?;
    let dir = format!("{base}/{own}");
    real_dir(&dir)?;
    Ok(dir)
}
/// Makes its files and their history, apart from what is there.
pub async fn ensure(app: &Inner, dir: &str) -> Res<()> {
    let ws = Workspace(dir);
    ws.seed()?;
    if ws.is_repo() {
        return Ok(());
    }
    if lstat(&ws.git_dir()).is_some() {
        return Err(unavailable("assistant memory", format!("{dir}.git isn't a folder of its own, so the workspace has no history")));
    }
    let _held = app.lock(Lock::Workspace, dir).await;
    if ws.is_repo() {
        return Ok(());
    }
    ws.git_ok(Who::Assistant, &["init", "-q"], None).await?;
    ws.commit_all(Who::Assistant, Some("Start the assistant's memory")).await.map(drop)
}

/// What changed in the files since they were told: the lines added at a file's end, else the file.
fn changes(before: &HashMap<String, MemoryFile>, now: &MemoryFacts) -> HashMap<String, MemoryChange> {
    let mut out = HashMap::new();
    for (rel, file) in &now.files {
        let was = before.get(rel);
        if was == Some(file) {
            continue;
        }
        let added = match (was, file) {
            (Some(MemoryFile::Shown { shown: was, cut: false, .. }), MemoryFile::Shown { shown, cut: false, .. }) if was.ends_with('\n') => {
                shown.strip_prefix(&**was).filter(|a| !a.trim().is_empty())
            }
            _ => None,
        };
        out.insert(rel.clone(), added.map_or_else(|| MemoryChange::Whole(file.clone()), |a| MemoryChange::Added(a.into())));
    }
    out
}
/// The notes that a message names, or that changed since the conversation had them; and those over the limit.
fn notes_for(all: &[(Note, String)], message: &str, had: &HashMap<String, MemoryFile>) -> (Vec<NoteLoaded>, Vec<Note>) {
    let mut due = vec![];
    for (note, body) in all {
        let file = memory_file(Some(body), false, MEMORY_CAP, MEMORY_CAP_BYTES);
        let is_named = notes::names(note, message);
        if had.get(&note.rel).map_or(is_named, |was| *was != file) {
            due.push((is_named, NoteLoaded { note: note.clone(), file }));
        }
    }
    let over = due.split_off(due.len().min(MAX_LOADED));
    (due.into_iter().map(|(_, n)| n).collect(), over.into_iter().filter(|(is_named, _)| *is_named).map(|(_, n)| n.note).collect())
}

/// What a run of a thread in the assistant's workspace is told; `message` is none for one that compacts.
pub async fn for_run(app: &Inner, assistant: &Task, thread: &Task, message: Option<&str>) -> Res<ForRun> {
    let dir = match checked(app, assistant) {
        Ok(dir) => dir,
        Err(e) => {
            warn!("assistant", "task={} the assistant's memory: {e}", assistant.id);
            return Ok(ForRun { system: memory_not_loaded(&e.text()), ..ForRun::default() });
        }
    };
    if let Err(e) = ensure(app, &dir).await {
        warn!("assistant", "task={} setting up the assistant's memory: {e}", assistant.id);
    }
    let (at, day, ws) = (time::now_ms(), today(app), Workspace(&dir));
    let mut n = 0;
    let files = loaded(&day).map(|rel| {
        n += 1;
        let file = memory_file(ws.read_for_prompt(&rel).as_deref(), n > 2, MEMORY_CAP, MEMORY_CAP_BYTES);
        (rel, file)
    });
    let notes = ws.read_notes();
    let facts = MemoryFacts { dir: dir.clone(), today: with_weekday(&day), files, notes: notes.iter().map(|(n, _)| n.clone()).collect() };
    let system = memory(&facts);
    let Some(message) = message else { return Ok(ForRun { system, ..ForRun::default() }) };

    let index = notes_index(&facts.notes);
    let (mut update, mut had) = (String::new(), HashMap::new());
    if let Some(session) = &thread.session_id {
        let compacted = app.read(|t| context::last_compaction(t, &thread.id))?.and_then(|at| time::parse(&at));
        let rewinds = thread.rewind.as_ref().is_some_and(|r| r.session == *session);
        let is_sure = |was: &Told| was.session.as_ref().is_none_or(|s| s == session) && was.day == day && !rewinds && compacted.is_none_or(|c| c <= was.at);
        let was = held(&app.memory.0).get(&thread.id).filter(|was| is_sure(was)).cloned();
        update = match &was {
            Some(was) => memory_update(&facts, Some(&changes(&was.files, &facts)), was.index != index),
            None => memory_update(&facts, None, false),
        };
        had = was.map(|w| w.notes).unwrap_or_default();
    }
    let (loaded, more) = notes_for(&notes, message, &had);
    update.push_str(&notes_before(&loaded, &more));
    had.extend(loaded.into_iter().map(|n| (n.note.rel, n.file)));
    let told = Told { session: thread.session_id.clone(), at, day, files: facts.files.into_iter().collect(), index, notes: had };
    Ok(ForRun { system, update, told: Some((thread.id.clone(), told)) })
}

pub async fn commit_all(app: &Inner, dir: &str) -> Res<Option<String>> {
    if !Workspace(dir).is_repo() {
        return Ok(None);
    }
    let _held = app.lock(Lock::Workspace, dir).await;
    Workspace(dir).commit_all(Who::Assistant, None).await
}
/// Keeps what a turn changed in the history, on its own.
pub fn turn_ended(app: &App, assistant: &Task) {
    let (app, assistant) = (app.clone(), assistant.clone());
    tokio::spawn(async move {
        let done = match checked(&app, &assistant) {
            Ok(dir) => commit_all(&app, &dir).await.map(drop),
            Err(e) => Err(e),
        };
        if let Err(e) = done {
            warn!("assistant", "task={} committing the assistant's memory: {e}", assistant.id);
        }
    });
}

#[allow(clippy::cast_precision_loss)]
pub fn overview(app: &Inner, task: &str, dir: &str) -> MemoryOverview {
    let day = today(app);
    MemoryOverview {
        task_id: task.into(),
        dir: dir.into(),
        cap: MEMORY_CAP as f64,
        cap_bytes: MEMORY_CAP_BYTES as f64,
        today: log_name(&day),
        history: Workspace(dir).is_repo(),
        files: Workspace(dir).list(&day),
        import_prompt: IMPORT_PROMPT.into(),
    }
}

fn revision(given: &str) -> Res<&str> {
    check_rev(given).map_err(|why| invalid("rev", why))
}
fn given(s: Option<&str>) -> Option<&str> {
    s.filter(|s| !s.is_empty())
}
async fn at_rev(ws: Workspace<'_>, rev: &str, rel: &str) -> Res<String> {
    let out = ws.git(Who::User, &["show", "--no-textconv", &format!("{rev}:{rel}")], None).await?;
    if out.ok() { Ok(out.stdout) } else { Err(not_found("file", &format!("{rel} in {rev}"))) }
}
pub async fn read(dir: &str, rel: &str, rev: Option<&str>) -> Res<MemoryFileContent> {
    let ws = Workspace(dir);
    let path = ws.resolve(rel)?;
    let content = match given(rev) {
        Some(rev) => at_rev(ws, revision(rev)?, rel).await?,
        None => read_text(&path, rel)?,
    };
    Ok(MemoryFileContent { path: rel.into(), content, rev: given(rev).map(str::to_owned) })
}

/// What the user had before them when they saved.
enum Seen<'a> {
    Opened(Option<&'a str>),
    Any,
}
async fn put(app: &Inner, dir: &str, rel: &str, content: &str, seen: Seen<'_>, force: bool, message: &str) -> Res<MemoryWrite> {
    let ws = Workspace(dir);
    let path = ws.resolve(rel)?;
    let _held = app.lock(Lock::Workspace, dir).await;
    let now = lstat(&path).map(|_| read_text(&path, rel)).transpose()?;
    let saw_now = matches!(seen, Seen::Opened(was) if was == now.as_deref());
    if !force && !saw_now && matches!(seen, Seen::Opened(_)) {
        return Err(conflict(ConflictReason::ChangedMeanwhile, format!("{rel} changed since you opened it")));
    }
    if now.is_some_and(|n| n != content) {
        ws.commit_file(Who::Assistant, rel, &format!("Update {rel}")).await?;
        if !saw_now && ws.is_repo() && !ws.is_in_history(rel).await? {
            let why = format!(
                "{rel} isn't kept in the memory's history (its .gitignore leaves it out), so what it says now couldn't be restored, \
                 and that isn't what you opened: load it again first"
            );
            return Err(conflict(ConflictReason::ChangedMeanwhile, why));
        }
    }
    ws.write_file(&path, rel, content)?;
    let commit = ws.commit_file(Who::User, rel, message).await?;
    Ok(MemoryWrite { path: rel.into(), content: content.into(), commit })
}
/// Saves a file; `expected` is what it said when it was opened.
pub async fn write(app: &Inner, dir: &str, rel: &str, content: &str, expected: Option<&str>, force: bool) -> Res<MemoryWrite> {
    Workspace(dir).resolve(rel)?;
    if content.len() as u64 > MAX_FILE {
        return Err(invalid("content", "that's too big for a memory file"));
    }
    put(app, dir, rel, content, Seen::Opened(expected), force, &format!("Edit {rel}")).await
}
pub async fn restore(app: &Inner, dir: &str, rel: &str, rev: &str) -> Res<MemoryWrite> {
    Workspace(dir).resolve(rel)?;
    let rev = revision(rev)?;
    let content = at_rev(Workspace(dir), rev, rel).await?;
    put(app, dir, rel, &content, Seen::Any, true, &format!("Restore {rel} as it was in {}", &rev[..rev.len().min(7)])).await
}
/// Changes a file from what it says now, whatever that is.
pub async fn change(app: &Inner, dir: &str, rel: &str, message: &str, edit: impl FnOnce(&str) -> String) -> Res<(String, Option<String>)> {
    let ws = Workspace(dir);
    let path = ws.resolve(rel)?;
    let _held = app.lock(Lock::Workspace, dir).await;
    let now = lstat(&path).map(|_| read_text(&path, rel)).transpose()?;
    if now.is_some() {
        ws.commit_file(Who::Assistant, rel, &format!("Update {rel}")).await?;
    }
    let content = edit(now.as_deref().unwrap_or_default());
    ws.write_file(&path, rel, &content)?;
    let commit = ws.commit_file(Who::User, rel, message).await?;
    Ok((content, commit))
}

pub async fn history(dir: &str, rel: Option<&str>) -> Res<MemoryHistory> {
    let ws = Workspace(dir);
    let mut args = vec!["log", "-n", "200", "--no-textconv", "--no-ext-diff", LOG_FORMAT, "--name-only"];
    if let Some(rel) = given(rel) {
        ws.resolve(rel)?;
        args.extend(["--follow", "--", rel]);
    }
    let out = ws.git(Who::User, &args, None).await?;
    Ok(MemoryHistory { commits: if out.ok() { parse_log(&out.stdout) } else { vec![] } })
}
pub async fn diff(dir: &str, rev: &str, rel: Option<&str>) -> Res<MemoryDiff> {
    let (ws, rev) = (Workspace(dir), revision(rev)?);
    let mut args = vec!["show", "--format=", "--no-color", "--no-ext-diff", "--no-textconv", rev];
    if let Some(rel) = given(rel) {
        ws.resolve(rel)?;
        args.extend(["--", rel]);
    }
    let out = ws.git(Who::User, &args, None).await?;
    if out.ok() { Ok(MemoryDiff { rev: rev.into(), diff: out.stdout }) } else { Err(not_found("commit", rev)) }
}

//! The documents an agent writes as files (a plan, a diagram, an assistant's brief), each kept version by version.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::json;

use crate::app::{App, Inner};
use crate::automations::zone;
use crate::contract::types::*;
use crate::error::{Res, not_found};
use crate::platform::db::Tx;
use crate::platform::lock::held;
use crate::platform::row::Rows;
use crate::platform::time;
use crate::tasks::repo::{self, Edit, put};
use crate::{threads, warn};

pub const MAX_SIZE: u64 = 5 << 20;

/// What each file was when it was last read, by its task and label. Held while one is kept: one at a time.
#[derive(Default)]
pub struct State(Mutex<HashMap<(String, String), (u64, i64)>>);

pub fn file_name(label: DocumentLabel) -> &'static str {
    match label {
        DocumentLabel::Plan => "plan.html",
        DocumentLabel::Artifact => "artifact.html",
        DocumentLabel::Diagram => "diagram.mmd",
    }
}
fn labels_of(task: &Task) -> Vec<DocumentLabel> {
    if task.kind == TaskKind::Task { DocumentLabel::ALL.iter().filter(|l| task.labels.contains(l)).copied().collect() } else { vec![] }
}
/// The day of a time, where the host is.
pub fn local_day(app: &Inner, ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms).unwrap_or_default().to_zoned(zone(app)).date().to_string()
}
pub fn day_of(app: &Inner, at: &str) -> String {
    local_day(app, time::parse(at).unwrap_or_default())
}

#[derive(Deserialize)]
struct Latest {
    version: i64,
    content: String,
    open: i64,
    created_at: String,
}
fn latest(c: &Connection, task: &str, label: &str) -> Res<Option<Latest>> {
    c.row("SELECT version, content, open, created_at FROM documents WHERE task_id = ? AND label = ? ORDER BY version DESC LIMIT 1", [task, label])
}
pub fn versions(c: &Connection, task: &str, label: &str) -> Res<Vec<DocumentVersion>> {
    #[derive(Deserialize)]
    struct Row {
        version: i64,
        open: i64,
        created_at: String,
        updated_at: String,
        size: i64,
    }
    let sql = "SELECT version, open, created_at, updated_at, length(content) AS size FROM documents WHERE task_id = ? AND label = ? ORDER BY version";
    let rows: Vec<Row> = c.rows(sql, [task, label])?;
    let version = |r: Row| DocumentVersion { version: r.version, open: r.open == 1, created_at: r.created_at, updated_at: r.updated_at, size: r.size };
    Ok(rows.into_iter().map(version).collect())
}
pub fn content(c: &Connection, task: &str, label: &str, version: i64) -> Res<Option<String>> {
    c.one("SELECT content FROM documents WHERE task_id = ? AND label = ? AND version = ?", params![task, label, version])
}

/// How a file is kept: with the end of its writer's turn, and as one version a day.
#[derive(Clone, Copy, Debug, Default)]
pub struct Keep {
    pub end_of_turn: bool,
    pub daily: bool,
}
/// Keeps what a file says now, when it changed, as its open version or a new one. Whether it did.
pub fn keep_file(app: &Inner, task: &str, label: &str, file: &str, how: Keep) -> Res<bool> {
    let mut seen = held(&app.documents.0);
    let key = (task.to_owned(), label.to_owned());
    let Some(meta) = std::fs::metadata(file).ok().filter(std::fs::Metadata::is_file) else {
        seen.remove(&key);
        return Ok(false);
    };
    let modified = meta.modified().ok().and_then(|m| jiff::Timestamp::try_from(m).ok()).map_or(0, jiff::Timestamp::as_millisecond);
    let stamp = (meta.len(), modified);
    if seen.insert(key, stamp) == Some(stamp) && !how.end_of_turn {
        return Ok(false);
    }
    if meta.len() > MAX_SIZE {
        if how.end_of_turn {
            let name = Path::new(file).file_name().unwrap_or_default().to_string_lossy();
            let said = format!("{name} is over {} MB, so this version isn't kept", MAX_SIZE >> 20);
            app.tx(|t| if repo::exists(t, task)? { threads::notice(t, task, "warning", &said).map(drop) } else { Ok(()) })?;
        }
        return Ok(false);
    }
    let Ok(bytes) = std::fs::read(file) else { return Ok(false) };
    let text = String::from_utf8_lossy(&bytes);
    let (at, today) = (time::now(), local_day(app, time::now_ms()));
    app.tx(|t| {
        if !repo::exists(t, task)? {
            return Ok(false);
        }
        let latest = latest(t, task, label)?;
        let open = latest.as_ref().is_some_and(|l| l.open == 1 || (how.daily && day_of(app, &l.created_at) == today));
        let is_todays = how.daily && local_day(app, modified) == today;
        if latest.as_ref().is_some_and(|l| l.content == text) && (open || !is_todays) {
            return Ok(false);
        }
        let stays_open = !how.end_of_turn;
        match latest {
            Some(l) if open => {
                let sql = "UPDATE documents SET content = ?, open = ?, updated_at = ? WHERE task_id = ? AND label = ? AND version = ?";
                t.run(sql, params![text, stays_open, at, task, label, l.version])?;
            }
            latest => {
                let sql = "INSERT INTO documents (task_id, label, version, content, open, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)";
                t.run(sql, params![task, label, latest.map_or(1, |l| l.version + 1), text, stays_open, at])?;
            }
        }
        Ok(true)
    })
}
pub fn close(t: &Tx<'_>, task: &str, label: &str) -> Res<()> {
    t.run("UPDATE documents SET open = 0 WHERE task_id = ? AND label = ? AND open = 1", [task, label]).map(drop)
}
/// Says that a task's document changed.
pub fn touched(t: &Tx<'_>, task: &Task) -> Res<()> {
    let at = time::now();
    let mut edit = Edit::of(task);
    put!(edit.document_at = Some(at.clone()));
    repo::write(t, &task.id, &edit, &at)?;
    repo::told(t, &repo::need(t, &task.id)?);
    Ok(())
}

/// Keeps the documents that a task is labelled with, at the end of a turn.
pub fn turn_ended(app: &Inner, id: &str) -> Res<()> {
    let Some(task) = app.read(|t| repo::get(t, id))? else { return Ok(()) };
    let mut has_changed = false;
    for label in labels_of(&task) {
        let file = app.dir.documents(id).join(file_name(label));
        has_changed |= keep_file(app, id, label.as_str(), &file.to_string_lossy(), Keep { end_of_turn: true, daily: false })?;
    }
    app.tx(|t| {
        labels_of(&task).iter().try_for_each(|l| close(t, id, l.as_str()))?;
        if has_changed { touched(t, &task) } else { Ok(()) }
    })
}

pub fn get(app: &Inner, id: &str, label: Option<DocumentLabel>, asked: Option<i64>) -> Res<TaskDocument> {
    app.read(|t| {
        let task = repo::need(t, id)?;
        let label = label.or_else(|| labels_of(&task).first().copied()).unwrap_or(DocumentLabel::Plan);
        let versions = versions(t, id, label.as_str())?;
        let version = asked.or_else(|| versions.last().map(|v| v.version));
        let content = version.map_or(Ok(None), |v| content(t, id, label.as_str(), v))?;
        if let Some(asked) = asked.filter(|_| content.is_none()) {
            return Err(not_found("version", &asked.to_string()));
        }
        let file = app.dir.documents(id).join(file_name(label)).to_string_lossy().into_owned();
        Ok(TaskDocument {
            label: serde_json::from_value(json!(label))?,
            file: Some(file),
            versions,
            version: version.filter(|_| content.is_some()),
            content,
            items: None,
        })
    })
}

/// Removes a task's folder of documents.
fn removed(app: &Inner, task: &str) {
    held(&app.documents.0).retain(|(of, _), _| of != task);
    if let Err(e) = std::fs::remove_dir_all(app.dir.documents(task))
        && e.kind() != std::io::ErrorKind::NotFound
    {
        warn!("documents", "task={task} removing the task's document folder failed: {e}");
    }
}
fn sweep(app: &Inner) -> Res<()> {
    let folders = std::fs::read_dir(app.dir.file("documents")).into_iter().flatten().flatten();
    for name in folders.filter_map(|e| e.file_name().into_string().ok()) {
        if !app.read(|t| repo::exists(t, &name))? {
            removed(app, &name);
        }
    }
    Ok(())
}
/// Removes the folders of what is deleted, as it is.
pub async fn tidying(app: App) -> Res<()> {
    let mut events = app.events.watch(None).live;
    while let Some(event) = events.recv().await {
        match event["type"].as_str() {
            Some("task_deleted") => removed(&app, event["id"].as_str().unwrap_or("-")),
            Some("project_deleted") => sweep(&app)?,
            _ => {}
        }
    }
    Ok(())
}

//! A profile's assistant, and a project's: a thread that lasts, with a workspace of its own where it keeps its memory.

pub mod brief;
pub mod brief_text;
pub mod check_in;
pub mod connections;
pub mod google;
pub mod google_text;
pub mod memory;
mod notes;
pub mod suggestions;
#[cfg(test)]
mod tests;
pub mod text;
pub mod tracked;
pub mod workspace;

use rusqlite::Connection;
use rusqlite::params;

use crate::app::{App, Inner};
use crate::automations::routines;
use crate::contract::types::*;
use crate::error::{Res, conflict, external, invalid, not_found, unavailable};
use crate::platform::row::Rows;
use crate::platform::text::{some, uuid};
use crate::platform::time;
use crate::prompts::memory::number;
use crate::tasks::repo::{self, Edit, Family, NewRow, put};
use crate::threads::store::Entry;
use crate::{permissions, profiles, projects, warn};

pub fn work_dir_of(task: &str) -> String {
    format!("assistants/{task}")
}

/// Whose assistant: a profile's, or one of its projects'.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    pub profile: String,
    pub project: Option<String>,
}
impl Owner {
    pub fn new(profile: &str, project: Option<&str>) -> Self {
        Self { profile: profile.into(), project: project.map(str::to_owned) }
    }
    pub fn profile(id: &str) -> Self {
        Self::new(id, None)
    }
}

pub fn find(c: &Connection, owner: &Owner) -> Res<Option<Task>> {
    let sql = "SELECT id FROM tasks WHERE profile_id = ? AND kind = 'task' AND task_type = 'assistant' AND assistant_project_id IS ? ORDER BY rowid LIMIT 1";
    let id: Option<String> = c.one(sql, params![owner.profile, owner.project])?;
    id.map_or(Ok(None), |id| repo::get(c, &id))
}

fn project_of(c: &Connection, profile: &str, id: &str) -> Res<Project> {
    let project = projects::repo::get(c, id)?.filter(|p| p.profile_id == profile).ok_or_else(|| not_found("project", id))?;
    if project.archived_at.is_some() {
        return Err(invalid("project_id", format!("{} is archived", project.name)));
    }
    Ok(project)
}
/// The host that the profile's assistant is on, when it isn't this one.
pub fn elsewhere(app: &Inner, p: &Profile) -> Option<String> {
    p.assistant_host.clone().filter(|h| *h != app.identity.host_id)
}

fn make(app: &Inner, profile: &Profile, project: Option<&Project>) -> Res<Task> {
    let owner = Owner::new(&profile.id, project.map(|p| &*p.id));
    app.tx(|t| {
        if let Some(there) = find(t, &owner)? {
            return Ok(there);
        }
        let id = uuid();
        let configs = repo::configs(t, &profile.id, None)?;
        let mut edit = Edit::of(&Task::default());
        put!(edit.title = project.map_or_else(|| "Assistant".into(), |p| format!("{} assistant", p.name)));
        put!(edit.status = Status::Todo);
        put!(edit.use_worktree = false);
        put!(edit.task_type = Some(TaskType::Assistant));
        put!(edit.work_dir = Some(work_dir_of(&id)));
        put!(edit.title_pinned = true);
        put!(edit.claude_config_id = configs.iter().find(|c| Some(*c) == profile.assistant_config_id.as_ref()).or(configs.first()).cloned());
        put!(edit.model = profile.assistant_model.as_deref().and_then(some));
        put!(edit.effort = profile.assistant_effort);
        put!(edit.assistant_project_id = owner.project.clone());
        edit.task.profile_id.clone_from(&profile.id);
        let made = repo::insert(t, &id, &NewRow { family: Family::Assistant, edit, generate_title: false }, &time::now())?;
        repo::told(t, &made);
        Ok(made)
    })
}

/// The assistant, made when it isn't there yet; `local` for here even when the profile's is on another host.
pub async fn get(app: &Inner, owner: &Owner, local: bool) -> Res<Task> {
    let (profile, project, found) = app.read(|t| {
        let profile = profiles::need(t, &owner.profile)?;
        let project = owner.project.as_ref().map(|p| project_of(t, &owner.profile, p)).transpose()?;
        Ok((profile, project, find(t, owner)?))
    })?;
    let task = match found {
        Some(there) => there,
        None => {
            if let Some(host) = elsewhere(app, &profile).filter(|_| !local && project.is_none()) {
                return Err(unavailable("assistant host", format!("{}'s assistant runs on another host ({host})", profile.name)));
            }
            make(app, &profile, project.as_ref())?
        }
    };
    let set_up = match memory::checked(app, &task) {
        Ok(dir) => memory::ensure(app, &dir).await,
        Err(e) => Err(e),
    };
    if let Err(e) = set_up {
        warn!("assistant", "task={} the assistant's folder: {e}", task.id);
    }
    Ok(task)
}
/// The user's message to it, which answers what it asked them.
pub async fn send(app: &App, owner: &Owner, text: &str, local: bool) -> Res<Task> {
    let task = get(app, owner, local).await?;
    permissions::questions::send(app, &task.id, text, false).await
}

/// The assistant that is here, or none when there is none yet; refused when its memory is on another host.
pub fn here(app: &Inner, owner: &Owner) -> Res<Option<Task>> {
    app.read(|t| {
        let (profile, there) = (profiles::need(t, &owner.profile)?, find(t, owner)?);
        match elsewhere(app, &profile).filter(|_| there.is_none() && owner.project.is_none()) {
            Some(host) => Err(conflict(ConflictReason::InUse, format!("{}'s assistant runs on another host ({host}): its memory is there", profile.name))),
            None => Ok(there),
        }
    })
}
/// The assistant with its folder, ready to be read and written.
pub async fn open(app: &Inner, owner: &Owner) -> Res<(Task, String)> {
    let task = match here(app, owner)? {
        Some(there) => there,
        None => get(app, owner, false).await?,
    };
    let dir = memory::checked(app, &task)?;
    memory::ensure(app, &dir).await?;
    Ok((task, dir))
}
pub async fn import_memory(app: &App, owner: &Owner, given: &str) -> Res<Task> {
    if given.trim().is_empty() {
        return Err(invalid("text", "paste what the other assistant answered"));
    }
    if given.len() > text::MAX_IMPORT {
        return Err(invalid("text", format!("that's more than {} characters: paste the most useful part", number(text::MAX_IMPORT))));
    }
    open(app, owner).await?;
    send(app, owner, &text::import_message(given), false).await
}

/// The assistant whose workspace a thread works in: its own, or that of the one whose routine it is.
pub fn whose_workspace(c: &Connection, task: &Task) -> Res<Option<Task>> {
    match task.task_type.filter(|_| task.kind == TaskKind::Task) {
        Some(TaskType::Assistant) => Ok(Some(task.clone())),
        Some(TaskType::Routine) => {
            let parent = task.parent_id.as_ref().map_or(Ok(None), |p| repo::get(c, p))?;
            let is_its = |p: &Task| p.kind == TaskKind::Task && p.task_type == Some(TaskType::Assistant) && p.work_dir == task.work_dir;
            let gone = || unavailable("assistant workspace", "this routine thread's assistant, or its workspace, is gone");
            parent.filter(is_its).map(Some).ok_or_else(gone)
        }
        _ => Ok(None),
    }
}

/// What a run in an assistant's workspace starts with.
pub struct Launch {
    pub cwd: String,
    pub memory: String,
    /// What goes before its message: what changed in its memory, and what its routines reported since its last turn.
    pub preface: String,
    pub started: Started,
}
/// What the conversation has been told once its agent has started.
#[derive(Default)]
pub struct Started {
    memory: memory::ForRun,
    reports: Vec<Entry>,
}
impl Started {
    pub fn remember(self, app: &Inner, task: &str) -> Res<()> {
        self.memory.remember(app);
        if self.reports.is_empty() { Ok(()) } else { app.tx(|t| routines::mark_read(t, task, &self.reports)) }
    }
}
/// None for a thread that isn't an assistant's; `message` is none for a run that compacts.
pub async fn launch(app: &Inner, task: &Task, message: Option<&str>) -> Res<Option<Launch>> {
    let refused = |e: crate::error::Error| external("assistant", format!("the assistant's workspace: {}", e.text()));
    let Some(owner) = app.read(|t| whose_workspace(t, task)).map_err(refused)? else { return Ok(None) };
    let cwd = memory::checked(app, &owner).map_err(refused)?;
    let mut told = memory::for_run(app, &owner, task, message).await?;
    let is_own = task.task_type == Some(TaskType::Assistant) && message.is_some();
    let reports = if is_own { app.read(|t| routines::unread_reports(app, t, &task.id))? } else { None };
    let (said, reports) = reports.unwrap_or_default();
    let memory = std::mem::take(&mut told.system);
    let preface = std::mem::take(&mut told.update) + &said;
    Ok(Some(Launch { cwd, memory, preface, started: Started { memory: told, reports } }))
}

/// An answer of the methods for it, which say what host it is on.
pub fn wire(app: &Inner, task: &Task) -> Res<serde_json::Value> {
    let mut said = serde_json::to_value(task)?;
    said["host_id"] = app.identity.host_id.clone().into();
    Ok(said)
}

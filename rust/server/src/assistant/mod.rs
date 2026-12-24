//! The profile's assistant.

pub mod suggestions;
pub mod tracked;

use rusqlite::Connection;

use crate::app::App;
use crate::contract::types::Task;
use crate::error::Res;
use crate::platform::row::Rows;
use crate::tasks::repo;

pub const NONE_HERE: &str = "the profile has no assistant on this host yet";

pub fn of_profile(c: &Connection, profile: &str) -> Res<Option<Task>> {
    let id: Option<String> =
        c.one("SELECT id FROM tasks WHERE profile_id = ? AND task_type = 'assistant' AND assistant_project_id IS NULL LIMIT 1", [profile])?;
    id.map_or(Ok(None), |id| repo::get(c, &id))
}

/// Its folder, unless something else was put in its place.
pub fn workspace(assistant: &Task) -> Result<String, String> {
    let Some(dir) = &assistant.work_dir else { return Err("the assistant's workspace: it has none".into()) };
    match std::fs::symlink_metadata(dir) {
        Ok(at) if at.is_symlink() => Err(format!("the assistant's workspace: {dir} is a symlink")),
        Ok(at) if at.is_dir() => Ok(dir.clone()),
        _ => Err(format!("the assistant's workspace: {dir} isn't a folder")),
    }
}

/// What a template's `{{google}}` says.
pub async fn google_line(_app: &App, _profile: &str) -> Option<String> {
    None
}

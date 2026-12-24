//! Tasks by how people and agents name them: an id, a key (`HE-12`, `S-3`), or either with its board (`work:HE-12`).

use rusqlite::Connection;

use super::kind::is_assistants;
use super::repo::{self, Family};
use crate::contract::types::{Profile, Task, TaskKind};
use crate::error::{Error, Res, not_found};
use crate::platform::row::Rows;

/// Where an agent may look: its own profile first, and the profiles that let it in.
#[derive(Clone, Debug, Default)]
pub struct Within {
    pub own: Option<String>,
    pub profiles: Option<Vec<String>>,
}

#[derive(Clone, Debug)]
pub enum Found {
    One(Box<Task>),
    None,
    /// It could be any of these.
    Several(Vec<String>),
}

enum Here {
    One(Option<Box<Task>>),
    Several(Vec<String>),
}

fn on_board(c: &Connection, profile: &Profile, key: &str, n: i64, within: &Within) -> Res<Here> {
    let same = |k: &str| k.to_lowercase() == key.to_lowercase();
    let family = if same("G") {
        Some(Family::Group)
    } else if same("S") {
        Some(Family::Scratch)
    } else if same("A") {
        if within.own.as_ref().is_some_and(|own| *own != profile.id) {
            return Ok(Here::One(None));
        }
        Some(Family::Assistant)
    } else {
        None
    };
    if let Some(family) = family {
        return Ok(Here::One(repo::projectless_by_number(c, &profile.id, family, n)?.map(Box::new)));
    }
    let mut here = vec![];
    for project in crate::projects::repo::of_profile(c, &profile.id)? {
        if same(&project.key) || project.former_keys.iter().any(|k| same(k)) {
            here.extend(repo::by_number(c, &project.id, n)?);
        }
    }
    Ok(if here.len() > 1 { Here::Several(here.into_iter().map(|t| t.id).collect()) } else { Here::One(here.pop().map(Box::new)) })
}

pub fn find(c: &Connection, given: &str, within: &Within) -> Res<Found> {
    let mut rest = given.trim();
    let profiles: Vec<Profile> = crate::profiles::all(c)?;
    let mut boards: Vec<&Profile> = profiles.iter().filter(|p| within.profiles.as_ref().is_none_or(|w| w.contains(&p.id))).collect();
    if let Some((name, after)) = rest.split_once(':')
        && let Some(named) = profiles.iter().find(|p| p.name.to_lowercase() == name.to_lowercase() || p.id == name)
    {
        rest = after.trim();
        boards.retain(|b| b.id == named.id);
    }
    let reaches = |t: &Task| {
        let own = |own: &String| t.kind == TaskKind::Task && (!is_assistants(t) || t.profile_id == *own);
        boards.iter().any(|b| b.id == t.profile_id) && within.own.as_ref().is_none_or(own)
    };
    if let Some(task) = repo::get(c, rest)?.filter(reaches) {
        return Ok(Found::One(Box::new(task)));
    }
    let Some((key, n)) = rest.rsplit_once('-').filter(|(key, _)| !key.is_empty()) else { return Ok(Found::None) };
    let Ok(n) = n.parse::<i64>() else { return Ok(Found::None) };
    let mut found: Vec<(&Profile, Box<Task>)> = vec![];
    for board in boards {
        match on_board(c, board, key, n, within)? {
            Here::One(task) => found.extend(task.map(|t| (board, t))),
            Here::Several(ids) => return Ok(Found::Several(ids)),
        }
    }
    if let Some(at) = found.iter().position(|(b, _)| Some(&b.id) == within.own.as_ref()) {
        return Ok(Found::One(found.swap_remove(at).1));
    }
    if found.len() > 1 {
        return Ok(Found::Several(found.iter().map(|(b, _)| format!("{}:{rest}", b.name)).collect()));
    }
    Ok(found.pop().map_or(Found::None, |(_, t)| Found::One(t)))
}

/// The one task that is meant.
pub fn resolve(c: &Connection, given: &str) -> Res<Task> {
    match find(c, given, &Within::default())? {
        Found::One(task) => Ok(*task),
        Found::None | Found::Several(_) => Err::<Task, Error>(not_found("task", given)),
    }
}

/// Whether a project of this id is there.
pub fn has_project(c: &Connection, id: &str) -> Res<bool> {
    Ok(c.count("SELECT COUNT(*) FROM projects WHERE id = ?", [id])? > 0)
}

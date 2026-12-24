//! The boards a caller may use: its own profile's, and those of the profiles that let its agents in. Their projects and
//! tasks are found by id, key or name there.

use rusqlite::Connection;

use crate::app::Inner;
use crate::contract::types::{Profile, Project, Task};
use crate::error::Res;
use crate::mcp::{Caller, Told, missing, no};
use crate::projects::repo as projects;
use crate::tasks::refs::{self, Found, Within};
use crate::tasks::repo;

pub fn grants(p: &Profile, name: &str) -> bool {
    p.name == name || p.agent_access.iter().any(|n| n == "*" || n == name)
}

pub struct Reach<'a> {
    pub c: &'a Connection,
    pub app: &'a Inner,
    pub caller: &'a Caller,
}

/// The one that is meant of those found, each on a board: the one on the caller's own when there is one.
pub fn pick_one<T>(caller: &Caller, what: &str, mut found: Vec<(Profile, T)>, several: impl FnOnce(Vec<String>) -> String) -> Told<T> {
    if let Some(own) = found.iter().position(|(b, _)| caller.is_own(b)) {
        return Ok(found.swap_remove(own).1);
    }
    if found.len() > 1 {
        return Err(no(several(found.into_iter().map(|(b, _)| b.name).collect())));
    }
    found.pop().map(|(_, one)| one).ok_or_else(|| missing(what))
}

impl<'a> Reach<'a> {
    pub fn of(c: &'a Connection, app: &'a Inner, caller: &'a Caller) -> Self {
        Self { c, app, caller }
    }
    /// The boards there are for the caller, its own first.
    pub fn boards(&self) -> Res<Vec<Profile>> {
        let (mut own, others): (Vec<Profile>, Vec<Profile>) = crate::profiles::all(self.c)?.into_iter().partition(|p| self.caller.is_own(p));
        own.extend(others.into_iter().filter(|p| grants(p, &self.caller.profile)));
        Ok(own)
    }
    pub fn pick_boards(&self, profile: Option<&str>) -> Told<Vec<Profile>> {
        let all = self.boards()?;
        let Some(profile) = profile.filter(|p| *p != "all") else { return Ok(all) };
        let named = |p: &Profile| p.name.eq_ignore_ascii_case(profile) || p.id == profile;
        if let Some(found) = all.into_iter().find(named) {
            return Ok(vec![found]);
        }
        Err(missing(if crate::profiles::all(self.c)?.iter().any(named) {
            format!(
                "profile {profile}'s board on {} doesn't let agents in profile {} use it. Ask the user: they can allow it in Settings → Profiles (edit {profile}, \"Agents from other profiles\")",
                self.app.identity.host_name, self.caller.profile
            )
        } else {
            format!("profile {profile}")
        }))
    }
    /// Those a list is of: the caller's own board unless it names another.
    pub fn own_boards(&self, profile: Option<&str>) -> Told<Vec<Profile>> {
        let mut all = self.pick_boards(profile)?;
        if profile.is_none() && all.iter().any(|b| self.caller.is_own(b)) {
            all.retain(|b| self.caller.is_own(b));
        }
        Ok(all)
    }

    /// The profile a name starts with (`work:SD`), and the rest.
    fn split<'b>(&self, name: &'b str) -> Res<(Option<&'b str>, &'b str)> {
        let Some((prefix, rest)) = name.split_once(':').filter(|(p, _)| !p.is_empty()) else { return Ok((None, name)) };
        let is_profile = prefix == "all" || crate::profiles::all(self.c)?.iter().any(|p| p.name.eq_ignore_ascii_case(prefix) || p.id == prefix);
        Ok(if is_profile { (Some(prefix), rest) } else { (None, name) })
    }
    fn one_project(&self, name: &str, key: &str, found: Vec<(Profile, Project)>) -> Told<Project> {
        pick_one(self.caller, &format!("project {name}"), found, |on| {
            let names: Vec<String> = on.iter().map(|b| format!("{b}:{key}")).collect();
            format!("project {name} is on more than one profile's board: name one of {} (or pass profile)", names.join(", "))
        })
    }
    pub fn project(&self, name: &str, profile: Option<&str>) -> Told<Project> {
        if name.contains(':')
            && let Ok(boards) = self.pick_boards(profile)
        {
            let mut found = vec![];
            for b in boards {
                let named = projects::of_profile(self.c, &b.id)?.into_iter().find(|p| p.name.eq_ignore_ascii_case(name));
                found.extend(named.map(|p| (b, p)));
            }
            if !found.is_empty() {
                return self.one_project(name, name, found);
            }
        }
        let (prefix, key) = self.split(name)?;
        let boards = self.pick_boards(prefix.or(profile))?;
        if let Some(p) = projects::get(self.c, key)?.filter(|p| boards.iter().any(|b| b.id == p.profile_id)) {
            return Ok(p);
        }
        let mut found = vec![];
        for b in boards {
            let same = |x: &str| x.eq_ignore_ascii_case(key);
            let mut list = projects::of_profile(self.c, &b.id)?;
            let at = list.iter().position(|p| same(&p.key) || same(&p.name)).or_else(|| list.iter().position(|p| p.former_keys.iter().any(|k| same(k))));
            found.extend(at.map(|i| (b, list.swap_remove(i))));
        }
        self.one_project(name, key, found)
    }
    /// The project that is named, or the caller's own.
    pub fn project_or_own(&self, name: Option<&str>, profile: Option<&str>) -> Told<Project> {
        if let Some(name) = name {
            return self.project(name, profile);
        }
        let own = self.caller.task().and_then(|t| t.project_id.as_deref()).filter(|_| profile.is_none());
        let own = own.ok_or_else(|| no("project_id is required (use list_projects)"))?;
        projects::get(self.c, own)?.ok_or_else(|| missing(format!("project {own}")))
    }

    pub fn task(&self, name: &str, profile: Option<&str>) -> Told<Task> {
        let (prefix, rest) = self.split(name)?;
        let boards = self.pick_boards(prefix.or(profile))?;
        let within = Within { own: self.caller.profile_id.clone(), profiles: Some(boards.into_iter().map(|b| b.id).collect()) };
        let any = match refs::find(self.c, rest, &within)? {
            Found::One(task) => return Ok(*task),
            Found::None => return Err(missing(format!("task {name}"))),
            Found::Several(any) => any,
        };
        if any.iter().all(|c| c.contains(':')) {
            return Err(no(format!("task {name} is on more than one profile's board: name one of {} (or pass profile)", any.join(", "))));
        }
        let mut named = vec![];
        for id in any {
            let task = repo::get(self.c, &id)?;
            let project = task.as_ref().and_then(|t| t.project_id.as_deref()).map_or(Ok(None), |p| projects::get(self.c, p))?;
            let (title, project) = (task.map_or("?".into(), |t| t.title), project.map_or("?".into(), |p| p.name));
            named.push(format!("{title} (id {id}, in {project})"));
        }
        Err(no(format!("task {name} could be more than one task: {}; name it by its id", named.join(", "))))
    }
}

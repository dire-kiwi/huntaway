//! Who a board call's agent is and what it may reach (mcp/resolve.ts and tasks/TaskRefs.ts, rule for rule;
//! docs/plan/07-agents.md, Who the caller is; docs/plan/inventory/03-mcp.md 2.3). The boards it can use are its own
//! profile's first, then those of the profiles that let its agents in (`agent_access`: its profile's name, or `*`). A
//! `profile` argument or a `<profile>:` prefix picks one of them (`all`: every one); a project is named by id, key,
//! name or a former key, a task by id or key (`KEY-n`, `G-n`, `S-n`, `A-n`).
//!
//! What isn't found here fails with [`ToolError::not_found`] (the seam where linked hosts are asked, R8.2); anything
//! else with [`ToolError::other`].

use std::sync::Arc;

use huntaway_board::tasks::checks::is_assistants;
use huntaway_board::{Fail, tasks::repo as task_repo, wire};
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{Project, Task, TaskKind};
use huntaway_store::rows::profile::ProfileRow;
use huntaway_store::rows::task::{self as task_rows, Family};
use huntaway_store::rows::{profile, project};
use rusqlite::Connection;

use super::common::{same_text, told};
use crate::tool::{Caller, ToolError};

/// Whether profile `p` lets the agents of profile `name` use its board (`grants`).
pub fn grants(p: &ProfileRow, name: &str) -> bool {
    p.name == name || p.agent_access.iter().any(|n| n == "*" || n == name)
}

fn is_own(caller: &Caller, board: &ProfileRow) -> bool {
    caller.profile.id.as_deref() == Some(board.id.as_str())
}

/// Why a task ref names no one task (`TaskNotFound`, `TaskRefAmbiguous`).
#[derive(Debug, Clone, PartialEq)]
pub enum RefError {
    NotFound,
    /// How to name each instead: `<profile>:<key>`, or an id.
    Ambiguous(Vec<String>),
    Defect(String),
}

impl From<Fail> for RefError {
    fn from(e: Fail) -> RefError {
        match e {
            Fail::Defect(d) => RefError::Defect(d),
            Fail::Error(e) => RefError::Defect(format!("{e:?}")),
        }
    }
}

impl From<rusqlite::Error> for RefError {
    fn from(e: rusqlite::Error) -> RefError {
        RefError::Defect(format!("database: {e}"))
    }
}

impl From<huntaway_store::Error> for RefError {
    fn from(e: huntaway_store::Error) -> RefError {
        RefError::Defect(format!("database: {e}"))
    }
}

/// Whose tasks a ref may name (`Within`).
#[derive(Debug, Clone, Default)]
pub struct Within<'a> {
    pub own: Option<&'a str>,
    pub profiles: Option<Vec<String>>,
}

fn lower_eq(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// `TaskRefs.resolve`: the task `ref` names, on the boards `within` allows.
pub fn resolve_task(c: &Connection, r: &str, within: &Within<'_>) -> Result<Task, RefError> {
    let text = r.trim();
    let profiles = profile::list(c)?;
    let mut boards: Vec<&ProfileRow> = match &within.profiles {
        None => profiles.iter().collect(),
        Some(ids) => profiles.iter().filter(|p| ids.contains(&p.id)).collect(),
    };
    let mut rest = text;
    if let Some(colon) = text.find(':')
        && colon > 0
    {
        let name = &text[..colon];
        if let Some(named) = profiles
            .iter()
            .find(|p| lower_eq(&p.name, name) || p.id == name)
        {
            rest = text[colon + 1..].trim();
            boards.retain(|b| b.id == named.id);
        }
    }
    let reaches = |t: &Task| {
        boards.iter().any(|b| b.id == t.profile_id)
            && within.own.is_none_or(|own| {
                t.kind == TaskKind::Task && (!is_assistants(t) || t.profile_id == own)
            })
    };
    if let Some(by_id) = task_repo::get(c, rest)?
        && reaches(&by_id)
    {
        return Ok(by_id);
    }
    let Some(dash) = rest.rfind('-').filter(|d| *d > 0) else {
        return Err(RefError::NotFound);
    };
    let key = &rest[..dash];
    let n = &rest[dash + 1..];
    let digits = n.strip_prefix(['+', '-']).unwrap_or(n);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(RefError::NotFound);
    }
    let number: f64 = n.parse().unwrap_or(f64::NAN);
    let projects = task_repo::projects(c)?;
    let mut found: Vec<(&ProfileRow, Task)> = vec![];
    for b in &boards {
        let row = if lower_eq(key, "G") {
            task_rows::numbered_projectless(c, &b.id, Family::Group, number)?
        } else if lower_eq(key, "S") {
            task_rows::numbered_projectless(c, &b.id, Family::Scratch, number)?
        } else if lower_eq(key, "A") {
            if within.own.is_none_or(|own| own == b.id) {
                task_rows::numbered_projectless(c, &b.id, Family::Assistant, number)?
            } else {
                None
            }
        } else {
            let mut here = vec![];
            for p in projects.iter().filter(|p| {
                p.profile_id == b.id
                    && (lower_eq(&p.key, key) || p.former_keys.iter().any(|f| lower_eq(f, key)))
            }) {
                if let Some(t) = task_rows::numbered(c, &p.id, number)? {
                    here.push(t);
                }
            }
            if here.len() > 1 {
                return Err(RefError::Ambiguous(
                    here.into_iter().map(|t| t.id).collect(),
                ));
            }
            here.pop()
        };
        if let Some(row) = row {
            found.push((b, wire::one_task(c, row)?));
        }
    }
    if let Some(i) = found
        .iter()
        .position(|(b, _)| Some(b.id.as_str()) == within.own)
    {
        return Ok(found.swap_remove(i).1);
    }
    match found.len() {
        0 => Err(RefError::NotFound),
        1 => Ok(found.remove(0).1),
        _ => Err(RefError::Ambiguous(
            found
                .iter()
                .map(|(b, _)| format!("{}:{rest}", b.name))
                .collect(),
        )),
    }
}

/// The resolver over the board's database (`makeReach`).
#[derive(Clone)]
pub struct Reach {
    pub db: Arc<Db>,
    /// This host's name, which labels what the tools return.
    pub host_name: String,
}

fn defect(e: impl std::fmt::Display) -> ToolError {
    ToolError::defect(format!("Error: database: {e}"))
}

impl Reach {
    pub fn new(db: Arc<Db>, host_name: impl Into<String>) -> Reach {
        Reach {
            db,
            host_name: host_name.into(),
        }
    }

    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T, ToolError>) -> Result<T, ToolError> {
        self.db.read(f)
    }

    fn all_profiles(&self) -> Result<Vec<ProfileRow>, ToolError> {
        self.read(|c| profile::list(c).map_err(defect))
    }

    /// The boards the caller can use on this host: its own profile's first, then those that let its agents in.
    pub fn boards(&self, caller: &Caller) -> Result<Vec<ProfileRow>, ToolError> {
        let all = self.all_profiles()?;
        let usable: Vec<ProfileRow> = all
            .into_iter()
            .filter(|p| is_own(caller, p) || grants(p, &caller.profile.name))
            .collect();
        let (own, others): (Vec<_>, Vec<_>) = usable.into_iter().partition(|p| is_own(caller, p));
        Ok(own.into_iter().chain(others).collect())
    }

    /// The board a `profile` argument or prefix names (every usable one for none or `all`).
    pub fn pick_boards(
        &self,
        caller: &Caller,
        profile: Option<&str>,
    ) -> Result<Vec<ProfileRow>, ToolError> {
        let all = self.boards(caller)?;
        let Some(profile) = profile.filter(|p| *p != "all") else {
            return Ok(all);
        };
        let named = |p: &ProfileRow| same_text(&p.name, profile) || p.id == profile;
        if let Some(found) = all.iter().find(|p| named(p)) {
            return Ok(vec![found.clone()]);
        }
        let exists = self.all_profiles()?.iter().any(named);
        Err(ToolError::not_found(if exists {
            format!(
                "profile {profile}'s board on {} doesn't let agents in profile {} use it. Ask the user: they can allow it in Settings → Profiles (edit {profile}, \"Agents from other profiles\")",
                self.host_name, caller.profile.name
            )
        } else {
            format!("profile {profile}")
        }))
    }

    /// The boards a call without `profile` works on: the caller's own, if it can use it; else those `profile` picks.
    pub fn own_boards(
        &self,
        caller: &Caller,
        profile: Option<&str>,
    ) -> Result<Vec<ProfileRow>, ToolError> {
        let all = self.pick_boards(caller, profile)?;
        if profile.is_none() && all.iter().any(|b| is_own(caller, b)) {
            return Ok(all.into_iter().filter(|b| is_own(caller, b)).collect());
        }
        Ok(all)
    }

    /// `work:SD-3` → `(Some("work"), "SD-3")` if a profile here is named `work` (or it's `all`).
    fn split_ref<'r>(&self, r: &'r str) -> Result<(Option<&'r str>, &'r str), ToolError> {
        let Some(colon) = r.find(':').filter(|c| *c > 0) else {
            return Ok((None, r));
        };
        let prefix = &r[..colon];
        let is_profile = prefix == "all"
            || self
                .all_profiles()?
                .iter()
                .any(|p| same_text(&p.name, prefix) || p.id == prefix);
        Ok(if is_profile {
            (Some(prefix), &r[colon + 1..])
        } else {
            (None, r)
        })
    }

    /// The projects of a board, in the repository's order (by name).
    pub fn projects_of(&self, board: &ProfileRow) -> Result<Vec<Project>, ToolError> {
        self.read(|c| wire::projects_of(c, &board.id).map_err(told))
    }

    fn pick_one<A>(
        &self,
        caller: &Caller,
        what: &str,
        mut found: Vec<(ProfileRow, A)>,
        qualified: impl Fn(&ProfileRow) -> String,
    ) -> Result<A, ToolError> {
        if let Some(i) = found.iter().position(|(b, _)| is_own(caller, b)) {
            return Ok(found.swap_remove(i).1);
        }
        match found.len() {
            0 => Err(ToolError::not_found(what)),
            1 => Ok(found.remove(0).1),
            _ => Err(ToolError::other(format!(
                "{what} is on more than one profile's board: name one of {} (or pass profile)",
                found
                    .iter()
                    .map(|(b, _)| qualified(b))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }

    /// A project named by an agent: its id, key, name or former key, optionally as `<profile>:<key>`.
    pub fn project(
        &self,
        caller: &Caller,
        r: &str,
        profile: Option<&str>,
    ) -> Result<Project, ToolError> {
        if r.contains(':')
            && let Ok(picked) = self.pick_boards(caller, profile)
        {
            let mut found = vec![];
            for b in picked {
                if let Some(named) = self
                    .projects_of(&b)?
                    .into_iter()
                    .find(|p| same_text(&p.name, r))
                {
                    found.push((b, named));
                }
            }
            if !found.is_empty() {
                return self.pick_one(caller, &format!("project {r}"), found, |b| {
                    format!("{}:{r}", b.name)
                });
            }
        }
        let (prefix, key) = self.split_ref(r)?;
        let bs = self.pick_boards(caller, prefix.or(profile))?;
        let by_id = self.read(|c| {
            project::get(c, key)
                .map_err(defect)?
                .map(|row| wire::wire_project(&row).map_err(told))
                .transpose()
        })?;
        if let Some(p) = by_id
            && bs.iter().any(|b| b.id == p.profile_id)
        {
            return Ok(p);
        }
        let mut found = vec![];
        for b in bs {
            let list = self.projects_of(&b)?;
            let p = list
                .iter()
                .find(|x| same_text(&x.key, key) || same_text(&x.name, key))
                .or_else(|| {
                    list.iter()
                        .find(|x| x.former_keys.iter().any(|f| same_text(f, key)))
                })
                .cloned();
            if let Some(p) = p {
                found.push((b, p));
            }
        }
        self.pick_one(caller, &format!("project {r}"), found, |b| {
            format!("{}:{key}", b.name)
        })
    }

    /// A task named by an agent: its id or a key like `ABC-12`, optionally as `<profile>:ABC-12`. Only tasks, never
    /// threads under them.
    pub fn task(&self, caller: &Caller, r: &str, profile: Option<&str>) -> Result<Task, ToolError> {
        let (prefix, rest) = self.split_ref(r)?;
        let bs = self.pick_boards(caller, prefix.or(profile))?;
        let within = Within {
            own: caller.profile.id.as_deref(),
            profiles: Some(bs.iter().map(|b| b.id.clone()).collect()),
        };
        match self.db.read(|c| resolve_task(c, rest, &within)) {
            Ok(t) => Ok(t),
            Err(RefError::NotFound) => Err(ToolError::not_found(format!("task {r}"))),
            Err(RefError::Defect(d)) => Err(ToolError::defect(format!("Error: {d}"))),
            Err(RefError::Ambiguous(candidates)) => {
                if candidates.iter().all(|c| c.contains(':')) {
                    return Err(ToolError::other(format!(
                        "task {r} is on more than one profile's board: name one of {} (or pass profile)",
                        candidates.join(", ")
                    )));
                }
                let named = self.read(|c| {
                    let mut out = vec![];
                    for id in &candidates {
                        let t = task_rows::get(c, id).map_err(defect)?;
                        let p = match t.as_ref().and_then(|t| t.project_id.clone()) {
                            Some(p) => project::get(c, &p).map_err(defect)?,
                            None => None,
                        };
                        out.push(format!(
                            "{} (id {id}, in {})",
                            t.as_ref().map(|t| t.title.as_str()).unwrap_or("?"),
                            p.as_ref().map(|p| p.name.as_str()).unwrap_or("?")
                        ));
                    }
                    Ok(out)
                })?;
                Err(ToolError::other(format!(
                    "task {r} could be more than one task: {}; name it by its id",
                    named.join(", ")
                )))
            }
        }
    }

    /// The project an agent names, or (none named) the caller's own; "project_id is required" without either.
    pub fn project_or_own(
        &self,
        caller: &Caller,
        r: Option<&str>,
        profile: Option<&str>,
    ) -> Result<Project, ToolError> {
        if let Some(r) = r {
            return self.project(caller, r, profile);
        }
        let own = if profile.is_none() {
            caller.task.as_ref().and_then(|t| t.project_id.clone())
        } else {
            None
        };
        let Some(own) = own else {
            return Err(ToolError::other(
                "project_id is required (use list_projects)",
            ));
        };
        self.read(|c| {
            project::get(c, &own)
                .map_err(defect)?
                .map(|row| wire::wire_project(&row).map_err(told))
                .transpose()
        })?
        .ok_or_else(|| ToolError::not_found(format!("project {own}")))
    }

    /// The profile a board is, by id.
    pub fn profile(&self, id: &str) -> Result<Option<ProfileRow>, ToolError> {
        self.read(|c| profile::get(c, id).map_err(defect))
    }
}

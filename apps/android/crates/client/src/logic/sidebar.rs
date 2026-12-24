//! What the sidebar lists: a profile's projects by host and group, and where its assistant runs. Ported from
//! apps/web/src/projectGroups.ts, projectOrder.ts and components/layout/{sidebar/sidebarState.ts,projectSearch.ts}, and from
//! packages/client/src/logic.ts.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::iter::Peekable;
use std::str::Chars;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::kanban::can_run_agents;
use super::stacks::is_ready_to_check;
use crate::Board;
use crate::model::{Host, Profile, Project, Status, Task};
use crate::wire::PROTOCOL;

/// Which projects a person hid, pinned to every profile or made a favourite, by [`mark`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Marks {
    pub hidden: BTreeSet<String>,
    pub pinned: BTreeSet<String>,
    pub favorites: BTreeSet<String>,
}

/// `<host>:<project>`.
pub fn mark(p: &Project) -> String {
    format!("{}:{}", p.host_id, p.id)
}

impl Marks {
    pub fn is_hidden(&self, p: &Project) -> bool {
        self.hidden.contains(&mark(p))
    }

    pub fn is_pinned(&self, p: &Project) -> bool {
        self.pinned.contains(&mark(p))
    }

    /// One that is hidden isn't among the favourites until it is shown again.
    pub fn is_favorite(&self, p: &Project) -> bool {
        self.favorites.contains(&mark(p)) && !self.is_hidden(p)
    }

    /// A favourite is shown.
    pub fn favor(&mut self, p: &Project, on: bool) {
        set(&mut self.favorites, mark(p), on);
        if on {
            self.hidden.remove(&mark(p));
        }
    }
}

pub fn set(of: &mut BTreeSet<String>, key: String, on: bool) {
    if on {
        of.insert(key);
    } else {
        of.remove(&key);
    }
}

fn number(chars: &mut Peekable<Chars>) -> String {
    let mut said = String::new();
    while let Some(c) = chars.next_if(char::is_ascii_digit) {
        said.push(c);
    }
    said.trim_start_matches('0').to_owned()
}

/// Names in the order people list them: case doesn't count, and `Board 9` is before `Board 10`.
pub fn by_name(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let next = match (a.peek(), b.peek()) {
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (x, y) = (number(&mut a), number(&mut b));
                x.len().cmp(&y.len()).then_with(|| x.cmp(&y))
            }
            (None, None) => return Ordering::Equal,
            _ => a.next().cmp(&b.next()),
        };
        if next != Ordering::Equal {
            return next;
        }
    }
}

/// `<host>:<group>`.
pub fn group_key(host: &str, name: &str) -> String {
    format!("{host}:{name}")
}

pub fn group_projects<'a>(board: &'a Board, host: &str, name: &str) -> Vec<&'a Project> {
    board.projects.iter().filter(|p| p.host_id == host && p.group_name.as_deref() == Some(name)).collect()
}

/// The group that a task plans for: it is in none of its projects.
pub fn group_of(t: &Task) -> Option<&str> {
    t.group_name.as_deref().filter(|g| !g.is_empty() && t.kind == "task" && t.project_id.is_none())
}

/// The groups of a profile on a host, which a project of it can go in.
pub fn group_names<'a>(board: &'a Board, of: &Project) -> Vec<&'a str> {
    let mut names = Vec::new();
    for p in board.projects.iter().filter(|p| p.host_id == of.host_id && p.profile_id == of.profile_id) {
        if let Some(name) = p.group_name.as_deref().filter(|g| !g.is_empty() && !names.contains(g)) {
            names.push(name);
        }
    }
    names
}

pub enum Entry<'a> {
    Project(&'a Project),
    Group { name: &'a str, projects: Vec<&'a Project> },
}

impl Entry<'_> {
    fn name(&self) -> &str {
        match self {
            Self::Project(p) => &p.name,
            Self::Group { name, .. } => name,
        }
    }
}

/// What the sidebar lists of a host.
pub struct OnHost<'a> {
    pub host: &'a Host,
    pub entries: Vec<Entry<'a>>,
    pub hidden: Vec<&'a Project>,
    /// Groups that only have tasks left here.
    pub orphans: Vec<&'a str>,
}

pub struct Lists<'a> {
    /// There is a project to list, if only a hidden one.
    pub any: bool,
    pub favorites: Vec<&'a Project>,
    pub hosts: Vec<OnHost<'a>>,
}

/// The name of the profile that something of a host is in.
pub fn profile_of<'a>(board: &'a Board, host: &str, id: &str) -> Option<&'a str> {
    board.profiles.iter().find(|p| p.host_id == host && p.id == id).map(|p| p.name.as_str())
}

pub fn lists<'a>(board: &'a Board, profile: &str, marks: &Marks) -> Lists<'a> {
    let mine = |host: &str, id: &str| profile_of(board, host, id) == Some(profile);
    let mut shown: Vec<&Project> = board.projects.iter().filter(|p| mine(&p.host_id, &p.profile_id) || marks.is_pinned(p)).collect();
    shown.sort_by(|a, b| by_name(&a.name, &b.name).then_with(|| (&a.host_id, &a.id).cmp(&(&b.host_id, &b.id))));
    let planned: Vec<(&Task, &str)> = board.tasks.values().filter_map(|t| group_of(t).map(|g| (&**t, g))).collect();
    let on = |host: &'a Host| {
        let here: Vec<&Project> = shown.iter().copied().filter(|p| p.host_id == host.id).collect();
        let listed = |p: &&&Project| !marks.is_hidden(p) && !marks.is_favorite(p);
        let mut entries: Vec<Entry<'a>> = Vec::new();
        let mut names: Vec<&str> = Vec::new();
        for p in &here {
            match p.group_name.as_deref().filter(|g| !g.is_empty()) {
                None => entries.extend(Some(*p).filter(|p| listed(&p)).map(Entry::Project)),
                Some(name) if !names.contains(&name) => {
                    names.push(name);
                    let of = |p: &&&Project| p.group_name.as_deref() == Some(name);
                    let projects: Vec<&Project> = here.iter().filter(of).filter(listed).copied().collect();
                    // With every one of its projects a favourite, its own tasks still are here.
                    let left = here.iter().filter(of).any(|p| !marks.is_hidden(p)) && planned.iter().any(|(t, g)| t.host_id == host.id && *g == name);
                    if !projects.is_empty() || left {
                        entries.push(Entry::Group { name, projects });
                    }
                }
                Some(_) => {}
            }
        }
        entries.sort_by(|a, b| by_name(a.name(), b.name()));
        let lost = |(t, g): &(&'a Task, &'a str)| (t.host_id == host.id && mine(&t.host_id, &t.profile_id) && !names.contains(g)).then_some(*g);
        let orphans: BTreeSet<&str> = planned.iter().filter_map(lost).collect();
        let hidden = here.iter().filter(|p| marks.is_hidden(p)).copied().collect();
        OnHost { host, entries, hidden, orphans: orphans.into_iter().collect() }
    };
    let there = |h: &OnHost<'_>| !(h.entries.is_empty() && h.hidden.is_empty() && h.orphans.is_empty() && h.host.connected);
    Lists {
        any: !shown.is_empty(),
        favorites: shown.iter().filter(|p| marks.is_favorite(p)).copied().collect(),
        hosts: board.hosts.iter().map(on).filter(there).collect(),
    }
}

/// How many of some tasks ask for something.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub attention: usize,
    pub running: usize,
    pub ready: usize,
}

impl Counts {
    pub fn add(&mut self, t: &Task) {
        self.attention += usize::from(t.status == Status::NeedsAttention);
        self.ready += usize::from(is_ready_to_check(t));
        self.running += usize::from(t.running);
    }

    pub fn plus(self, other: Self) -> Self {
        Self { attention: self.attention + other.attention, running: self.running + other.running, ready: self.ready + other.ready }
    }
}

pub struct Hit<'a> {
    pub project: &'a Project,
    pub profile: &'a str,
    pub host: &'a str,
}

/// The projects with every word of `text` in their name, key, group, path, profile or host, the best first.
pub fn search<'a>(board: &'a Board, text: &str, profile: Option<&str>, marks: &Marks) -> Vec<Hit<'a>> {
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split_whitespace().collect();
    let whole = words.join(" ");
    let rank = |p: &'a Project| {
        let of = profile_of(board, &p.host_id, &p.profile_id).unwrap_or_default();
        let host = board.hosts.iter().find(|h| h.id == p.host_id).map_or("", |h| &h.name);
        let (key, name) = (p.key.to_lowercase(), p.name.to_lowercase());
        let more = format!("{}\n{}\n{of}\n{host}", p.group_name.as_deref().unwrap_or(""), p.repo_path).to_lowercase();
        if !words.iter().all(|w| key.contains(w) || name.contains(w) || more.contains(w)) {
            return None;
        }
        let score = match () {
            () if words.is_empty() || key == whole => 0,
            () if name == whole => 1,
            () if key.starts_with(&whole) => 2,
            () if name.starts_with(&whole) => 3,
            () if name.split([' ', '.', '_', '/', '-']).any(|part| part.starts_with(&whole)) => 4,
            () if words.iter().all(|w| key.contains(w) || name.contains(w)) => 5,
            () => 6,
        };
        let here = profile.is_none_or(|shown| shown == of) || marks.is_pinned(p);
        Some(((score, !here, marks.is_hidden(p), !marks.is_favorite(p)), name, Hit { project: p, profile: of, host }))
    };
    let mut hits: Vec<_> = board.projects.iter().filter_map(rank).collect();
    hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    hits.into_iter().map(|(_, _, hit)| hit).collect()
}

/// Why an assistant can't be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Away {
    Offline,
    NoProfile,
}

/// Where a profile's assistant runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    pub host: String,
    /// The profile's id there.
    pub profile: Result<String, Away>,
}

pub fn assistant_home(board: &Board, name: &str) -> Option<Home> {
    let local = board.hosts.iter().find(|h| h.local);
    let on = |host: &str| board.profiles.iter().find(|p| p.name == name && p.host_id == host);
    let picked = local.and_then(|h| on(&h.id)).and_then(|p| p.assistant_host.clone()).filter(|p| !p.is_empty() && local.is_none_or(|h| h.id != *p));
    if let Some(host) = picked {
        let there = board.hosts.iter().any(|h| h.id == host && h.connected);
        let profile = if there { on(&host).map(|p| p.id.clone()).ok_or(Away::NoProfile) } else { Err(Away::Offline) };
        return Some(Home { host, profile });
    }
    let connected = |p: &&Profile| p.name == name && board.hosts.iter().any(|h| h.id == p.host_id && h.connected);
    let homes: Vec<&Profile> = board.profiles.iter().filter(connected).collect();
    let home = homes.iter().find(|p| local.is_some_and(|h| h.id == p.host_id)).or(homes.first())?;
    Some(Home { host: home.host_id.clone(), profile: Ok(home.id.clone()) })
}

fn is_assistant(t: &Task) -> bool {
    t.kind == "task" && t.task_type.as_deref() == Some("assistant")
}

/// The thread of a profile's assistant, once it has one.
pub fn assistant<'a>(board: &'a Board, home: &Home) -> Option<&'a Arc<Task>> {
    let profile = home.profile.as_ref().ok()?;
    board.tasks.values().find(|t| is_assistant(t) && t.assistant_project_id.is_none() && t.host_id == home.host && t.profile_id == *profile)
}

/// The thread of a project's assistant, once it has one.
pub fn project_assistant<'a>(board: &'a Board, host: &str, project: &str) -> Option<&'a Arc<Task>> {
    board.tasks.values().find(|t| is_assistant(t) && t.host_id == host && t.assistant_project_id.as_deref() == Some(project))
}

/// Whether a host has something that an older one may not have.
pub fn host_has(h: &Host, what: &str) -> bool {
    h.local || h.capabilities.iter().any(|c| c == what)
}

/// Its tasks wait for its folder to be a git repository with a commit to branch from.
pub fn needs_setup(p: &Project) -> bool {
    p.use_worktrees && !(p.is_git && p.has_commits)
}

pub fn usable(h: &Host) -> bool {
    can_run_agents(h) && (h.local || h.protocol == Some(PROTOCOL))
}

pub fn holds_projects(h: &Host) -> bool {
    can_run_agents(h) && h.settings.role.as_deref() != Some("access")
}

/// Where new work goes by default: this host if it can run agents, else the first that can; of those, one that holds
/// projects first.
pub fn default_agent_host(hosts: &[Host]) -> Option<&Host> {
    let local = |also: fn(&Host) -> bool| hosts.iter().find(|h| h.local && also(h));
    let any = |also: fn(&Host) -> bool| hosts.iter().find(|h| usable(h) && also(h));
    local(holds_projects).or_else(|| any(holds_projects)).or_else(|| local(can_run_agents)).or_else(|| any(|_| true))
}

/// The profile called `name` on the host where its tasks without a project are made.
pub fn scratch_home<'a>(board: &'a Board, name: &str) -> Option<&'a Profile> {
    let hosts = || board.hosts.iter();
    let local = hosts().find(|h| h.local);
    let picked = local.and_then(|h| h.settings.scratch_host.as_ref());
    let default = hosts().find(|h| h.local && holds_projects(h)).or_else(|| hosts().find(|h| usable(h) && holds_projects(h)));
    let preferred = local
        .filter(|h| can_run_agents(h))
        .into_iter()
        .chain(hosts().filter(|h| usable(h) && picked == Some(&h.id)))
        .chain(default)
        .chain(hosts().filter(|h| usable(h)));
    preferred.filter_map(|h| board.profiles.iter().find(|p| p.host_id == h.id && p.name == name)).next()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(host: &str, id: &str, name: &str, group: Option<&str>) -> Project {
        let (host_id, id, name) = (host.to_owned(), id.to_owned(), name.to_owned());
        Project { host_id, profile_id: "work".into(), key: id.to_uppercase(), id, name, group_name: group.map(str::to_owned), ..Project::default() }
    }

    fn host(id: &str, local: bool) -> Host {
        Host { id: id.into(), name: id.into(), local, connected: true, protocol: Some(PROTOCOL), ..Host::default() }
    }

    fn profile(host: &str, id: &str, name: &str) -> Profile {
        Profile { host_id: host.into(), id: id.into(), name: name.into(), ..Profile::default() }
    }

    fn task(id: &str, more: impl FnOnce(&mut Task)) -> ((String, String), Arc<Task>) {
        let mut t = Task { host_id: "here".into(), id: id.into(), profile_id: "work".into(), kind: "task".into(), ..Task::default() };
        more(&mut t);
        ((t.host_id.clone(), t.id.clone()), Arc::new(t))
    }

    fn board() -> Board {
        Board {
            hosts: vec![host("here", true), host("there", false)],
            profiles: vec![profile("here", "work", "Work"), profile("there", "work", "Work"), profile("here", "home", "Home")],
            projects: vec![
                project("here", "b10", "Board 10", None),
                project("here", "b9", "board 9", None),
                project("here", "api", "Api", Some("Shop")),
                project("here", "web", "Web", Some("Shop")),
                Project { profile_id: "home".into(), ..project("here", "garden", "Garden", None) },
            ],
            ..Board::default()
        }
    }

    fn said(l: &Lists<'_>) -> Vec<String> {
        let of = |e: &Entry<'_>| match e {
            Entry::Project(p) => p.id.clone(),
            Entry::Group { name, projects } => format!("{name}[{}]", projects.iter().map(|p| p.id.as_str()).collect::<Vec<_>>().join(" ")),
        };
        l.hosts.iter().flat_map(|h| h.entries.iter().map(of)).collect()
    }

    #[test]
    fn projects_are_listed_by_name_with_their_groups_among_them() {
        let (b, mut marks) = (board(), Marks::default());
        assert_eq!(said(&lists(&b, "Work", &marks)), ["b9", "b10", "Shop[api web]"]);
        marks.pinned.insert("here:garden".into());
        marks.hidden.insert("here:b9".into());
        marks.favor(&b.projects[2], true);
        let l = lists(&b, "Work", &marks);
        assert_eq!(said(&l), ["b10", "garden", "Shop[web]"]);
        assert_eq!((l.favorites[0].id.as_str(), l.hosts[0].hidden[0].id.as_str()), ("api", "b9"));
        assert_eq!(l.hosts.len(), 1, "a host that has nothing here isn't listed while it is connected");
    }

    #[test]
    fn a_group_without_projects_is_there_while_it_has_tasks() {
        let mut b = board();
        let plans = |g: &str| {
            let g = g.to_owned();
            move |t: &mut Task| t.group_name = Some(g)
        };
        b.tasks = [task("1", plans("Old")), task("2", plans("Shop"))].into_iter().collect();
        assert_eq!(lists(&b, "Work", &Marks::default()).hosts[0].orphans, ["Old"]);
        let marks = Marks { favorites: ["here:api".into(), "here:web".into()].into(), ..Marks::default() };
        assert_eq!(said(&lists(&b, "Work", &marks)), ["b9", "b10", "Shop[]"]);
    }

    #[test]
    fn an_assistant_runs_where_it_was_put() {
        let mut b = board();
        let home = |b: &Board| assistant_home(b, "Work").map(|h| (h.host, h.profile));
        assert_eq!(home(&b), Some(("here".into(), Ok("work".into()))));
        b.profiles[0].assistant_host = Some("there".into());
        assert_eq!(home(&b), Some(("there".into(), Ok("work".into()))));
        b.hosts[1].connected = false;
        assert_eq!(home(&b), Some(("there".into(), Err(Away::Offline))));
        b.hosts[1].connected = true;
        b.profiles.remove(1);
        assert_eq!(home(&b), Some(("there".into(), Err(Away::NoProfile))));
        assert_eq!(assistant_home(&b, "Nobody"), None);
    }

    #[test]
    fn a_projects_assistant_isnt_its_profiles() {
        let mut b = board();
        let of = |project: Option<&str>| {
            let project = project.map(str::to_owned);
            move |t: &mut Task| (t.task_type, t.assistant_project_id) = (Some("assistant".into()), project)
        };
        b.tasks = [task("p", of(Some("api"))), task("a", of(None))].into_iter().collect();
        let home = assistant_home(&b, "Work").expect("it has one");
        assert_eq!(assistant(&b, &home).map(|t| t.id.as_str()), Some("a"));
        assert_eq!(project_assistant(&b, "here", "api").map(|t| t.id.as_str()), Some("p"));
        assert!(project_assistant(&b, "here", "web").is_none());
    }

    #[test]
    fn a_search_has_the_best_first() {
        let b = board();
        let ids = |q: &str| search(&b, q, Some("Work"), &Marks::default()).iter().map(|h| h.project.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids("web"), ["web"]);
        assert_eq!(ids("shop"), ["api", "web"]);
        assert_eq!(ids("board 9"), ["b9"]);
        assert_eq!(ids("").last().map(String::as_str), Some("garden"), "another profile's comes last");
        assert!(ids("nothing").is_empty());
    }

    #[test]
    fn a_scratch_task_is_made_on_this_computer_unless_it_runs_no_agents() {
        let mut b = board();
        assert_eq!(scratch_home(&b, "Work").map(|p| p.host_id.as_str()), Some("here"));
        b.hosts[0].agents = Some(false);
        assert_eq!(scratch_home(&b, "Work").map(|p| p.host_id.as_str()), Some("there"));
        assert!(scratch_home(&b, "Home").is_none());
    }
}

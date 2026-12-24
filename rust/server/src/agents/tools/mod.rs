//! The skills and MCP servers agents are given (docs/plan/06-agents.md): the host's, turned on by profile and by project,
//! a project's own, the board's own, and those of a repository of skills.

pub mod checks;
pub mod files;
pub mod found;
pub mod repo;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use rusqlite::Connection;
use serde_json::{Value, json};

use self::repo::{Overrides, SkillRow, Switches};
use super::access::{RunTools, tool_prefix};
use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::error::{Error, Res, conflict, external, invalid, not_found};
use crate::platform::db::Tx;
use crate::platform::proc::proc;
use crate::platform::row::{Cols, Rows, json as to_json};
use crate::platform::text::uuid;
use crate::platform::time;
use crate::tasks::kind::{self, Thread};
use crate::tasks::repo as task_repo;

pub const LEARNING_SKILLS: [&str; 2] = ["learning-guide", "learning-quiz"];
/// The assistant's own server for the user's mail and calendar, which a project's agents don't get.
const GOOGLE_SERVER: &str = "google";
const BUILT_IN: &str = "builtin:";
const CLONE_TIMEOUT: Duration = Duration::from_secs(180);
const SEEN_DAYS: i64 = 14;
const SKILLS: &str = "agent_skills";
const SERVERS: &str = "agent_mcp_servers";

/// What the server remembers of them.
#[derive(Default)]
pub struct State {
    built_in: OnceLock<Vec<SkillRow>>,
    /// The output styles each task's Claude Code said it has.
    styles: Mutex<HashMap<String, Styles>>,
    syncing: tokio::sync::Mutex<()>,
}
#[derive(Clone, Debug, Default)]
pub struct Styles {
    pub current: Option<String>,
    pub available: Vec<String>,
}

fn built_in(app: &Inner) -> &[SkillRow] {
    app.tools.built_in.get_or_init(|| {
        let dir = app.config.skills_dir.as_ref().map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills"), PathBuf::from);
        if !dir.exists() {
            crate::warn!("agents", "no built-in skills in {}: learning threads go without theirs", dir.display());
            return vec![];
        }
        let (found, notes) = files::discover(&dir, None).unwrap_or_default();
        for note in notes {
            crate::warn!("agents", "a built-in skill left out: {note}");
        }
        let row = |f: files::Found| {
            let folder = dir.join(&f.path);
            let made = folder.join("SKILL.md").metadata().and_then(|m| m.modified()).ok();
            let at = made.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| time::iso(i64::try_from(d.as_millis()).unwrap_or(0)));
            let at = at.unwrap_or_default();
            SkillRow {
                id: format!("{BUILT_IN}{}", f.name),
                description: checks::frontmatter(&f.content).unwrap_or_default().description,
                name: f.name,
                content: f.content,
                enabled: true,
                built_in: true,
                dir: Some(folder),
                created_at: at.clone(),
                updated_at: at,
                ..SkillRow::default()
            }
        };
        found.into_iter().map(row).collect()
    })
}
/// The host's skills, with the board's own that none of them stands in for.
pub fn global_skills(app: &Inner, c: &Connection) -> Res<Vec<SkillRow>> {
    let mut all = repo::skills(c, None)?;
    let own: Vec<_> = built_in(app).iter().filter(|b| !all.iter().any(|s| s.name == b.name)).cloned().collect();
    all.extend(own);
    Ok(all)
}

/// Whose tools they are: a project's, or a profile's for a thread of no project's.
enum Scope<'a> {
    Project { id: &'a str, thread: Option<&'a str>, learning: bool },
    Profile { id: &'a str, learning: Option<&'a str> },
}
fn scope_of(task: &Task) -> Option<Scope<'_>> {
    let kind = kind::of(task);
    if let Some(id) = &task.project_id {
        let learning = kind == Thread::Learning;
        return Some(Scope::Project { id, thread: (task.kind == TaskKind::Review || learning).then_some(&task.id), learning });
    }
    let id = &task.profile_id;
    match kind {
        Thread::Learning => Some(Scope::Profile { id, learning: Some(&task.id) }),
        Thread::Assistant | Thread::Routine => Some(Scope::Profile { id, learning: None }),
        _ => None,
    }
}

#[derive(Default)]
struct Inventory {
    project: bool,
    own_skills: Vec<SkillRow>,
    own_servers: Vec<McpServer>,
    global_skills: Vec<SkillRow>,
    global_servers: Vec<McpServer>,
    profile: Switches,
    of_project: Switches,
}
impl Inventory {
    fn read(app: &Inner, c: &Connection, scope: &Scope<'_>) -> Res<Self> {
        let project = if let Scope::Project { id, .. } = scope { Some(*id) } else { None };
        let profile = match scope {
            Scope::Project { id, .. } => repo::project_profile(c, id)?,
            Scope::Profile { id, .. } => Some((*id).to_owned()),
        };
        Ok(Self {
            project: project.is_some(),
            own_skills: project.map_or_else(|| Ok(vec![]), |p| repo::skills(c, Some(p)))?,
            own_servers: project.map_or_else(|| Ok(vec![]), |p| repo::servers(c, Some(p)))?,
            global_skills: global_skills(app, c)?,
            global_servers: repo::servers(c, None)?,
            profile: profile.map_or_else(|| Ok(Switches::new()), |p| repo::switches(c, "profile", &p))?,
            of_project: project.map_or_else(|| Ok(Switches::new()), |p| repo::switches(c, "project", p))?,
        })
    }
    fn is_on(&self, id: &str) -> bool {
        self.of_project.get(id).or_else(|| self.profile.get(id)).copied().unwrap_or(false)
    }
    /// The skills that are on, with those that are always given.
    fn skills(&self, extra: &[String]) -> Vec<SkillRow> {
        let mut on: Vec<SkillRow> = self.own_skills.iter().filter(|s| s.enabled).cloned().collect();
        for g in self.global_skills.iter().filter(|g| g.enabled && self.is_on(&g.id)) {
            if !on.iter().any(|s| s.name == g.name) {
                on.push(g.clone());
            }
        }
        for name in extra {
            let mut all = self.own_skills.iter().chain(&self.global_skills);
            let Some(found) = all.find(|s| (s.enabled || s.project_id.is_some()) && s.name == *name) else { continue };
            match on.iter_mut().find(|s| s.name == *name) {
                Some(there) => *there = found.clone(),
                None => on.push(found.clone()),
            }
        }
        on
    }
    fn servers(&self) -> Vec<McpServer> {
        let mut on: Vec<McpServer> = self.own_servers.iter().filter(|s| s.enabled).cloned().collect();
        for g in self.global_servers.iter().filter(|g| g.enabled && self.is_on(&g.id) && !(self.project && g.name == GOOGLE_SERVER)) {
            if !on.iter().any(|s| s.name == g.name) {
                on.push(g.clone());
            }
        }
        on
    }
}
fn project_skills(app: &Inner, c: &Connection, project: &str) -> Res<Vec<SkillRow>> {
    Ok(Inventory::read(app, c, &Scope::Project { id: project, thread: None, learning: false })?.skills(&[]))
}

fn learning_skills() -> Vec<String> {
    LEARNING_SKILLS.map(str::to_owned).to_vec()
}
fn extra_of(c: &Connection, task: &Task) -> Res<Vec<String>> {
    if kind::of(task) == Thread::Learning {
        return Ok(learning_skills());
    }
    Ok(if task.kind == TaskKind::Review { repo::thread_tools(c, &task.id)?.skills } else { vec![] })
}

fn thread_dir(app: &Inner, task: &Task) -> PathBuf {
    let owner = task.project_id.as_ref().map_or_else(|| app.dir.profile(&task.profile_id), |p| app.dir.project(p));
    owner.join("agent-threads").join(&task.id)
}
pub fn remove_thread_skills(app: &Inner, task: &Task) {
    let _ = std::fs::remove_dir_all(thread_dir(app, task));
}

/// What a run of a task's is given; `sync` writes its skills to the folder it reads them from.
pub fn for_run(app: &Inner, task: &Task, sync: bool) -> Res<RunTools> {
    let Some(scope) = scope_of(task) else { return Ok(RunTools::default()) };
    let (skills, servers, off, root) = app.read(|t| {
        let inv = Inventory::read(app, t, &scope)?;
        let mut servers = inv.servers();
        Ok(match scope {
            Scope::Project { id, thread, learning } => {
                let own = thread.map_or_else(|| Ok(repo::ThreadTools::default()), |x| repo::thread_tools(t, x))?;
                let extra = if learning { learning_skills() } else { own.skills };
                let mut off = repo::overrides(t, id)?;
                servers.retain(|s| !own.disabled_mcp_servers.contains(&s.name));
                off.disabled_mcp_servers.extend(own.disabled_mcp_servers);
                let root = if thread.is_some() && !extra.is_empty() { thread_dir(app, task) } else { app.dir.project(id).join("agent") };
                (inv.skills(&extra), servers, off, root)
            }
            Scope::Profile { learning: Some(_), .. } => {
                servers.retain(|s| s.name != GOOGLE_SERVER);
                (inv.skills(&learning_skills()), servers, Overrides::default(), thread_dir(app, task))
            }
            Scope::Profile { id, learning: None } => (inv.skills(&[]), servers, Overrides::default(), app.dir.profile(id).join("agent")),
        })
    })?;
    if sync {
        files::sync(&root.join(".claude/skills"), &skills, &app.dir.file("skill-sources"));
    }
    let off_skills = off.disabled_skills.iter().filter(|n| checks::is_other_skill(n)).map(|n| format!("Skill({n})"));
    Ok(RunTools {
        skills_dir: (!skills.is_empty()).then(|| root.to_string_lossy().into_owned()),
        mcp_servers: servers.iter().map(|s| (s.name.clone(), json!(s.config))).collect(),
        allowed: servers.iter().filter(|s| s.auto_allow).map(|s| tool_prefix(&s.name)).collect(),
        disallowed: off_skills.chain(off.disabled_mcp_servers.iter().map(|n| tool_prefix(n))).collect(),
    })
}

fn merge<T>(fresh: Vec<T>, old: Vec<T>, name: impl Fn(&T) -> Option<String>, at: impl Fn(&T) -> &str, cutoff: &str) -> Vec<T> {
    let mut all = fresh;
    for o in old {
        if at(&o) > cutoff && !all.iter().any(|v| name(v) == name(&o)) {
            all.push(o);
        }
    }
    all.sort_by_key(name);
    all
}
/// Takes in the skills and servers an agent of a project's said it has when it started.
pub fn record_seen(app: &Inner, t: &Tx<'_>, task: &str, init: &Value) -> Res<()> {
    let Some(task) = task_repo::get(t, task)? else { return Ok(()) };
    let Some(project) = task.project_id.as_deref() else { return Ok(()) };
    let extra = extra_of(t, &task)?;
    let at = time::now();
    let cutoff = time::iso(time::now_ms() - SEEN_DAYS * 86_400_000);
    let mut o = repo::overrides(t, project)?;
    let before = o.seen.remove(task.claude_config_id.as_deref().unwrap_or_default());
    let (old_skills, old_servers) = before.map_or_else(|| (vec![], vec![]), |s| (s.skills, s.mcp_servers));
    let listed = |key: &str| init[key].as_array().into_iter().flatten();
    let skills = listed("skills").filter_map(Value::as_str).filter(|s| !extra.iter().any(|e| e == s));
    let skills = skills.map(|name| SeenToolsSkill { name: name.to_owned(), at: at.clone() }).collect();
    let word = |s: &Value, key: &str| s[key].as_str().map(str::to_owned);
    let servers = listed("mcp_servers").filter(|s| !s["name"].as_str().is_some_and(checks::is_board));
    let servers = servers.map(|s| SeenToolsMcpServer { name: word(s, "name"), status: word(s, "status"), source: word(s, "source"), at: at.clone() }).collect();
    let seen = SeenTools {
        skills: merge(skills, old_skills, |s: &SeenToolsSkill| Some(s.name.clone()), |s| &s.at, &cutoff),
        mcp_servers: merge(servers, old_servers, |s: &SeenToolsMcpServer| s.name.clone(), |s| &s.at, &cutoff),
        board_skills: Some(project_skills(app, t, project)?.into_iter().map(|s| s.name).collect()),
        at,
    };
    o.seen.insert(task.claude_config_id.clone().unwrap_or_default(), seen);
    repo::save_overrides(t, project, &o)
}
/// Takes in the output styles Claude Code said it has.
pub fn record_styles(app: &Inner, task: &str, response: &Value) {
    let Some(available) = response["available_output_styles"].as_array() else { return };
    let available = available.iter().filter_map(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned).collect();
    let styles = Styles { current: response["output_style"].as_str().map(str::to_owned), available };
    app.tools.styles.lock().unwrap_or_else(PoisonError::into_inner).insert(task.to_owned(), styles);
}

/// The output style a task's agent starts with, by the task, its project or its profile.
pub fn style_of(task: &Task, project: Option<&Project>, profile: Option<&Profile>) -> Option<String> {
    let named = |s: Option<&String>| s.and_then(|s| crate::platform::text::some(s));
    named(task.output_style.as_ref()).or_else(|| {
        if task.kind == TaskKind::Review {
            return None;
        }
        named(project.and_then(|p| p.output_style.as_ref())).or_else(|| named(profile.and_then(|p| p.default_output_style.as_ref())))
    })
}
/// The style of a name, however its letters are cased.
pub fn style_named(styles: &[TaskSkill], name: &str) -> Option<String> {
    let like = |s: &&TaskSkill| s.name.to_lowercase() == name.to_lowercase();
    styles.iter().find(|s| s.name == name).or_else(|| styles.iter().find(like)).map(|s| s.name.clone())
}

/// What a task's composer offers: its agent's skills, and its output styles.
pub async fn of_task(app: &App, id: &str) -> Res<TaskSkills> {
    let (task, config, places, board, off, o) = app.read(|t| {
        let task = task_repo::need(t, id)?;
        let config = match &task.claude_config_id {
            Some(own) => crate::profiles::configs::get(t, own)?,
            None if task.session_id.is_some() => None,
            None => None,
        };
        let config = match config {
            None if task.claude_config_id.is_some() || task.session_id.is_none() => {
                match task_repo::configs(t, &task.profile_id, task.project_id.as_deref())?.first() {
                    Some(first) => crate::profiles::configs::get(t, first)?,
                    None => None,
                }
            }
            found => found,
        };
        let places = found::places(app, t, &task)?;
        let extra = extra_of(t, &task)?;
        let (mut board, mut off, mut o) = (vec![], vec![], Overrides::default());
        if let Some(scope) = scope_of(&task) {
            let inv = match scope {
                Scope::Project { id, .. } => {
                    o = repo::overrides(t, id)?;
                    Inventory::read(app, t, &Scope::Project { id, thread: None, learning: false })?
                }
                Scope::Profile { .. } => Inventory::read(app, t, &scope)?,
            };
            board = inv.skills(&extra);
            off = inv.own_skills.iter().chain(&inv.global_skills).map(|s| s.name.clone()).filter(|n| !board.iter().any(|s| s.name == *n)).collect();
        }
        Ok((task, config, places, board, off, o))
    })?;
    let agent = config.as_ref().map_or(Agent::Claude, |c| c.agent);
    match (agent, &config) {
        (Agent::Acp, _) => return Ok(TaskSkills { agent, ..TaskSkills::default() }),
        (Agent::Codex, Some(config)) => {
            let found = crate::agents::codex::queries::skills(app, config, &places.cwd).await.unwrap_or_else(|why| {
                crate::warn!("agents", "listing Codex skills: {why}");
                vec![]
            });
            return Ok(TaskSkills { agent, skills: found::with_board(found, &board, true, &o.disabled_skills), ..TaskSkills::default() });
        }
        _ => {}
    }
    let dir = crate::profiles::configs::claude_dir(config.as_ref().map_or("", |c| &c.config_dir), &app.config.home);
    let seen = o.seen.get(config.as_ref().map_or("", |c| c.id.as_str()));
    let last_run = found::last_run(seen, &board, &off);
    let found = found::claude(&dir, &places, &last_run);
    let reported = app.tools.styles.lock().unwrap_or_else(PoisonError::into_inner).get(&task.id).cloned();
    Ok(TaskSkills {
        agent: Agent::Claude,
        skills: found::with_board(found, &board, false, &o.disabled_skills),
        output_styles: Some(found::styles(reported.as_ref(), &[format!("{dir}/output-styles"), format!("{}/.claude/output-styles", places.cwd)])),
        output_style: reported.and_then(|r| r.current),
    })
}

fn wired(rows: &[SkillRow]) -> Vec<Skill> {
    rows.iter().map(SkillRow::wire).collect()
}
pub fn global(app: &Inner) -> Res<GlobalAgentTools> {
    app.read(|t| {
        Ok(GlobalAgentTools {
            skills: wired(&global_skills(app, t)?),
            mcp_servers: repo::servers(t, None)?,
            skill_sources: repo::sources(t)?,
            profile_switches: repo::profile_switches(t)?,
        })
    })
}
fn profile_of(c: &Connection, project: &str) -> Res<String> {
    repo::project_profile(c, project)?.ok_or_else(|| not_found("project", project))
}
fn check_owner(c: &Connection, owner: Option<&str>) -> Res<()> {
    owner.map_or(Ok(()), |p| profile_of(c, p).map(drop))
}
pub fn project(app: &Inner, id: &str) -> Res<ProjectAgentTools> {
    app.read(|t| {
        let profile = profile_of(t, id)?;
        let o = repo::overrides(t, id)?;
        Ok(ProjectAgentTools {
            skills: wired(&repo::skills(t, Some(id))?),
            mcp_servers: repo::servers(t, Some(id))?,
            disabled_skills: o.disabled_skills,
            disabled_mcp_servers: o.disabled_mcp_servers,
            seen: o.seen,
            global_skills: wired(&global_skills(app, t)?),
            global_mcp_servers: repo::servers(t, None)?,
            skill_sources: repo::sources(t)?,
            profile_switches: repo::switches(t, "profile", &profile)?,
            project_switches: repo::switches(t, "project", id)?,
        })
    })
}
pub fn update_project(app: &Inner, id: &str, patch: &ProjectAgentToolsPatch) -> Res<ProjectAgentTools> {
    let tidy = |given: &[String]| {
        let mut all: Vec<String> = given.iter().filter_map(|n| crate::platform::text::some(n)).collect();
        all.sort();
        all.dedup();
        all
    };
    app.tx(|t| {
        profile_of(t, id)?;
        let mut o = repo::overrides(t, id)?;
        if let Some(given) = &patch.disabled_skills {
            let given = tidy(given);
            checks::disabled_skills(&o.disabled_skills, &given)?;
            o.disabled_skills = given;
        }
        if let Some(given) = &patch.disabled_mcp_servers {
            let given = tidy(given);
            if given.iter().any(|n| checks::is_board(n)) {
                return Err(invalid("disabled_mcp_servers", "huntaway can't be turned off"));
            }
            o.disabled_mcp_servers = given;
        }
        repo::save_overrides(t, id, &o)
    })?;
    project(app, id)
}

fn changed(t: &Tx<'_>, owner: Option<&str>) {
    if owner.is_none() {
        t.emit(json!({"type": "agent_tools_changed"}));
    }
}
pub fn set_switch(app: &Inner, s: &AgentToolSwitch) -> Res<()> {
    app.tx(|t| {
        let scope = s.scope.as_str();
        match s.scope {
            SwitchScope::Profile => crate::profiles::need(t, &s.scope_id).map(drop)?,
            SwitchScope::Project => profile_of(t, &s.scope_id).map(drop)?,
        }
        let items = if let Some(id) = &s.item_id {
            let there = id.starts_with(BUILT_IN) && global_skills(app, t)?.iter().any(|x| x.id == *id);
            if !there && repo::skill(t, None, id).is_err() && repo::server(t, None, id).is_err() {
                return Err(not_found("global skill or MCP server", id));
            }
            vec![id.clone()]
        } else if let Some(id) = &s.source_id {
            repo::source(t, id)?;
            repo::skills_of_source(t, id)?.into_iter().map(|x| x.id).collect()
        } else {
            return Err(invalid("item_id", "item_id or source_id is needed"));
        };
        for item in items {
            repo::set_switch(t, scope, &s.scope_id, &item, s.enabled)?;
        }
        changed(t, (s.scope == SwitchScope::Project).then_some(&*s.scope_id));
        Ok(())
    })
}

fn unique(c: &Connection, table: &str, owner: Option<&str>, name: &str, except: Option<&str>) -> Res<()> {
    if !repo::is_taken(c, table, owner, name, except)? {
        return Ok(());
    }
    let place = if owner.is_some() { "in this project" } else { "on this host" };
    Err(conflict(ConflictReason::DuplicateName, format!("there's already one named {name} {place}")))
}
/// Forgets that agents had a skill of the board's which is gone, so that it isn't shown as one of their own.
fn forget(app: &Inner, c: &Connection, owner: Option<&str>, name: &str) -> Res<()> {
    let projects = owner.map_or_else(|| repo::projects_with_overrides(c), |p| Ok(vec![p.to_owned()]))?;
    for id in projects {
        if project_skills(app, c, &id)?.iter().any(|s| s.name == name) {
            continue;
        }
        let mut o = repo::overrides(c, &id)?;
        for seen in o.seen.values_mut() {
            seen.skills.retain(|s| s.name != name);
            if let Some(board) = &mut seen.board_skills {
                board.retain(|n| n != name);
            }
        }
        repo::save_overrides(c, &id, &o)?;
    }
    Ok(())
}
fn not_built_in(owner: Option<&str>, id: &str) -> Res<()> {
    if owner.is_none() && id.starts_with(BUILT_IN) { Err(checks::built_in()) } else { Ok(()) }
}

pub fn add_skill(app: &Inner, owner: Option<&str>, input: &SkillInput) -> Res<Skill> {
    let content = input.content.clone().unwrap_or_default();
    app.tx(|t| {
        check_owner(t, owner)?;
        let name = checks::skill(&content)?.name;
        unique(t, SKILLS, owner, &name, None)?;
        let (id, at) = (uuid(), time::now());
        let cols = Cols::new().set("id", &id).set("project_id", owner).set("name", &name).set("content", &content);
        t.insert(SKILLS, &cols.set("enabled", input.enabled.unwrap_or(true)).set("created_at", &at).set("updated_at", &at))?;
        changed(t, owner);
        Ok(repo::skill(t, owner, &id)?.wire())
    })
}
pub fn update_skill(app: &Inner, owner: Option<&str>, id: &str, input: &SkillInput) -> Res<Skill> {
    not_built_in(owner, id)?;
    app.tx(|t| {
        let before = repo::skill(t, owner, id)?;
        let mut cols = Cols::new().set("enabled", input.enabled.unwrap_or(before.enabled)).set("updated_at", time::now());
        let mut name = before.name.clone();
        if let Some(content) = &input.content {
            if before.source_id.is_some() {
                return Err(invalid("content", "this skill comes from a skill source: change it in its repository, then update the source"));
            }
            name = checks::skill(content)?.name;
            unique(t, SKILLS, owner, &name, Some(id))?;
            cols = cols.set("name", &name).set("content", content);
        }
        t.update(SKILLS, id, &cols)?;
        if name != before.name {
            forget(app, t, owner, &before.name)?;
        }
        changed(t, owner);
        Ok(repo::skill(t, owner, id)?.wire())
    })
}
pub fn remove_skill(app: &Inner, owner: Option<&str>, id: &str) -> Res<()> {
    not_built_in(owner, id)?;
    app.tx(|t| {
        let skill = repo::skill(t, owner, id)?;
        if skill.source_id.is_some() {
            return Err(invalid("id", "this skill comes from a skill source: remove the source to delete its skills"));
        }
        repo::remove(t, SKILLS, owner, id)?;
        changed(t, owner);
        forget(app, t, owner, &skill.name)
    })
}

pub fn add_server(app: &Inner, owner: Option<&str>, input: &McpServerInput) -> Res<McpServer> {
    let name = input.name.as_deref().unwrap_or_default().trim();
    app.tx(|t| {
        check_owner(t, owner)?;
        checks::server_name(name)?;
        let config = checks::server_config(input.config.as_ref())?;
        unique(t, SERVERS, owner, name, None)?;
        let (id, at) = (uuid(), time::now());
        let cols = Cols::new().set("id", &id).set("project_id", owner).set("name", name).set("config", to_json(&config));
        let cols = cols.set("enabled", input.enabled.unwrap_or(true)).set("auto_allow", input.auto_allow.unwrap_or(false));
        t.insert(SERVERS, &cols.set("created_at", &at).set("updated_at", &at))?;
        changed(t, owner);
        repo::server(t, owner, &id)
    })
}
pub fn update_server(app: &Inner, owner: Option<&str>, id: &str, input: &McpServerInput) -> Res<McpServer> {
    app.tx(|t| {
        let before = repo::server(t, owner, id)?;
        let mut cols = Cols::new().set("updated_at", time::now());
        cols.put("enabled", input.enabled.unwrap_or(before.enabled));
        cols.put("auto_allow", input.auto_allow.unwrap_or(before.auto_allow));
        if let Some(name) = input.name.as_deref().map(str::trim) {
            checks::server_name(name)?;
            unique(t, SERVERS, owner, name, Some(id))?;
            cols.put("name", name);
        }
        if input.config.as_ref().is_some_and(|c| !c.is_null()) {
            cols.put_json("config", &checks::server_config(input.config.as_ref())?);
        }
        t.update(SERVERS, id, &cols)?;
        changed(t, owner);
        repo::server(t, owner, id)
    })
}
pub fn remove_server(app: &Inner, owner: Option<&str>, id: &str) -> Res<()> {
    app.tx(|t| {
        if !repo::remove(t, SERVERS, owner, id)? {
            return Err(not_found("MCP server", id));
        }
        changed(t, owner);
        Ok(())
    })
}

fn source_failed(why: impl Into<String>) -> Error {
    external("git", why)
}
struct Fetched {
    dir: PathBuf,
    commit: String,
    found: Vec<files::Found>,
    notes: Vec<String>,
}
async fn clone(url: &str, at: Option<&str>, dest: &Path) -> Res<String> {
    let mut git = proc("git").args(["clone", "--depth", "1", "--single-branch", "--no-tags", "--quiet"]);
    if let Some(at) = at {
        git = git.args(["--branch", at]);
    }
    let own_ssh = ["GIT_SSH_COMMAND", "GIT_SSH"].iter().any(|v| std::env::var_os(v).is_some());
    if !own_ssh {
        git = git.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let git = git.arg("--").arg(url).arg(dest.to_string_lossy()).env("GIT_ALLOW_PROTOCOL", "https:http:ssh:git:file").env("GIT_TERMINAL_PROMPT", "0");
    let out = git
        .limit(CLONE_TIMEOUT)
        .run()
        .await
        .map_err(|why| source_failed(if why.starts_with("timed out") { format!("cloning {url} took more than 180 seconds") } else { why }))?;
    if !out.ok() {
        let lines: Vec<&str> = out.stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let why = lines[lines.len().saturating_sub(3)..].join(" ");
        let private = " (the repository may not exist, or it's private and this host has no git credentials for it)";
        let hint = if why.contains("terminal prompts disabled") { private } else { "" };
        return Err(source_failed(format!("couldn't clone {url}{}: {why}{hint}", at.map(|r| format!(" at {r}")).unwrap_or_default())));
    }
    let head = proc("git").arg("-C").arg(dest.to_string_lossy()).args(["rev-parse", "HEAD"]).run().await;
    Ok(head.map(|o| o.stdout.trim().to_owned()).unwrap_or_default())
}
async fn fetch(app: &Inner, id: &str, url: &str, at: Option<&str>, subdir: Option<&str>) -> Res<Fetched> {
    let root = app.dir.file("skill-sources");
    let dir = root.join(format!("{id}.new"));
    let _ = std::fs::create_dir_all(&root);
    let _ = std::fs::remove_dir_all(&dir);
    let got = async {
        let commit = clone(url, at, &dir).await?;
        let (found, notes) = files::discover(&dir, subdir)?;
        Ok(Fetched { dir: dir.clone(), commit, found, notes })
    };
    let got = got.await;
    if got.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    got
}
fn install(app: &Inner, id: &str, dir: &Path) -> Res<()> {
    let root = app.dir.file("skill-sources");
    let (live, old) = (root.join(id), root.join(format!("{id}.old")));
    let _ = std::fs::remove_dir_all(&old);
    let _ = std::fs::rename(&live, &old);
    if let Err(e) = std::fs::rename(dir, &live) {
        let _ = std::fs::rename(&old, &live);
        return Err(source_failed(format!("couldn't put the clone in place: {e}")));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}
/// Takes a source's skills in; what is to be said of those left out.
fn take(app: &Inner, t: &Tx<'_>, id: &str, fetched: Fetched) -> Res<Vec<String>> {
    let others: Vec<String> = repo::skills(t, None)?.into_iter().filter(|s| s.source_id.as_deref() != Some(id)).map(|s| s.name).collect();
    let plan = repo::plan(&repo::skills_of_source(t, id)?, fetched.found, fetched.notes, |name| others.iter().any(|o| o == name));
    repo::apply(t, id, &plan, &time::now())?;
    for name in &plan.forget {
        forget(app, t, None, name)?;
    }
    Ok(plan.notes)
}
fn synced(t: &Tx<'_>, id: &str) -> Res<SkillSourceSynced> {
    Ok(SkillSourceSynced { source: repo::source(t, id)?, skills: wired(&repo::skills_of_source(t, id)?) })
}

pub async fn add_source(app: &Inner, url: &str, at: Option<&str>, subdir: Option<&str>) -> Res<SkillSourceSynced> {
    let (url, at, subdir) = (checks::url(url)?, checks::git_ref(at)?, checks::subdir(subdir)?);
    let _one = app.tools.syncing.lock().await;
    if app.read(|t| repo::sources(t))?.iter().any(|s| s.url == url && s.r#ref == at && s.subdir == subdir) {
        return Err(conflict(ConflictReason::DuplicateName, "that repository is already added: update it instead"));
    }
    let id = uuid();
    let fetched = fetch(app, &id, &url, at.as_deref(), subdir.as_deref()).await?;
    install(app, &id, &fetched.dir)?;
    let added = app.tx(|t| {
        let now = time::now();
        let cols = Cols::new().set("id", &id).set("url", &url).set("git_ref", at.as_deref()).set("subdir", subdir.as_deref());
        let cols = cols.set("name", checks::source_name(&url)).set("commit_sha", &fetched.commit).set("synced_at", &now);
        t.insert("skill_sources", &cols.set("notes", "[]").set("created_at", &now))?;
        let notes = take(app, t, &id, fetched)?;
        if repo::skills_of_source(t, &id)?.is_empty() {
            let why = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join("; ")) };
            let place = subdir.as_ref().map(|d| format!("/{d}")).unwrap_or_default();
            return Err(invalid("url", format!("no skills found in {url}{place}: a skill is a folder with a SKILL.md{why}")));
        }
        t.update("skill_sources", &id, &Cols::new().json("notes", &notes))?;
        changed(t, None);
        synced(t, &id)
    });
    if added.is_err() {
        let _ = std::fs::remove_dir_all(app.dir.file("skill-sources").join(&id));
    }
    added
}
pub async fn update_source(app: &Inner, id: &str) -> Res<SkillSourceSynced> {
    let _one = app.tools.syncing.lock().await;
    let source = app.read(|t| repo::source(t, id))?;
    let fetched = match fetch(app, id, &source.url, source.r#ref.as_deref(), source.subdir.as_deref()).await {
        Ok(fetched) => fetched,
        Err(e) => {
            app.tx(|t| t.update("skill_sources", id, &Cols::new().set("error", e.text())))?;
            return Err(e);
        }
    };
    install(app, id, &fetched.dir)?;
    app.tx(|t| {
        let cols = Cols::new().set("commit_sha", &fetched.commit).set("synced_at", time::now()).set("error", None::<String>);
        let notes = take(app, t, id, fetched)?;
        t.update("skill_sources", id, &cols.json("notes", &notes))?;
        changed(t, None);
        synced(t, id)
    })
}
pub async fn remove_source(app: &Inner, id: &str) -> Res<()> {
    let _one = app.tools.syncing.lock().await;
    app.tx(|t| {
        repo::source(t, id)?;
        let skills = repo::skills_of_source(t, id)?;
        t.run("DELETE FROM skill_sources WHERE id = ?", [id])?;
        changed(t, None);
        skills.iter().try_for_each(|s| forget(app, t, None, &s.name))
    })?;
    let _ = std::fs::remove_dir_all(app.dir.file("skill-sources").join(id));
    Ok(())
}

/// Clones the sources that came without their files (from another host), and removes the clones of those that went.
pub async fn catch_up(app: &Inner) -> Res<()> {
    let sources = app.read(|t| repo::sources(t))?;
    for s in sources.iter().filter(|s| s.commit.as_deref() == Some("")) {
        if let Err(e) = update_source(app, &s.id).await {
            crate::warn!("agents", "the skills of {}: {e}", s.url);
        }
    }
    let _one = app.tools.syncing.lock().await;
    let ids: Vec<String> = app.read(|t| repo::sources(t))?.into_iter().map(|s| s.id).collect();
    let root = app.dir.file("skill-sources");
    for name in files::names(&root).into_iter().filter(|n| !n.contains('.') && !ids.contains(n)) {
        let _ = std::fs::remove_dir_all(root.join(name));
    }
    Ok(())
}
pub async fn catching_up(app: App) -> Res<()> {
    loop {
        let mut watch = app.events.watch(None);
        catch_up(&app).await?;
        loop {
            match watch.live.recv().await {
                Some(e) if e["type"] == "agent_tools_changed" => catch_up(&app).await?,
                Some(_) => {}
                None => break,
            }
        }
    }
}

pub type Seen = BTreeMap<String, SeenTools>;

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, name: &str, project: bool, enabled: bool) -> SkillRow {
        SkillRow { id: id.into(), name: name.into(), project_id: project.then(|| "p".into()), enabled, ..SkillRow::default() }
    }

    #[test]
    fn what_is_on() {
        let inv = Inventory {
            project: true,
            own_skills: vec![row("1", "fix", true, true), row("2", "off", true, false)],
            global_skills: vec![row("3", "fix", false, true), row("4", "docs", false, true), row("5", "quiz", false, true), row("6", "no", false, true)],
            global_servers: vec![McpServer { id: "g".into(), name: GOOGLE_SERVER.into(), enabled: true, ..McpServer::default() }],
            profile: [("3", true), ("4", true), ("6", true), ("g", true)].map(|(k, v)| (k.to_owned(), v)).into(),
            of_project: [("6".to_owned(), false)].into(),
            ..Inventory::default()
        };
        let ids = |extra: &[&str]| inv.skills(&extra.iter().map(|e| (*e).to_owned()).collect::<Vec<_>>()).into_iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(ids(&[]), ["1", "4"]);
        assert_eq!(ids(&["quiz", "off", "none"]), ["1", "4", "5", "2"]);
        assert!(inv.servers().is_empty());
    }
}

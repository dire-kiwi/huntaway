//! What is kept alike between hosts: the host's settings, its profiles', and its global skills, servers and sources. A
//! profile and an agent config go by their name, as their ids are each host's own.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rusqlite::Connection;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::agents::tools::{self, checks as tool_checks, repo as tool_repo};
use crate::agents::{approvals, rules};
use crate::app::App;
use crate::contract::types::{AgentConfig, ApprovalRule, EXPERIMENTS, Effort, HostEffort, ImageGenerator, PermissionMode, Profile, Reviewer, TerminalTool};
use crate::error::{Error, Res};
use crate::platform::db::Tx;
use crate::platform::json;
use crate::platform::row::{Cols, Rows, json as to_json};
use crate::platform::text::{some, uri_component, uuid};
use crate::platform::time;
use crate::profiles::checks::{self, Reviewing};
use crate::profiles::{self, Moves, configs};
use crate::settings::store;

/// Why a value isn't taken here.
pub enum No {
    Refused(String),
    Failed(Error),
}
impl<E: Into<Error>> From<E> for No {
    fn from(e: E) -> Self {
        Self::Failed(e.into())
    }
}
type Written = Result<(), No>;
fn refuse<T>(why: impl Into<String>) -> Result<T, No> {
    Err(No::Refused(why.into()))
}
/// What a check says, as the reason a value isn't taken.
fn fits<T>(checked: Res<T>) -> Result<T, No> {
    checked.map_err(|e| No::Refused(e.text()))
}
fn as_a<T: DeserializeOwned>(v: &Value, what: &str) -> Result<T, No> {
    serde_json::from_value(v.clone()).map_err(|_| No::Refused(format!("must be {what}")))
}

/// What the clients are told of once it is done, and what is still to be done then.
#[derive(Default)]
pub struct Pass {
    pub settings: bool,
    pub profiles: bool,
    pub tools: bool,
    pub rules: BTreeSet<String>,
    /// Whose threads start with something else now.
    pub moved: Vec<(String, Moves)>,
    pub made: Vec<String>,
    pub deleted: Vec<String>,
}

const PROFILE: &[&str] = &[
    "default_model",
    "default_output_style",
    "assistant_model",
    "assistant_effort",
    "github_account",
    "tint",
    "limit_wait",
    "limit_switch",
    "merge_approval",
    "require_pr_approval",
    "asana_enabled",
    "telemetry",
    "telemetry_titles",
    "agent_access",
];

#[derive(Clone, Debug)]
enum Kind {
    /// A host setting, by its key.
    Global(String),
    /// A profile's own column.
    Profile(String, &'static str),
    Rules(String),
    /// Its reviewers or its summarizers.
    Reviewers(String, &'static str),
    /// The config its assistant or its threads start with.
    Pick(String, &'static str),
    /// Which of the global skills and servers are on in it.
    Switches(String),
    /// Whether it has the config of this name.
    Has(String, String),
    /// Whether there is a profile of this name.
    Exists(String),
    Config(String, &'static str),
    Skill(String),
    Server(String),
    Source(String),
}
#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    kind: Kind,
}

/// The configs of this host, by their id and by their name.
struct Configs(Vec<AgentConfig>);
impl Configs {
    fn of(c: &Connection) -> Res<Self> {
        configs::rows(c).map(Self)
    }
    fn name(&self, id: &str) -> Option<String> {
        self.0.iter().find(|c| c.id == id).map(|c| c.name.clone())
    }
    fn id(&self, name: &str) -> Option<String> {
        self.0.iter().find(|c| c.name == name).map(|c| c.id.clone())
    }
    /// Reviewers with each config's id as something else.
    fn renamed(list: &[Reviewer], to: impl Fn(&str) -> Option<String>) -> Vec<Reviewer> {
        list.iter().map(|r| Reviewer { claude_config_id: r.claude_config_id.as_deref().and_then(&to), ..r.clone() }).collect()
    }
}

fn prefix(profile: &str) -> String {
    format!("profile/{}/", uri_component(profile))
}
fn source_key(url: &str, at: Option<&str>, subdir: Option<&str>) -> String {
    format!("{url}|{}|{}", at.unwrap_or_default(), subdir.unwrap_or_default())
}
/// The names between a prefix and a suffix of what is known.
fn names_between<'a>(known: impl Iterator<Item = &'a String>, before: &str, after: &str, with_slashes: bool) -> BTreeSet<String> {
    let name = |n: &'a String| {
        let part = n.strip_prefix(before)?.strip_suffix(after)?;
        if part.is_empty() || (!with_slashes && part.contains('/')) {
            return None;
        }
        crate::platform::text::uri_decoded(part)
    };
    known.filter_map(name).collect()
}
fn by_name(c: &Connection, name: &str) -> Res<Option<Profile>> {
    Ok(profiles::all(c)?.into_iter().find(|p| p.name == name))
}
/// How much a profile holds that deleting it would lose.
fn holds(c: &Connection, id: &str) -> Res<i64> {
    ["projects", "tasks", "automations", "pens", "docs", "doc_images", "docs_site_connections"]
        .iter()
        .map(|table| c.count(&format!("SELECT COUNT(*) FROM {table} WHERE profile_id = ?"), [id]))
        .sum()
}

/// Everything there is to keep alike here, given the names other hosts know.
pub fn all<'a>(t: &Connection, known: impl Iterator<Item = &'a String> + Clone) -> Res<Vec<Field>> {
    let mut out: Vec<Field> = vec![];
    let mut add = |name: String, kind: Kind| out.push(Field { name, kind });
    let global = ["default_model", "default_effort", "default_permission_mode", "image_generator", "release_prereleases", "terminal_tools"];
    for key in global.iter().map(|k| (*k).to_owned()).chain(EXPERIMENTS.iter().map(|e| format!("experiment_{e}"))) {
        add(format!("global/{key}"), Kind::Global(key));
    }
    let configs = Configs::of(t)?;
    let mut seen = HashSet::new();
    for p in profiles::all(t)? {
        if !seen.insert(p.name.clone()) {
            continue;
        }
        let (id, own) = (&p.id, prefix(&p.name));
        for key in PROFILE {
            add(format!("{own}{key}"), Kind::Profile(id.clone(), key));
        }
        add(format!("{own}approval_rules"), Kind::Rules(id.clone()));
        for key in ["reviewers", "summarizers"] {
            add(format!("{own}{key}"), Kind::Reviewers(id.clone(), key));
        }
        for key in ["assistant_config_id", "threads_config_id"] {
            add(format!("{own}{key}"), Kind::Pick(id.clone(), key));
        }
        add(format!("{own}tool_switches"), Kind::Switches(id.clone()));
        let mut its = names_between(known.clone(), &format!("{own}config/"), "", false);
        its.extend(p.claude_config_ids.iter().filter_map(|id| configs.name(id)));
        for config in its.into_iter().filter(|name| configs.id(name).is_some()) {
            add(format!("{own}config/{}", uri_component(&config)), Kind::Has(id.clone(), config));
        }
        add(format!("{own}exists"), Kind::Exists(p.name));
    }
    for name in names_between(known.clone(), "profile/", "/exists", false).into_iter().filter(|n| !seen.contains(n)) {
        add(format!("{}exists", prefix(&name)), Kind::Exists(name));
    }
    let mut seen = HashSet::new();
    for c in configs.0.iter().filter(|c| seen.insert(&c.name)) {
        for key in ["show_usage", "restart_window"] {
            add(format!("config/{}/{key}", uri_component(&c.name)), Kind::Config(c.id.clone(), key));
        }
    }
    let skills = tool_repo::skills(t, None)?.into_iter().filter(|s| s.source_id.is_none()).map(|s| s.name).collect::<Vec<_>>();
    let servers = tool_repo::servers(t, None)?.into_iter().map(|s| s.name).collect();
    let sources = tool_repo::sources(t)?.iter().map(|s| source_key(&s.url, s.r#ref.as_deref(), s.subdir.as_deref())).collect();
    type OfTools = (&'static str, Vec<String>, fn(String) -> Kind);
    let of_tools: [OfTools; 3] = [("skill/", skills, Kind::Skill), ("mcp_server/", servers, Kind::Server), ("skill_source/", sources, Kind::Source)];
    for (before, here, kind) in of_tools {
        let mut names = names_between(known.clone(), before, "", true);
        names.extend(here);
        for name in names {
            add(format!("{before}{}", uri_component(&name)), kind(name));
        }
    }
    Ok(out)
}

fn one_of(v: &Value, all: impl Iterator<Item = &'static str>) -> Result<Option<String>, No> {
    let all: Vec<&str> = all.collect();
    match v {
        Value::Null => Ok(None),
        Value::String(s) if all.contains(&s.as_str()) => Ok(Some(s.clone())),
        _ => refuse(format!("must be one of {}", all.join(", "))),
    }
}
fn text(v: &Value) -> Result<Option<String>, No> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.clone())),
        _ => refuse("must be a string or null"),
    }
}
fn flag(v: &Value) -> Result<bool, No> {
    v.as_bool().ok_or_else(|| No::Refused("must be true or false".into()))
}

fn global(key: &str, v: &Value) -> Result<Option<String>, No> {
    match key {
        "default_model" => text(v),
        "default_effort" => one_of(v, HostEffort::ALL.iter().map(|e| e.as_str())),
        "default_permission_mode" => one_of(v, PermissionMode::ALL.iter().map(|m| m.as_str())),
        "image_generator" => one_of(v, ImageGenerator::ALL.iter().map(|g| g.as_str())),
        "terminal_tools" => {
            let given = text(v)?;
            if given.as_deref().is_some_and(|t| json::from_str::<Vec<TerminalTool>>(t).is_err()) {
                return refuse("must be a JSON list of {id, name, command}");
            }
            Ok(given)
        }
        _ => one_of(v, std::iter::once("true")),
    }
}
fn profile_column(p: &Profile, key: &'static str, v: &Value) -> Result<Cols, No> {
    let trimmed = || text(v).map(|t| t.as_deref().and_then(some));
    let cols = Cols::new();
    Ok(match key {
        "default_model" | "default_output_style" | "assistant_model" => cols.set(key, trimmed()?),
        "assistant_effort" => cols.set(key, one_of(v, Effort::ALL.iter().map(|e| e.as_str()))?),
        "github_account" => cols.set(key, fits(checks::github_account(text(v)?.as_ref()))?),
        "tint" => cols.set(key, fits(checks::tint(text(v)?.as_ref()))?),
        "agent_access" => cols.json(key, &checks::agent_access(&p.name, &as_a::<Vec<String>>(v, "a list of profile names")?)),
        _ => cols.set(key, flag(v)?),
    })
}

/// The global skills and servers by the names their switches go by, the board's own skills with them.
fn switched(app: &App, t: &Connection) -> Res<Vec<(String, String)>> {
    let skills = tools::global_skills(app, t)?.into_iter().map(|s| (s.id, format!("skill:{}", s.name)));
    Ok(skills.chain(tool_repo::servers(t, None)?.into_iter().map(|s| (s.id, format!("mcp:{}", s.name)))).collect())
}

#[derive(Deserialize)]
struct SkillValue {
    content: String,
    enabled: bool,
}
#[derive(Deserialize)]
struct ServerValue {
    config: Value,
    enabled: bool,
    auto_allow: bool,
}
#[derive(Deserialize)]
struct SourceValue {
    url: String,
    r#ref: Option<String>,
    subdir: Option<String>,
}
#[derive(Deserialize)]
struct RulesValue {
    rules: Vec<ApprovalRule>,
    expiry_minutes: i64,
}
#[derive(Deserialize)]
struct Renamed {
    renamed_to: String,
}

impl Field {
    /// Whether having none here says nothing: it may just never have been here.
    pub fn absent_is_unknown(&self) -> bool {
        matches!(self.kind, Kind::Has(..) | Kind::Exists(_) | Kind::Skill(_) | Kind::Server(_) | Kind::Source(_))
    }

    pub fn read(&self, app: &App, t: &Connection) -> Res<Value> {
        let of_profile = |id: &str, read: &dyn Fn(&Profile) -> Res<Value>| profiles::get(t, id)?.map_or(Ok(Value::Null), |p| read(&p));
        match &self.kind {
            Kind::Global(key) => Ok(store::get(t, key)?.map_or(Value::Null, Value::from)),
            Kind::Profile(id, key) => of_profile(id, &|p| Ok(serde_json::to_value(p)?[*key].take())),
            Kind::Rules(id) => Ok(approvals::saved(t, id)?.map_or(Value::Null, |r| json!({"rules": r.rules, "expiry_minutes": r.expiry_minutes}))),
            Kind::Reviewers(id, key) => of_profile(id, &|p| {
                let configs = Configs::of(t)?;
                let list = if *key == "reviewers" { &p.reviewers } else { &p.summarizers };
                Ok(json!(Configs::renamed(list, |id| configs.name(id))))
            }),
            Kind::Pick(id, key) => of_profile(id, &|p| {
                let pick = if *key == "assistant_config_id" { &p.assistant_config_id } else { &p.threads_config_id };
                Ok(json!(pick.as_deref().and_then(|id| Configs(configs::rows(t).ok()?).name(id))))
            }),
            Kind::Switches(id) => of_profile(id, &|p| {
                let on = tool_repo::switches(t, "profile", &p.id)?;
                let named = switched(app, t)?.into_iter().filter_map(|(id, name)| Some((name, *on.get(&id)?)));
                Ok(json!(named.collect::<BTreeMap<_, _>>()))
            }),
            Kind::Has(id, config) => of_profile(id, &|p| {
                let configs = Configs::of(t)?;
                let has = p.claude_config_ids.iter().any(|id| configs.name(id).as_ref() == Some(config));
                Ok(if has { Value::Bool(true) } else { Value::Null })
            }),
            Kind::Exists(name) => {
                if by_name(t, name)?.is_some() {
                    return Ok(Value::Bool(true));
                }
                let id: Option<String> = t.one("SELECT profile_id FROM profile_former_names WHERE name = ?", [name])?;
                let now = id.map(|id| profiles::get(t, &id)).transpose()?.flatten();
                Ok(now.map_or(Value::Null, |p| json!({"renamed_to": p.name})))
            }
            Kind::Config(id, key) => {
                let config = configs::get(t, id)?;
                Ok(config.map_or(Value::Null, |c| json!(if *key == "show_usage" { c.show_usage } else { c.restart_window })))
            }
            Kind::Skill(name) => Ok(own_skill(t, name)?.map_or(Value::Null, |s| json!({"content": s.content, "enabled": s.enabled}))),
            Kind::Server(name) => {
                let server = tool_repo::servers(t, None)?.into_iter().find(|s| s.name == *name);
                Ok(server.map_or(Value::Null, |s| json!({"config": s.config, "enabled": s.enabled, "auto_allow": s.auto_allow})))
            }
            Kind::Source(key) => Ok(source(t, key)?.map_or(Value::Null, |(_, url, at, subdir)| json!({"url": url, "ref": at, "subdir": subdir}))),
        }
    }

    /// Notes that it changed here, for the clients to be told.
    pub fn note(&self, pass: &mut Pass) {
        match &self.kind {
            Kind::Global(_) => pass.settings = true,
            Kind::Rules(id) => drop(pass.rules.insert(id.clone())),
            Kind::Switches(_) | Kind::Skill(_) | Kind::Server(_) | Kind::Source(_) => pass.tools = true,
            _ => pass.profiles = true,
        }
    }

    pub fn write(&self, app: &App, t: &Tx<'_>, v: &Value, pass: &mut Pass) -> Written {
        let needs = |id: &str| profiles::get(t, id);
        match &self.kind {
            Kind::Global(key) => store::set_as_is(t, key, global(key, v)?.as_deref())?,
            Kind::Profile(id, key) => {
                if let Some(p) = needs(id)? {
                    t.update("profiles", id, &profile_column(&p, key, v)?)?;
                }
            }
            Kind::Rules(id) => {
                let rules = if v.is_null() {
                    None
                } else {
                    let given: RulesValue = as_a(v, "{rules, expiry_minutes}")?;
                    Some(fits(rules::check(&given.rules, given.expiry_minutes))?)
                };
                t.run("UPDATE profiles SET approval_rules = ? WHERE id = ?", rusqlite::params![rules.as_ref().and_then(to_json), id])?;
            }
            Kind::Reviewers(id, key) => {
                let Some(p) = needs(id)? else { return Ok(()) };
                let configs = Configs::of(t)?;
                let given: Option<Vec<Reviewer>> = as_a(v, "a list of reviewers")?;
                let given = given.map(|list| Configs::renamed(&list, |name| configs.id(name)));
                let summarizers = *key == "summarizers";
                let ids = configs.0.iter().map(|c| c.id.clone()).collect();
                let saved = if summarizers { &p.summarizers } else { &p.reviewers }.iter().collect();
                let with = Reviewing { saved, configs: &ids, defaults_too: true };
                let list = fits(checks::reviewers_value(given.as_ref(), &with, summarizers))?;
                t.update("profiles", id, &Cols::new().json(key, &list))?;
            }
            Kind::Pick(id, key) => {
                let Some(p) = needs(id)? else { return Ok(()) };
                let Some(name) = text(v).or_else(|_| refuse("must be a config's name or null"))? else {
                    t.update("profiles", id, &Cols::new().set(key, None::<String>))?;
                    return Ok(());
                };
                let Some(config) = Configs::of(t)?.id(&name) else { return refuse(format!("there's no config {name} on this host")) };
                if !p.claude_config_ids.contains(&config) {
                    return refuse(format!("{name} isn't one of the profile's configs here"));
                }
                t.update("profiles", id, &Cols::new().set(key, config))?;
            }
            Kind::Switches(id) => {
                let want: Option<BTreeMap<String, bool>> = as_a(v, "{skill:<name> or mcp:<name>: on}")?;
                let (want, have) = (want.unwrap_or_default(), tool_repo::switches(t, "profile", id)?);
                for (item, name) in switched(app, t)? {
                    let on = want.get(&name).copied();
                    if on != have.get(&item).copied() {
                        tool_repo::set_switch(t, "profile", id, &item, on)?;
                    }
                }
            }
            Kind::Has(id, config) => return has(t, id, config, v, pass),
            Kind::Exists(name) => return exists(t, name, v, pass),
            Kind::Config(id, key) => drop(t.update("agent_configs", id, &Cols::new().set(key, flag(v)?))?),
            Kind::Skill(name) => return skill(t, name, v),
            Kind::Server(name) => return server(t, name, v),
            Kind::Source(key) => {
                let there = source(t, key)?;
                if v.is_null() {
                    if let Some((id, ..)) = there {
                        t.run("DELETE FROM agent_skills WHERE source_id = ?", [&id])?;
                        t.run("DELETE FROM skill_sources WHERE id = ?", [&id])?;
                    }
                } else if there.is_none() {
                    let given: SourceValue = as_a(v, "{url, ref, subdir}")?;
                    let checked = tool_checks::url(&given.url)
                        .and_then(|url| Ok((url, tool_checks::git_ref(given.r#ref.as_deref())?, tool_checks::subdir(given.subdir.as_deref())?)));
                    let Ok((url, at, subdir)) = checked else { return refuse("isn't a repository this host takes") };
                    if source_key(&url, at.as_deref(), subdir.as_deref()) != *key {
                        return refuse("names another source");
                    }
                    // Without a commit, it is fetched once this is done.
                    let cols = Cols::new().set("id", uuid()).set("url", &url).set("git_ref", at).set("subdir", subdir);
                    let cols = cols.set("name", tool_checks::source_name(&url)).set("commit_sha", "").set("notes", "[]");
                    t.insert("skill_sources", &cols.set("created_at", time::now()))?;
                }
            }
        }
        Ok(())
    }
}

/// Gives a profile a config by its name, or takes it from it.
fn has(t: &Tx<'_>, id: &str, config: &str, v: &Value, pass: &mut Pass) -> Written {
    let Some(before) = profiles::get(t, id)? else { return Ok(()) };
    let configs = Configs::of(t)?;
    let mut ids = before.claude_config_ids.clone();
    match v {
        Value::Bool(true) => {
            let Some(config) = configs.id(config) else { return refuse(format!("there's no config {config} on this host")) };
            if !ids.contains(&config) {
                ids.push(config);
            }
        }
        Value::Null => ids.retain(|id| configs.name(id).as_deref() != Some(config)),
        _ => return refuse("must be true or null"),
    }
    if ids == before.claude_config_ids {
        return Ok(());
    }
    let stays = |pick: &Option<String>| pick.clone().filter(|p| ids.contains(p));
    let assistant = stays(&before.assistant_config_id);
    let agents: HashMap<_, _> = configs.0.iter().map(|c| (c.id.clone(), c.agent)).collect();
    let moved = profiles::assistant_agent_moved((&before.claude_config_ids, before.assistant_config_id.as_deref()), (&ids, assistant.as_deref()), &agents);
    let mut cols = Cols::new().json("claude_config_ids", &ids).set("assistant_config_id", &assistant);
    cols.put("threads_config_id", stays(&before.threads_config_id));
    if moved {
        cols.put("assistant_model", None::<String>);
        cols.put("assistant_effort", None::<String>);
    }
    t.update("profiles", id, &cols)?;
    if let Some(after) = profiles::get(t, id)? {
        pass.moved.push((id.to_owned(), profiles::moves(&before, &after)));
    }
    Ok(())
}

/// Makes a profile of a name, renames it or deletes it, when it holds nothing here.
fn exists(t: &Tx<'_>, name: &str, v: &Value, pass: &mut Pass) -> Written {
    let there = by_name(t, name)?;
    let in_another_case = |name: &str, but: Option<&str>| -> Res<bool> {
        Ok(profiles::all(t)?.iter().any(|p| Some(p.id.as_str()) != but && p.name.to_lowercase() == name.to_lowercase()))
    };
    if *v == Value::Bool(true) {
        if there.is_some() {
            return Ok(());
        }
        if in_another_case(name, None)? {
            return refuse("a profile of that name in another case is here");
        }
        let id = uuid();
        profiles::insert(t, &id, Cols::new().set("name", name).set("claude_config_ids", "[]"))?;
        pass.made.push(id);
        return Ok(());
    }
    let renamed = if v.is_null() { None } else { Some(as_a::<Renamed>(v, "true, null or {renamed_to}")?.renamed_to) };
    let Some(profile) = there else { return Ok(()) };
    let Some(to) = renamed else {
        if holds(t, &profile.id)? > 0 {
            return refuse("it holds projects, tasks, automations, pens or documents on this host, which sync doesn't delete");
        }
        t.run("DELETE FROM profiles WHERE id = ?", [&profile.id])?;
        pass.deleted.push(profile.id);
        return Ok(());
    };
    if let Some(other) = by_name(t, &to)? {
        if holds(t, &other.id)? > 0 {
            return refuse(format!("a profile {to} that holds work here is here too"));
        }
        t.run("DELETE FROM profiles WHERE id = ?", [&other.id])?;
        pass.deleted.push(other.id);
    } else if in_another_case(&to, Some(&profile.id))? {
        return refuse(format!("a profile {to} in another case is here"));
    }
    t.update("profiles", &profile.id, &Cols::new().set("name", &to))?;
    profiles::renamed(t, &profile.id, name)?;
    Ok(())
}

fn own_skill(t: &Connection, name: &str) -> Res<Option<tool_repo::SkillRow>> {
    Ok(tool_repo::skills(t, None)?.into_iter().find(|s| s.name == name && s.source_id.is_none()))
}
type Source = (String, String, Option<String>, Option<String>);
fn source(t: &Connection, key: &str) -> Res<Option<Source>> {
    let all = tool_repo::sources(t)?.into_iter().map(|s| (s.id, s.url, s.r#ref, s.subdir));
    Ok(all.into_iter().find(|(_, url, at, subdir)| source_key(url, at.as_deref(), subdir.as_deref()) == key))
}
fn skill(t: &Tx<'_>, name: &str, v: &Value) -> Written {
    let there = own_skill(t, name)?;
    if v.is_null() {
        if let Some(s) = there {
            tool_repo::remove(t, "agent_skills", None, &s.id)?;
        }
        return Ok(());
    }
    let given: SkillValue = as_a(v, "{content, enabled}")?;
    let named = fits(tool_checks::skill(&given.content))?.name;
    if named != name {
        return refuse(format!("names the skill {named}, not {name}"));
    }
    let now = time::now();
    let cols = Cols::new().set("content", &given.content).set("enabled", given.enabled).set("updated_at", &now);
    if let Some(s) = there {
        t.update("agent_skills", &s.id, &cols)?;
        return Ok(());
    }
    if tool_repo::is_taken(t, "agent_skills", None, name, None)? {
        return refuse("a skill source on this host has a skill of that name");
    }
    t.insert("agent_skills", &cols.set("id", uuid()).set("name", name).set("created_at", &now))?;
    Ok(())
}
fn server(t: &Tx<'_>, name: &str, v: &Value) -> Written {
    let there = tool_repo::servers(t, None)?.into_iter().find(|s| s.name == name);
    if v.is_null() {
        if let Some(s) = there {
            tool_repo::remove(t, "agent_mcp_servers", None, &s.id)?;
        }
        return Ok(());
    }
    let given: ServerValue = as_a(v, "{config, enabled, auto_allow}")?;
    fits(tool_checks::server_name(name))?;
    let config = fits(tool_checks::server_config(Some(&given.config)))?;
    let now = time::now();
    let cols = Cols::new().json("config", &config).set("enabled", given.enabled).set("auto_allow", given.auto_allow).set("updated_at", &now);
    match there {
        Some(s) => drop(t.update("agent_mcp_servers", &s.id, &cols)?),
        None => t.insert("agent_mcp_servers", &cols.set("id", uuid()).set("name", name).set("created_at", &now))?,
    }
    Ok(())
}

//! The skills and MCP servers of agents, as the board keeps them (packages/contracts/src/agentTools.ts and
//! apps/web/src/components/settings/agentTools/parts.tsx).

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Map, Value};

/// Something that is on or off by the id of a skill or a server.
pub type Switches = BTreeMap<String, bool>;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Skill {
    pub id: String,
    pub name: String,
    pub description: String,
    pub content: String,
    pub enabled: bool,
    /// The repository it came from.
    pub source_id: Option<String>,
    /// It comes with the board.
    pub builtin: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub config: Map<String, Value>,
    pub enabled: bool,
    /// Its tools run without being asked about.
    pub auto_allow: bool,
}

/// A repository that skills come from.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Source {
    pub id: String,
    pub url: String,
    #[serde(rename = "ref")]
    pub branch: Option<String>,
    pub subdir: Option<String>,
    pub name: String,
    pub commit: Option<String>,
    pub synced_at: Option<String>,
    pub error: Option<String>,
    /// What of it was left out.
    pub notes: Vec<String>,
}

/// `GlobalAgentTools`: what a host has for all of its projects.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Global {
    pub skills: Vec<Skill>,
    pub mcp_servers: Vec<Server>,
    pub skill_sources: Vec<Source>,
    pub profile_switches: BTreeMap<String, Switches>,
}

impl Global {
    pub fn is_on(&self, profile: &str, id: &str) -> bool {
        self.profile_switches.get(profile).and_then(|all| all.get(id)).copied().unwrap_or_default()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Seen {
    pub skills: Vec<SeenOne>,
    pub mcp_servers: Vec<SeenOne>,
    pub at: String,
}

/// A skill or a server that an agent said it had.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SeenOne {
    pub name: Option<String>,
    pub status: Option<String>,
    pub source: Option<String>,
}

/// `ProjectAgentTools`: a project's own, and what it has from its host.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct OfProject {
    pub skills: Vec<Skill>,
    pub mcp_servers: Vec<Server>,
    pub disabled_skills: Vec<String>,
    pub disabled_mcp_servers: Vec<String>,
    pub seen: BTreeMap<String, Seen>,
    pub global_skills: Vec<Skill>,
    pub global_mcp_servers: Vec<Server>,
    pub skill_sources: Vec<Source>,
    pub profile_switches: Switches,
    pub project_switches: Switches,
}

/// What a skill says it is for, or what a server is run with or where it is.
pub trait Tool {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn about(&self) -> String;
    fn enabled(&self) -> bool;
}

impl Tool for Skill {
    fn id(&self) -> &str {
        &self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn about(&self) -> String {
        self.description.clone()
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
}

fn said<'a>(config: &'a Map<String, Value>, key: &str) -> &'a str {
    config.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn args(config: &Map<String, Value>) -> Vec<&str> {
    config.get("args").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect()
}

impl Tool for Server {
    fn id(&self) -> &str {
        &self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn about(&self) -> String {
        match said(&self.config, "type") {
            kind @ ("http" | "sse") => format!("{kind} · {}", said(&self.config, "url")),
            _ => std::iter::once(said(&self.config, "command")).chain(args(&self.config)).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "),
        }
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
}

/// What a new skill starts as.
pub const TEMPLATE: &str = "---
name: my-skill
description: What this skill does, and when Claude should use it.
---

# My skill

Instructions for Claude to follow when it uses this skill.
";

/// A server's config as fields: the lists have a line for each of theirs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    /// `stdio`, `http` or `sse`.
    pub kind: String,
    pub command: String,
    pub args: String,
    pub env: String,
    pub url: String,
    pub headers: String,
}

const KEYS: [&str; 6] = ["type", "command", "args", "env", "url", "headers"];

fn to_lines(config: &Map<String, Value>, key: &str, between: &str) -> String {
    let all = config.get(key).and_then(Value::as_object).into_iter().flatten();
    all.map(|(k, v)| format!("{k}{between}{}", v.as_str().unwrap_or_default())).collect::<Vec<_>>().join("\n")
}

fn from_lines(text: &str, between: &str, what: &str) -> Result<Option<Value>, String> {
    let mut all = Map::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match line.split_once(between) {
            Some((k, v)) if !k.is_empty() => all.insert(k.trim().to_owned(), v.trim().into()),
            _ => return Err(format!("Each {what} line needs {between}: {line}")),
        };
    }
    Ok((!all.is_empty()).then_some(Value::Object(all)))
}

impl Fields {
    pub fn of(config: &Map<String, Value>) -> Self {
        let own = |key: &str| said(config, key).to_owned();
        let kind = match said(config, "type") {
            "" if own("url").is_empty() => "stdio",
            "" => "http",
            kind => kind,
        };
        Self {
            kind: kind.to_owned(),
            command: own("command"),
            args: args(config).join("\n"),
            env: to_lines(config, "env", "="),
            url: own("url"),
            headers: to_lines(config, "headers", ": "),
        }
    }

    /// The config they say, with what of `base` they have no field for.
    pub fn config(&self, base: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        let mut all: Map<String, Value> = base.iter().filter(|(k, _)| !KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        all.insert("type".into(), self.kind.as_str().into());
        if self.kind == "stdio" {
            all.insert("command".into(), self.command.trim().into());
            let args: Vec<&str> = self.args.lines().map(str::trim).filter(|a| !a.is_empty()).collect();
            if !args.is_empty() {
                all.insert("args".into(), args.into());
            }
            all.extend(from_lines(&self.env, "=", "environment")?.map(|env| ("env".to_owned(), env)));
        } else {
            all.insert("url".into(), self.url.trim().into());
            all.extend(from_lines(&self.headers, ":", "header")?.map(|h| ("headers".to_owned(), h)));
        }
        Ok(all)
    }
}

/// A server's config as it was written in JSON.
pub fn parse(text: &str) -> Result<Map<String, Value>, String> {
    match serde_json::from_str(text) {
        Ok(Value::Object(all)) => Ok(all),
        Ok(_) => Err("The config must be a JSON object".into()),
        Err(why) => Err(format!("The config isn't JSON: {why}")),
    }
}

pub fn pretty(config: &Map<String, Value>) -> String {
    serde_json::to_string_pretty(config).unwrap_or_else(|_| "{}".into())
}

/// A skill or a server that isn't the board's: from Claude's configs, plugins and the repository.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Other {
    pub name: String,
    /// Where it is from and how it is, as far as an agent said.
    pub more: String,
    pub on: bool,
}

impl OfProject {
    /// When an agent last said what it had.
    pub fn last_seen(&self) -> Option<&str> {
        self.seen.values().map(|s| s.at.as_str()).max()
    }

    /// The names of the skills and of the servers that an agent with a login's config has in it.
    pub fn choices(&self, config: Option<&str>) -> [Vec<String>; 2] {
        let on = |id: &str| self.project_switches.get(id).or_else(|| self.profile_switches.get(id)).copied().unwrap_or_default();
        let seen = self.seen.get(config.unwrap_or_default()).or_else(|| self.seen.get(""));
        let sorted = |own: Vec<&str>, global: Vec<&str>, seen: Vec<&str>, off: &[String]| {
            let all: BTreeSet<String> = own.into_iter().chain(global).chain(seen).filter(|n| !off.iter().any(|o| o == n)).map(str::to_owned).collect();
            let mut all: Vec<String> = all.into_iter().collect();
            all.sort_by_key(|n| n.to_lowercase());
            all
        };
        let names = |all: Option<&Vec<SeenOne>>| -> Vec<String> { all.into_iter().flatten().filter_map(|x| x.name.clone()).collect() };
        let (skills, servers) = (names(seen.map(|s| &s.skills)), names(seen.map(|s| &s.mcp_servers)));
        [
            sorted(
                self.skills.iter().filter(|k| k.enabled).map(|k| k.name.as_str()).collect(),
                self.global_skills.iter().filter(|k| k.enabled && on(&k.id)).map(|k| k.name.as_str()).collect(),
                skills.iter().map(String::as_str).collect(),
                &self.disabled_skills,
            ),
            sorted(
                self.mcp_servers.iter().filter(|k| k.enabled).map(|k| k.name.as_str()).collect(),
                self.global_mcp_servers.iter().filter(|k| k.enabled && on(&k.id)).map(|k| k.name.as_str()).collect(),
                servers.iter().map(String::as_str).collect(),
                &self.disabled_mcp_servers,
            ),
        ]
    }

    /// The skills (or the servers) that agents said they had and that aren't the board's, and those that were turned off.
    pub fn others(&self, servers: bool) -> Vec<Other> {
        let global = |name: &str| self.global_skills.iter().any(|s| s.name == name) || self.global_mcp_servers.iter().any(|s| s.name == name);
        let own = |name: &str| if servers { self.mcp_servers.iter().any(|s| s.name == name) } else { self.skills.iter().any(|s| s.name == name) };
        let off = if servers { &self.disabled_mcp_servers } else { &self.disabled_skills };
        let mut all: BTreeMap<String, String> = off.iter().map(|name| (name.clone(), String::new())).collect();
        let seen = self.seen.values().flat_map(|s| if servers { &s.mcp_servers } else { &s.skills });
        for one in seen {
            let Some(name) = one.name.as_ref().filter(|n| !global(n) && !own(n)) else { continue };
            let more = all.entry(name.clone()).or_default();
            if more.is_empty() {
                *more = [&one.source, &one.status].into_iter().flatten().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
            }
        }
        let mut all: Vec<Other> = all.into_iter().map(|(name, more)| Other { on: !off.contains(&name), name, more }).collect();
        all.sort_by_key(|o| o.name.to_lowercase());
        all
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_step_has_what_its_projects_agents_have() {
        let one = |id: &str, name: &str, on: bool| json!({ "id": id, "name": name, "enabled": on });
        let of: OfProject = serde_json::from_value(json!({
            "skills": [one("1", "tldr", true), one("2", "off", false)],
            "global_skills": [one("3", "Notes", true), one("4", "theirs", true), one("5", "not-here", true)],
            "profile_switches": { "3": true, "4": true, "5": true }, "project_switches": { "5": false },
            "disabled_skills": ["theirs"],
            "mcp_servers": [one("6", "db", true)],
            "seen": { "": { "skills": [{ "name": "all" }] }, "c": { "skills": [{ "name": "tldr" }], "mcp_servers": [{ "name": "mail" }, { "name": null }] } },
        }))
        .unwrap();
        assert_eq!(of.choices(Some("c")), [vec!["Notes".to_owned(), "tldr".into()], vec!["db".into(), "mail".into()]]);
        assert_eq!(of.choices(Some("other"))[0], ["all", "Notes", "tldr"], "what is known of no login in particular");
    }

    fn map(v: Value) -> Map<String, Value> {
        if let Value::Object(m) = v { m } else { Map::new() }
    }

    #[test]
    fn a_server_is_written_in_fields_and_back() {
        let was = map(json!({ "command": "npx", "args": ["-y", "a b"], "env": { "TOKEN": "x=y" }, "timeout": 5 }));
        let mut f = Fields::of(&was);
        assert_eq!((f.kind.as_str(), f.args.as_str(), f.env.as_str()), ("stdio", "-y\na b", "TOKEN=x=y"));
        assert_eq!(f.config(&was).unwrap(), map(json!({ "type": "stdio", "command": "npx", "args": ["-y", "a b"], "env": { "TOKEN": "x=y" }, "timeout": 5 })));
        (f.kind, f.url, f.headers) = ("http".into(), " http://x ".into(), "Authorization: Bearer a:b\n\nX:1".into());
        let to = f.config(&was).unwrap();
        assert_eq!(to, map(json!({ "type": "http", "url": "http://x", "headers": { "Authorization": "Bearer a:b", "X": "1" }, "timeout": 5 })));
        assert_eq!(Server { config: to, ..Server::default() }.about(), "http · http://x");
        assert_eq!(Server { config: was, ..Server::default() }.about(), "npx -y a b");
    }

    #[test]
    fn a_line_that_says_nothing_is_said() {
        let f = Fields { kind: "stdio".into(), env: "A=1\nnonsense".into(), ..Fields::default() };
        assert_eq!(f.config(&Map::new()), Err("Each environment line needs =: nonsense".into()));
        assert_eq!(Fields { env: "=1".into(), ..f }.config(&Map::new()), Err("Each environment line needs =: =1".into()));
        assert_eq!(parse("[]"), Err("The config must be a JSON object".into()));
        assert!(parse("{").is_err() && parse("{}").is_ok());
        assert_eq!(Fields::of(&map(json!({ "url": "http://x" }))).kind, "http");
    }

    #[test]
    fn what_agents_had_beside_the_boards_is_listed_once() {
        let it: OfProject = serde_json::from_value(json!({
            "skills": [{ "name": "mine" }], "global_skills": [{ "name": "shared" }], "disabled_skills": ["zip"],
            "seen": {
                "a": { "at": "2026-01-02", "skills": [{ "name": "pdf" }, { "name": "mine" }, { "name": "shared" }], "mcp_servers": [{ "name": null }, { "name": "gmail", "status": "connected", "source": "claude.ai" }] },
                "b": { "at": "2026-01-03", "skills": [{ "name": "Alpha" }, { "name": "pdf" }], "mcp_servers": [] },
            },
        }))
        .unwrap();
        let of = |servers| it.others(servers).into_iter().map(|o| (o.name, o.more, o.on)).collect::<Vec<_>>();
        assert_eq!(of(false), [("Alpha".into(), String::new(), true), ("pdf".into(), String::new(), true), ("zip".into(), String::new(), false)]);
        assert_eq!(of(true), [("gmail".into(), "claude.ai · connected".into(), true)]);
        assert_eq!(it.last_seen(), Some("2026-01-03"));
    }
}

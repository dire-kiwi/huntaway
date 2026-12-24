//! Skills, MCP servers and skill sources as the database has them, and which are on where.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rusqlite::{Connection, params};
use serde::Deserialize;

use super::checks::frontmatter;
use super::files::Found;
use crate::contract::types::{McpServer, SeenTools, Skill, SkillSource};
use crate::error::{Res, not_found};
use crate::platform::row::{Cols, Rows, json as to_json};

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct SkillRow {
    pub id: String,
    pub project_id: Option<String>,
    pub name: String,
    #[serde(skip)]
    pub description: String,
    pub content: String,
    pub enabled: bool,
    pub source_id: Option<String>,
    pub source_path: Option<String>,
    #[serde(skip)]
    pub built_in: bool,
    /// Where it is on this computer, for the board's own.
    #[serde(skip)]
    pub dir: Option<PathBuf>,
    pub created_at: String,
    pub updated_at: String,
}
impl SkillRow {
    pub fn wire(&self) -> Skill {
        Skill {
            id: self.id.clone(),
            project_id: self.project_id.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            content: self.content.clone(),
            enabled: self.enabled,
            source_id: self.source_id.clone(),
            builtin: self.built_in.then_some(true),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
        }
    }
}

fn described(rows: Vec<SkillRow>) -> Vec<SkillRow> {
    let about = |row: SkillRow| SkillRow { description: frontmatter(&row.content).unwrap_or_default().description, ..row };
    rows.into_iter().map(about).collect()
}
pub fn skills(c: &Connection, owner: Option<&str>) -> Res<Vec<SkillRow>> {
    Ok(described(c.rows("SELECT * FROM agent_skills WHERE project_id IS ? ORDER BY name", [owner])?))
}
pub fn skill(c: &Connection, owner: Option<&str>, id: &str) -> Res<SkillRow> {
    let found = described(c.rows("SELECT * FROM agent_skills WHERE project_id IS ? AND id = ?", params![owner, id])?);
    found.into_iter().next().ok_or_else(|| not_found("skill", id))
}
pub fn skills_of_source(c: &Connection, source: &str) -> Res<Vec<SkillRow>> {
    Ok(described(c.rows("SELECT * FROM agent_skills WHERE source_id = ? ORDER BY name", [source])?))
}
pub fn servers(c: &Connection, owner: Option<&str>) -> Res<Vec<McpServer>> {
    c.rows("SELECT * FROM agent_mcp_servers WHERE project_id IS ? ORDER BY name", [owner])
}
pub fn server(c: &Connection, owner: Option<&str>, id: &str) -> Res<McpServer> {
    c.row("SELECT * FROM agent_mcp_servers WHERE project_id IS ? AND id = ?", params![owner, id])?.ok_or_else(|| not_found("MCP server", id))
}
pub fn is_taken(c: &Connection, table: &str, owner: Option<&str>, name: &str, except: Option<&str>) -> Res<bool> {
    let sql = format!("SELECT COUNT(*) FROM {table} WHERE project_id IS ? AND name = ? AND id IS NOT ?");
    Ok(c.count(&sql, params![owner, name, except])? > 0)
}
pub fn remove(c: &Connection, table: &str, owner: Option<&str>, id: &str) -> Res<bool> {
    Ok(c.run(&format!("DELETE FROM {table} WHERE project_id IS ? AND id = ?"), params![owner, id])? > 0)
}

pub type Switches = BTreeMap<String, bool>;

#[derive(Deserialize)]
struct Switch {
    scope_id: String,
    item_id: String,
    enabled: bool,
}
pub fn switches(c: &Connection, scope: &str, id: &str) -> Res<Switches> {
    let rows: Vec<Switch> = c.rows("SELECT scope_id, item_id, enabled FROM agent_tool_switches WHERE scope = ? AND scope_id = ?", [scope, id])?;
    Ok(rows.into_iter().map(|r| (r.item_id, r.enabled)).collect())
}
pub fn profile_switches(c: &Connection) -> Res<BTreeMap<String, Switches>> {
    let profiles: Vec<String> = c.list("SELECT id FROM profiles", [])?;
    let mut out: BTreeMap<String, Switches> = profiles.into_iter().map(|id| (id, Switches::new())).collect();
    for r in c.rows::<Switch>("SELECT scope_id, item_id, enabled FROM agent_tool_switches WHERE scope = 'profile'", [])? {
        if let Some(of) = out.get_mut(&r.scope_id) {
            of.insert(r.item_id, r.enabled);
        }
    }
    Ok(out)
}
/// Turns an item on or off somewhere, or leaves it to what is around that.
pub fn set_switch(c: &Connection, scope: &str, id: &str, item: &str, enabled: Option<bool>) -> Res<()> {
    match enabled {
        None => c.run("DELETE FROM agent_tool_switches WHERE scope = ? AND scope_id = ? AND item_id = ?", [scope, id, item]),
        Some(on) => c.run(
            "INSERT INTO agent_tool_switches (scope, scope_id, item_id, enabled) VALUES (?, ?, ?, ?)
              ON CONFLICT(scope, scope_id, item_id) DO UPDATE SET enabled = excluded.enabled",
            params![scope, id, item, on],
        ),
    }
    .map(drop)
}

/// What a project turns off of what isn't the board's, and what its agents said they had.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Overrides {
    pub disabled_skills: Vec<String>,
    pub disabled_mcp_servers: Vec<String>,
    pub seen: BTreeMap<String, SeenTools>,
}
pub fn overrides(c: &Connection, project: &str) -> Res<Overrides> {
    Ok(c.row("SELECT disabled_skills, disabled_mcp_servers, seen FROM project_agent_tools WHERE project_id = ?", [project])?.unwrap_or_default())
}
pub fn save_overrides(c: &Connection, project: &str, o: &Overrides) -> Res<()> {
    c.run(
        "INSERT INTO project_agent_tools (project_id, disabled_skills, disabled_mcp_servers, seen) VALUES (?, ?, ?, ?)
          ON CONFLICT(project_id) DO UPDATE SET disabled_skills = excluded.disabled_skills,
            disabled_mcp_servers = excluded.disabled_mcp_servers, seen = excluded.seen",
        params![project, to_json(&o.disabled_skills), to_json(&o.disabled_mcp_servers), to_json(&o.seen)],
    )
    .map(drop)
}
pub fn projects_with_overrides(c: &Connection) -> Res<Vec<String>> {
    c.list("SELECT o.project_id FROM project_agent_tools o JOIN projects p ON p.id = o.project_id", [])
}

/// What a review's thread is given besides its project's, and what of that it goes without.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ThreadTools {
    pub skills: Vec<String>,
    pub disabled_mcp_servers: Vec<String>,
}
pub fn thread_tools(c: &Connection, thread: &str) -> Res<ThreadTools> {
    Ok(c.row("SELECT skills, disabled_mcp_servers FROM thread_tools WHERE task_id = ?", [thread])?.unwrap_or_default())
}
pub fn set_thread_skills(c: &Connection, thread: &str, skills: &[String]) -> Res<()> {
    let sql = if skills.is_empty() {
        "UPDATE thread_tools SET skills = ?2 WHERE task_id = ?1"
    } else {
        "INSERT INTO thread_tools (task_id, skills) VALUES (?1, ?2) ON CONFLICT(task_id) DO UPDATE SET skills = excluded.skills"
    };
    c.run(sql, [thread, &serde_json::to_string(skills)?]).map(drop)
}

/// The project's MCP servers a thread doesn't get.
pub fn set_thread_servers_off(c: &Connection, thread: &str, off: &[String]) -> Res<()> {
    let sql = "INSERT INTO thread_tools (task_id, disabled_mcp_servers) VALUES (?1, ?2)
        ON CONFLICT(task_id) DO UPDATE SET disabled_mcp_servers = excluded.disabled_mcp_servers";
    c.run(sql, [thread, &serde_json::to_string(off)?]).map(drop)
}

pub fn project_profile(c: &Connection, project: &str) -> Res<Option<String>> {
    c.one("SELECT profile_id FROM projects WHERE id = ?", [project])
}

const SOURCE: &str = "SELECT id, url, git_ref AS ref, subdir, name, commit_sha AS \"commit\", synced_at, error, notes, created_at FROM skill_sources";

pub fn sources(c: &Connection) -> Res<Vec<SkillSource>> {
    c.rows(&format!("{SOURCE} ORDER BY name, created_at"), [])
}
pub fn source(c: &Connection, id: &str) -> Res<SkillSource> {
    c.row(&format!("{SOURCE} WHERE id = ?"), [id])?.ok_or_else(|| not_found("skill source", id))
}

/// What becomes of a source's skills when its repository is read again.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub notes: Vec<String>,
    pub remove: Vec<String>,
    pub rename: Vec<String>,
    pub update: Vec<(String, Found)>,
    pub insert: Vec<Found>,
    /// The names that no skill of the source has any more.
    pub forget: Vec<String>,
}
pub fn plan(existing: &[SkillRow], found: Vec<Found>, notes: Vec<String>, taken: impl Fn(&str) -> bool) -> Plan {
    let mut plan = Plan { notes, ..Plan::default() };
    let same_path = |f: &Found| existing.iter().find(|s| s.source_path.as_ref() == Some(&f.path));
    let moved = |f: &Found| existing.iter().find(|s| s.name == f.name && !found.iter().any(|o| s.source_path.as_ref() == Some(&o.path)));
    let matched: Vec<Option<&SkillRow>> = found.iter().map(|f| same_path(f).or_else(|| moved(f))).collect();
    let mut kept = vec![];
    for (f, before) in found.iter().zip(matched) {
        if taken(&f.name) {
            let place = if f.path.is_empty() { "the repository's root" } else { &f.path };
            plan.notes.push(format!("{place}: a skill named {} is already on this host", f.name));
            continue;
        }
        let Some(before) = before else {
            plan.insert.push(f.clone());
            continue;
        };
        kept.push(before.id.clone());
        if before.name != f.name {
            plan.rename.push(before.id.clone());
            plan.forget.push(before.name.clone());
        }
        plan.update.push((before.id.clone(), f.clone()));
    }
    for gone in existing.iter().filter(|s| !kept.contains(&s.id)) {
        plan.remove.push(gone.id.clone());
        plan.forget.push(gone.name.clone());
    }
    plan
}
pub fn apply(c: &Connection, source: &str, plan: &Plan, at: &str) -> Res<()> {
    for id in &plan.remove {
        c.run("DELETE FROM agent_skills WHERE id = ?", [id])?;
    }
    // Out of the way of each other's names.
    for id in &plan.rename {
        c.run("UPDATE agent_skills SET name = ? WHERE id = ?", [format!("\0renaming {id}"), id.clone()])?;
    }
    let cols = |f: &Found| Cols::new().set("name", &f.name).set("content", &f.content).set("source_path", &f.path).set("updated_at", at);
    for (id, f) in &plan.update {
        c.update("agent_skills", id, &cols(f))?;
    }
    for f in &plan.insert {
        let new = cols(f).set("id", crate::platform::text::uuid()).set("enabled", true).set("source_id", source).set("created_at", at);
        c.insert("agent_skills", &new)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_read_again() {
        let row = |id: &str, name: &str, path: &str| SkillRow { id: id.into(), name: name.into(), source_path: Some(path.into()), ..SkillRow::default() };
        let found = |path: &str, name: &str| Found { path: path.into(), name: name.into(), content: String::new() };
        let before = [row("1", "one", "a"), row("2", "two", "b"), row("3", "three", "c")];
        let made = plan(&before, vec![found("a", "uno"), found("d", "two"), found("e", "four"), found("f", "mine")], vec![], |n| n == "mine");
        assert_eq!(made.rename, ["1"]);
        assert_eq!(made.update.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["1", "2"]);
        assert_eq!(made.insert, [found("e", "four")]);
        assert_eq!((made.remove, made.forget), (vec!["3".to_owned()], vec!["one".to_owned(), "three".to_owned()]));
        assert_eq!(made.notes, ["f: a skill named mine is already on this host"]);
    }
}

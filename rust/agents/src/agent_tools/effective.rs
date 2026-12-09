//! What is on where (`agentTools/effective.ts`): plain functions over the rows the service reads.

use huntaway_protocol::contracts::{
    McpServer, SeenServer, SeenSkill, SeenTools, Skill, Switches, TaskSkill,
};
use serde_json::Value;

use super::validation::{frontmatter, is_board_server, js_cmp};

/// A skill as the service handles it: the wire's, with its folder in its source's clone ("" for the root) and, for a
/// built-in one, its own folder (which a run's skills folder copies whole).
#[derive(Debug, Clone, PartialEq)]
pub struct SkillRow {
    pub id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub description: String,
    pub content: String,
    pub enabled: bool,
    pub source_id: Option<String>,
    pub source_path: Option<String>,
    pub builtin: bool,
    pub dir: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl SkillRow {
    /// As the wire has it (without its folder in its source).
    pub fn wire(&self) -> Skill {
        Skill {
            id: self.id.clone(),
            project_id: self.project_id.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            content: self.content.clone(),
            enabled: self.enabled,
            source_id: self.source_id.clone(),
            builtin: self.builtin.then_some(true),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
        }
    }
}

/// Everything that decides what is on for a project's runs, or (`project` false) a profile's runs in no project.
#[derive(Debug, Clone, Default)]
pub struct Inventory {
    pub project: bool,
    pub own_skills: Vec<SkillRow>,
    pub own_servers: Vec<McpServer>,
    pub global_skills: Vec<SkillRow>,
    pub global_servers: Vec<McpServer>,
    /// The profile's defaults, by item id (unset: off).
    pub profile_switches: Switches,
    /// The project's overrides, by item id (unset: the profile's).
    pub project_switches: Switches,
}

#[derive(Debug, Clone, Default)]
pub struct Effective {
    pub skills: Vec<SkillRow>,
    pub servers: Vec<McpServer>,
}

/// The global MCP server for the assistant's Google account (6.7): a project's agents never get it.
pub const GOOGLE_SERVER: &str = "google";

/// Whether a global item is on: the project's override, else the profile's default, else off.
pub fn switched_on(inv: &Inventory, id: &str) -> bool {
    inv.project_switches
        .get(id)
        .or_else(|| inv.profile_switches.get(id))
        .copied()
        .unwrap_or(false)
}

/// What's on: a project's own enabled skills and servers, then the global ones switched on for it that don't share a
/// name with them, then the board's skills called `extra` (a review, summary or learning thread's), a project's own
/// one before a global one of that name.
pub fn effective(inv: &Inventory, extra: &[String]) -> Effective {
    let mut skills: Vec<SkillRow> = inv
        .own_skills
        .iter()
        .filter(|s| s.enabled)
        .cloned()
        .collect();
    let mut servers: Vec<McpServer> = inv
        .own_servers
        .iter()
        .filter(|s| s.enabled)
        .cloned()
        .collect();
    for g in &inv.global_skills {
        if g.enabled && switched_on(inv, &g.id) && !skills.iter().any(|s| s.name == g.name) {
            skills.push(g.clone());
        }
    }
    for g in &inv.global_servers {
        if inv.project && g.name == GOOGLE_SERVER {
            continue;
        }
        if g.enabled && switched_on(inv, &g.id) && !servers.iter().any(|s| s.name == g.name) {
            servers.push(g.clone());
        }
    }
    if !extra.is_empty() {
        let mut more: Vec<SkillRow> = inv
            .own_skills
            .iter()
            .chain(&inv.global_skills)
            .cloned()
            .collect();
        for name in extra {
            let Some(i) = more
                .iter()
                .position(|s| (s.enabled || s.project_id.is_some()) && s.name == *name)
            else {
                continue;
            };
            let at = skills.iter().position(|s| s.name == *name);
            if let Some(at) = at
                && skills[at].id == more[i].id
            {
                continue;
            }
            let found = more.remove(i);
            match at {
                Some(at) => skills[at] = found,
                None => skills.push(found),
            }
        }
    }
    Effective { skills, servers }
}

/// The board's own skills for a project that aren't on for it (`on`), by name.
pub fn board_skills_off(inv: &Inventory, on: &[SkillRow]) -> Vec<String> {
    inv.own_skills
        .iter()
        .chain(&inv.global_skills)
        .map(|s| s.name.clone())
        .filter(|n| !on.iter().any(|s| s.name == *n))
        .collect()
}

/// Adds the board's own skills to a task's list, and takes out the ones the project turns off. Sorted, one of each
/// name.
pub fn with_board_skills(
    found: &[TaskSkill],
    board: &[SkillRow],
    is_codex: bool,
    disabled: &[String],
) -> Vec<TaskSkill> {
    let mut skills: Vec<TaskSkill> = found.to_vec();
    for b in board {
        if !is_codex && frontmatter(&b.content).is_some_and(|f| !f.user_invocable) {
            skills.retain(|s| s.name != b.name);
            continue;
        }
        let one = TaskSkill {
            name: b.name.clone(),
            description: b.description.clone(),
        };
        match skills.iter().position(|s| s.name == b.name) {
            Some(at) => skills[at] = one,
            None => skills.push(one),
        }
    }
    skills.retain(|s| !disabled.contains(&s.name));
    skills.sort_by(|a, b| js_cmp(&a.name, &b.name));
    skills.dedup_by(|b, a| a.name == b.name);
    skills
}

/// The skills a project's last run with a config reported.
pub fn last_run_skills(seen: Option<&SeenTools>) -> Vec<String> {
    seen.map(|seen| {
        seen.skills
            .iter()
            .filter(|s| s.at == seen.at)
            .map(|s| s.name.clone())
            .collect()
    })
    .unwrap_or_default()
}

/// The skills the last run reported less the board's own that aren't on any more.
pub fn reported_skills(seen: Option<&SeenTools>, on: &[SkillRow], off: &[String]) -> Vec<String> {
    let given: &[String] = seen.and_then(|s| s.board_skills.as_deref()).unwrap_or(&[]);
    let gone =
        |n: &String| !on.iter().any(|s| s.name == *n) && (given.contains(n) || off.contains(n));
    last_run_skills(seen)
        .into_iter()
        .filter(|n| !gone(n))
        .collect()
}

/// How long something a run had stays listed after runs stop reporting it.
pub const SEEN_DAYS: i64 = 14;

/// What a run's `init` line lists, as read.
#[derive(Debug, Clone, Default)]
pub struct InitTools {
    pub skills: Option<Value>,
    pub mcp_servers: Option<Value>,
}

fn str_or_null(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_owned)
}

fn by_name(a: &Option<String>, b: &Option<String>) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    match (a, b) {
        (x, y) if x == y => Equal,
        (None, _) => Less,
        (_, None) => Greater,
        (Some(x), Some(y)) => {
            if js_cmp(x, y) == Less {
                Less
            } else {
                Greater
            }
        }
    }
}

/// What a project's runs with a config had, after a run's `init` at `at` (`cutoff` is `SEEN_DAYS` before): what it
/// reports, and what earlier runs had that it doesn't, while recent, sorted by name. The board's servers are left
/// out; `board` is the board's own skills the run was given.
pub fn merge_seen(
    before: Option<&SeenTools>,
    init: &InitTools,
    board: &[String],
    at: &str,
    cutoff: &str,
) -> SeenTools {
    let skills: Vec<SeenSkill> = init
        .skills
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|name| SeenSkill {
            name: name.to_owned(),
            at: at.to_owned(),
        })
        .collect();
    let servers: Vec<SeenServer> = init
        .mcp_servers
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|s| !s["name"].as_str().is_some_and(is_board_server))
        .map(|s| {
            let o = s.as_object();
            SeenServer {
                name: str_or_null(o.and_then(|o| o.get("name"))),
                status: Some(str_or_null(o.and_then(|o| o.get("status")))),
                source: Some(str_or_null(o.and_then(|o| o.get("source")))),
                at: at.to_owned(),
            }
        })
        .collect();
    let mut all_skills = skills;
    for o in before.map(|b| b.skills.as_slice()).unwrap_or(&[]) {
        if o.at.as_str() > cutoff && !all_skills.iter().any(|v| v.name == o.name) {
            all_skills.push(o.clone());
        }
    }
    all_skills.sort_by(|a, b| by_name(&Some(a.name.clone()), &Some(b.name.clone())));
    let mut all_servers = servers;
    for o in before.map(|b| b.mcp_servers.as_slice()).unwrap_or(&[]) {
        if o.at.as_str() > cutoff && !all_servers.iter().any(|v| v.name == o.name) {
            all_servers.push(o.clone());
        }
    }
    all_servers.sort_by(|a, b| by_name(&a.name, &b.name));
    SeenTools {
        skills: all_skills,
        mcp_servers: all_servers,
        board_skills: Some(board.to_vec()),
        at: at.to_owned(),
    }
}

/// `seen` with the skill `name` forgotten from every config's lists (a board skill renamed or deleted).
pub fn forget_skill(
    seen: &indexmap::IndexMap<String, SeenTools>,
    name: &str,
) -> indexmap::IndexMap<String, SeenTools> {
    seen.iter()
        .map(|(key, s)| {
            (
                key.clone(),
                SeenTools {
                    skills: s
                        .skills
                        .iter()
                        .filter(|v| v.name != name)
                        .cloned()
                        .collect(),
                    mcp_servers: s.mcp_servers.clone(),
                    board_skills: s
                        .board_skills
                        .as_ref()
                        .map(|b| b.iter().filter(|n| *n != name).cloned().collect()),
                    at: s.at.clone(),
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests;

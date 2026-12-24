//! The skills and output styles an agent finds on this computer by itself, for a task's composer to offer them too.

use std::path::Path;

use rusqlite::Connection;
use serde_json::Value;

use super::Styles;
use super::checks::frontmatter;
use super::files::names;
use super::repo::SkillRow;
use crate::app::Inner;
use crate::contract::types::{SeenTools, Task, TaskKind, TaskSkill, WorktreeState};
use crate::error::Res;
use crate::platform::config::expand;
use crate::platform::json;
use crate::projects::repo as projects;
use crate::tasks::repo as tasks;

/// Where an agent works, and what else it reads.
pub struct Places {
    pub cwd: String,
    pub dirs: Vec<String>,
    pub repo: Option<String>,
}

fn ready(task: &Task) -> Option<String> {
    task.worktree_path.clone().filter(|_| task.worktree_state == WorktreeState::Ready)
}
pub fn places(app: &Inner, c: &Connection, task: &Task) -> Res<Places> {
    let project = task.project_id.as_deref().map_or_else(|| Ok(None), |p| projects::get(c, p))?;
    let parent = task.parent_id.as_deref().filter(|_| task.kind == TaskKind::Review).map_or_else(|| Ok(None), |p| tasks::get(c, p))?;
    let cwd = match &project {
        Some(p) => ready(parent.as_ref().unwrap_or(task)).unwrap_or_else(|| p.repo_path.clone()),
        None => app.dir.profile(&task.profile_id).join("scratch").to_string_lossy().into_owned(),
    };
    let mut dirs = vec![];
    if task.kind == TaskKind::Task {
        if !task.labels.is_empty() {
            dirs.push(app.dir.documents(&task.id).to_string_lossy().into_owned());
        }
        if let (Some(group), None) = (&task.group_name, &task.project_id) {
            let all = projects::of_profile(c, &task.profile_id)?;
            dirs.extend(all.into_iter().filter(|p| p.group_name.as_ref() == Some(group) && p.archived_at.is_none()).map(|p| p.repo_path));
        }
    }
    let home = |p: &String| expand(p, &app.config.home);
    Ok(Places { cwd: home(&cwd), dirs: dirs.iter().map(home).collect(), repo: project.map(|p| home(&p.repo_path)) })
}

#[derive(Clone, Debug)]
struct Skill {
    name: String,
    /// The name it gives itself, when that isn't its folder's.
    other: Option<String>,
    alias: bool,
    description: String,
    invocable: bool,
}
fn find(dir: &Path, depth: usize, prefix: &str, out: &mut Vec<Skill>) {
    for folder in names(dir).into_iter().filter(|n| !n.starts_with('.') && n != "node_modules" && dir.join(n).is_dir()) {
        let path = dir.join(&folder);
        let Ok(content) = std::fs::read_to_string(path.join("SKILL.md")) else {
            if depth > 1 {
                find(&path, depth - 1, prefix, out);
            }
            continue;
        };
        let name = format!("{prefix}{folder}");
        if out.iter().any(|f| f.name == name) {
            continue;
        }
        let f = frontmatter(&content);
        let own = f.as_ref().map(|f| f.name.as_str()).filter(|n| !n.is_empty());
        let other = own.map(|n| if n.starts_with(prefix) { n.to_owned() } else { format!("{prefix}{n}") }).filter(|n| *n != name);
        let (description, invocable) = f.map_or_else(|| (String::new(), true), |f| (f.description, f.user_invocable));
        out.push(Skill { name, other, alias: false, description, invocable });
    }
}
fn with_aliases(mut found: Vec<Skill>) -> Vec<Skill> {
    let aliases: Vec<Skill> = found.iter().filter_map(|f| Some(Skill { name: f.other.clone()?, other: None, alias: true, ..f.clone() })).collect();
    for a in aliases {
        if !found.iter().any(|f| f.name == a.name) {
            found.push(a);
        }
    }
    found
}

/// Claude Code's plugins that are installed here: each one's name and folder.
fn plugins(config_dir: &str, places: &[&String]) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(format!("{config_dir}/plugins/installed_plugins.json")).unwrap_or_default();
    let installed: Value = json::from_str(&text).unwrap_or_default();
    let real = |p: &str| Path::new(p).canonicalize().ok();
    let here = |project: &str| places.iter().any(|d| *d == project || real(project).is_some_and(|x| real(d) == Some(x)));
    let mut out = vec![];
    for (id, installs) in installed["plugins"].as_object().into_iter().flatten() {
        let rank = |i: &Value| {
            let is_here = || i["projectPath"].as_str().is_some_and(here);
            match i["scope"].as_str() {
                Some("local") => is_here().then_some(3),
                Some("project") => is_here().then_some(2),
                _ => Some(1),
            }
        };
        let ranked = installs.as_array().into_iter().flatten().filter_map(|i| Some((rank(i)?, i["installPath"].as_str()?)));
        if let Some((_, path)) = ranked.max_by_key(|(rank, _)| *rank) {
            out.push((id.split('@').next().unwrap_or(id).to_owned(), path.to_owned()));
        }
    }
    out
}

/// The skills Claude Code has besides the board's: those it said it had in its last run, and those in its folders.
pub fn claude(config_dir: &str, places: &Places, last_run: &[String]) -> Vec<TaskSkill> {
    let user = Path::new(config_dir).join("skills");
    let dirs: Vec<&String> = std::iter::once(&places.cwd).chain(&places.dirs).collect();
    let mut own = vec![];
    find(&user, 1, "", &mut own);
    for d in &dirs {
        find(&Path::new(d).join(".claude/skills"), 1, "", &mut own);
    }
    let own = with_aliases(own);
    let mut of_plugins = vec![];
    for (plugin, path) in plugins(config_dir, &dirs.iter().copied().chain(&places.repo).collect::<Vec<_>>()) {
        let mut found = vec![];
        find(&Path::new(&path).join("skills"), 1, &format!("{plugin}:"), &mut found);
        of_plugins.extend(with_aliases(found));
    }
    let mut synced = vec![];
    find(&user.join("synced"), 2, "", &mut synced);
    let exact = |n: &str| own.iter().chain(&of_plugins).find(|f| f.name == n);
    let short = |n: &str| {
        let (_, short) = n.rsplit_once(':')?;
        synced.iter().chain(own.iter().filter(|f| !f.alias)).find(|f| f.name == short)
    };
    let mut names: Vec<&String> = last_run.iter().chain(own.iter().filter(|f| !f.alias).map(|f| &f.name)).collect();
    names.sort();
    names.dedup();
    let listed = names.into_iter().filter(|n| exact(n).is_none_or(|f| f.invocable));
    listed.map(|n| TaskSkill { name: n.clone(), description: exact(n).or_else(|| short(n)).map(|f| f.description.clone()).unwrap_or_default() }).collect()
}

/// What an agent of the project's said it had, last time, without the board's skills that are off now.
pub fn last_run(seen: Option<&SeenTools>, on: &[SkillRow], off: &[String]) -> Vec<String> {
    let Some(seen) = seen else { return vec![] };
    let given = |n: &String| seen.board_skills.as_ref().is_some_and(|all| all.contains(n)) || off.contains(n);
    let last = seen.skills.iter().filter(|s| s.at == seen.at).map(|s| s.name.clone());
    last.filter(|n| on.iter().any(|s| s.name == *n) || !given(n)).collect()
}
/// With the board's own, and without those that are off.
pub fn with_board(found: Vec<TaskSkill>, board: &[SkillRow], codex: bool, off: &[String]) -> Vec<TaskSkill> {
    let mut all = found;
    for b in board {
        all.retain(|s| s.name != b.name);
        if codex || frontmatter(&b.content).is_none_or(|f| f.user_invocable) {
            all.push(TaskSkill { name: b.name.clone(), description: b.description.clone() });
        }
    }
    all.retain(|s| !off.contains(&s.name));
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all.dedup_by(|a, b| a.name == b.name);
    all
}

const STYLES: [(&str, &str); 5] = [
    ("default", "Claude Code's own: completes coding tasks efficiently"),
    ("Proactive", "Claude executes immediately, minimizes interruptions, and prefers action over planning"),
    ("Concise", "Claude responds tersely, leading with results and skipping preamble and narration"),
    ("Explanatory", "Claude explains its implementation choices and codebase patterns"),
    ("Learning", "Claude pauses and asks you to write small pieces of code for hands-on practice"),
];
/// The output styles there are: those Claude Code said, or its own and those in its folders.
pub fn styles(reported: Option<&Styles>, dirs: &[String]) -> Vec<TaskSkill> {
    let mut known: Vec<TaskSkill> = STYLES.map(|(name, about)| TaskSkill { name: name.into(), description: about.into() }).to_vec();
    for dir in dirs {
        for file in names(Path::new(dir)).into_iter().filter(|n| n.ends_with(".md") && !n.starts_with('.')) {
            let Ok(text) = std::fs::read_to_string(Path::new(dir).join(&file)) else { continue };
            let f = frontmatter(&text).unwrap_or_default();
            let name = if f.name.is_empty() { file.trim_end_matches(".md").to_owned() } else { f.name };
            known.push(TaskSkill { name, description: f.description });
        }
    }
    let about =
        |name: &String| known.iter().rev().find(|s| s.name == *name).cloned().unwrap_or_else(|| TaskSkill { name: name.clone(), ..TaskSkill::default() });
    let names: Vec<String> = match reported.filter(|r| !r.available.is_empty()) {
        Some(r) => r.available.clone(),
        None => known.iter().map(|s| s.name.clone()).collect(),
    };
    let mut out: Vec<TaskSkill> = vec![];
    for name in &names {
        if !out.iter().any(|s| s.name == *name) {
            out.push(about(name));
        }
    }
    out
}

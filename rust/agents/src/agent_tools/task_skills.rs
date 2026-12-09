//! A Claude task's skills for the composer's `/` menu (`agentTools/taskSkills.ts`): the ones its last run reported
//! and the folders' skills, with descriptions from the `SKILL.md`s (also those of synced skills and installed
//! plugins').

use std::fs;

use huntaway_platform::files::read_text;
use huntaway_protocol::contracts::TaskSkill;
use serde_json::Value;

use super::validation::{frontmatter, js_cmp};

/// A skill in a folder, from its `SKILL.md`.
#[derive(Debug, Clone)]
struct FoundSkill {
    /// `<prefix><folder>`, or for an alias its frontmatter's `name`.
    name: String,
    other_name: Option<String>,
    alias: bool,
    description: String,
    user_invocable: bool,
}

/// A folder's subfolders (links followed), sorted.
fn subdirs(dir: &str) -> Vec<String> {
    let Ok(rd) = fs::read_dir(dir) else {
        return vec![];
    };
    let mut names: Vec<String> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by(|a, b| js_cmp(a, b));
    names
        .into_iter()
        .filter(|n| fs::metadata(format!("{dir}/{n}")).is_ok_and(|m| m.is_dir()))
        .collect()
}

/// The skills in `dir`, looking `depth` folders down, named `<prefix><folder>`.
fn find_skills(dir: &str, depth: usize, prefix: &str, out: &mut Vec<FoundSkill>) {
    for folder in subdirs(dir) {
        if folder.starts_with('.') || folder == "node_modules" {
            continue;
        }
        let path = format!("{dir}/{folder}");
        match read_text(format!("{path}/SKILL.md")) {
            Ok(content) => {
                let name = format!("{prefix}{folder}");
                if out.iter().any(|f| f.name == name) {
                    continue;
                }
                let f = frontmatter(&content);
                let alias = f.as_ref().filter(|f| !f.name.is_empty()).map(|f| {
                    if f.name.starts_with(prefix) {
                        f.name.clone()
                    } else {
                        format!("{prefix}{}", f.name)
                    }
                });
                out.push(FoundSkill {
                    other_name: alias.filter(|a| *a != name),
                    name,
                    alias: false,
                    description: f
                        .as_ref()
                        .map(|f| f.description.clone())
                        .unwrap_or_default(),
                    user_invocable: f.as_ref().is_none_or(|f| f.user_invocable),
                });
            }
            Err(_) if depth > 1 => find_skills(&path, depth - 1, prefix, out),
            Err(_) => {}
        }
    }
}

/// Claude Code may call a skill by its frontmatter's `name`, unless another skill has that name: adds those names.
fn add_aliases(found: &mut Vec<FoundSkill>) {
    let aliases: Vec<FoundSkill> = found
        .iter()
        .filter_map(|f| {
            f.other_name.as_ref().map(|n| FoundSkill {
                name: n.clone(),
                other_name: None,
                alias: true,
                description: f.description.clone(),
                user_invocable: f.user_invocable,
            })
        })
        .collect();
    for a in aliases {
        if !found.iter().any(|f| f.name == a.name) {
            found.push(a);
        }
    }
}

/// `installed_plugins.json`'s `plugins`, if it reads as the TypeScript's schema does.
fn plugins_of(text: &str) -> Vec<(String, Vec<serde_json::Map<String, Value>>)> {
    let Ok(Value::Object(root)) = huntaway_store::json_text::from_str::<Value>(text) else {
        return vec![];
    };
    let Some(plugins) = root.get("plugins") else {
        return vec![];
    };
    let Value::Object(plugins) = plugins else {
        return vec![];
    };
    let mut out = vec![];
    for (id, installs) in plugins {
        let Value::Array(list) = installs else {
            return vec![];
        };
        let mut items = vec![];
        for i in list {
            let Value::Object(o) = i else { return vec![] };
            items.push(o.clone());
        }
        out.push((id.clone(), items));
    }
    out
}

fn same(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// The plugins installed in a Claude config for the folders a task works in, each with the folder of its
/// installation that applies: one for the project (`local`, then `project`, by `projectPath`) over the user's.
pub fn installed_plugins(config_dir: &str, places: &[String]) -> Vec<(String, String)> {
    let Ok(text) = read_text(format!("{config_dir}/plugins/installed_plugins.json")) else {
        return vec![];
    };
    let mut plugins = plugins_of(&text);
    plugins.sort_by(|a, b| js_cmp(&a.0, &b.0));
    let mut out = vec![];
    for (id, installs) in plugins {
        let plugin = id.split('@').next().unwrap_or(&id).to_owned();
        let mut best: Option<(u8, String)> = None;
        for i in installs {
            let Some(Value::String(path)) = i.get("installPath") else {
                continue;
            };
            let here = match i.get("projectPath") {
                Some(Value::String(p)) => places.iter().any(|d| same(p, d)),
                _ => false,
            };
            let rank = match i.get("scope") {
                Some(Value::String(s)) if s == "local" => here.then_some(3),
                Some(Value::String(s)) if s == "project" => here.then_some(2),
                _ => Some(1),
            };
            let Some(rank) = rank else { continue };
            if best.as_ref().is_none_or(|b| rank >= b.0) {
                best = Some((rank, path.clone()));
            }
        }
        if let Some((_, path)) = best {
            out.push((plugin, path));
        }
    }
    out
}

/// The skills Claude Code has with config folder `config_dir` in `dirs`, for the `/` menu: those the last run
/// reported and the folders' (`<config>/skills`, `<dir>/.claude/skills`), less one a user can't call. `repo` is the
/// project's main checkout, which plugins installed for the project name.
pub fn claude_skills(
    config_dir: &str,
    dirs: &[String],
    repo: Option<&str>,
    last_run: &[String],
) -> Vec<TaskSkill> {
    let user = format!("{config_dir}/skills");
    let mut own = vec![];
    find_skills(&user, 1, "", &mut own);
    for d in dirs {
        find_skills(&format!("{d}/.claude/skills"), 1, "", &mut own);
    }
    add_aliases(&mut own);
    let mut places = dirs.to_vec();
    places.extend(repo.map(str::to_owned));
    let mut plugins = vec![];
    for (plugin, path) in installed_plugins(config_dir, &places) {
        let mut found = vec![];
        find_skills(
            &format!("{path}/skills"),
            1,
            &format!("{plugin}:"),
            &mut found,
        );
        add_aliases(&mut found);
        plugins.extend(found);
    }
    let mut synced = vec![];
    find_skills(&format!("{user}/synced"), 2, "", &mut synced);
    let exact = |n: &str| {
        own.iter()
            .find(|f| f.name == n)
            .or_else(|| plugins.iter().find(|f| f.name == n))
    };
    let describe = |n: &str| -> String {
        let short = n.rfind(':').map(|i| &n[i + 1..]);
        let by_short = short.and_then(|s| {
            synced
                .iter()
                .find(|f| f.name == s)
                .or_else(|| own.iter().filter(|f| !f.alias).find(|f| f.name == s))
        });
        exact(n)
            .or(by_short)
            .map(|f| f.description.clone())
            .unwrap_or_default()
    };
    let folders = own.iter().filter(|f| !f.alias).map(|f| f.name.clone());
    let mut names: Vec<String> = vec![];
    for n in last_run.iter().cloned().chain(folders) {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names.sort_by(|a, b| js_cmp(a, b));
    names
        .into_iter()
        .filter(|n| exact(n).is_none_or(|f| f.user_invocable))
        .map(|n| TaskSkill {
            description: describe(&n),
            name: n,
        })
        .collect()
}

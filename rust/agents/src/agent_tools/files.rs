//! The agent tools' files (`agentTools/files.ts`): finding the skills in a clone, copying a skill's folder to a run's,
//! and keeping a skills folder to exactly the skills a run has. Links are never followed or copied; files that are
//! already right are left alone (other agents may be reading them). Errors are ignored as the TypeScript ignores them.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::effective::SkillRow;
use super::validation::check_skill;

/// Something went wrong with a skill source: the clone, or (a subfolder that isn't there) what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFailed {
    pub reason: String,
}

/// How deep in a repository to look for skills, and how many to take from one.
pub const MAX_DEPTH: usize = 6;
pub const MAX_SKILLS: usize = 200;
/// The most a skill's folder may hold, and the most a `SKILL.md` may be.
pub const MAX_SKILL_BYTES: u64 = 25 << 20;
pub const MAX_SKILL_MD: u64 = 256 << 10;

/// The hidden folders a repository may keep skills in.
const HIDDEN_OK: [&str; 3] = [".claude", ".agents", ".codex"];

/// A skill in a clone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Its folder relative to the clone's root, with `/`s ("" for the root).
    pub path: String,
    pub name: String,
    pub content: String,
}

#[derive(PartialEq, Eq)]
enum Kind {
    File,
    Directory,
    Other,
}

fn kind(path: &str) -> Option<Kind> {
    let m = fs::symlink_metadata(path).ok()?;
    let t = m.file_type();
    Some(if t.is_file() {
        Kind::File
    } else if t.is_dir() {
        Kind::Directory
    } else {
        Kind::Other
    })
}

fn is_dir(path: &str) -> bool {
    kind(path) == Some(Kind::Directory)
}

fn is_file(path: &str) -> bool {
    kind(path) == Some(Kind::File)
}

/// A folder's names, sorted as Node's `readdir` gives them; none when it can't be read.
pub fn list(dir: &str) -> Vec<String> {
    let Ok(rd) = fs::read_dir(dir) else {
        return vec![];
    };
    let mut names: Vec<String> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn remove_all(path: &str) {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => {
            let _ = fs::remove_dir_all(path);
        }
        Ok(_) => {
            let _ = fs::remove_file(path);
        }
        Err(_) => {}
    }
}

/// The size of the files in a folder, not following links (stops counting past `MAX_SKILL_BYTES`).
fn folder_size(dir: &str) -> u64 {
    let mut total = 0;
    for name in list(dir) {
        let path = format!("{dir}/{name}");
        let Ok(m) = fs::symlink_metadata(&path) else {
            continue;
        };
        if m.is_dir() && name != ".git" {
            total += folder_size(&path);
        } else if m.is_file() {
            total += m.len();
        }
        if total > MAX_SKILL_BYTES {
            break;
        }
    }
    total
}

/// A folder's `SKILL.md`, checked: its name and content, or why it isn't a skill.
fn read_skill(dir: &str) -> Result<(String, String), String> {
    let file = format!("{dir}/SKILL.md");
    if let Ok(m) = fs::symlink_metadata(&file)
        && m.len() > MAX_SKILL_MD
    {
        return Err("its SKILL.md is too big".into());
    }
    let Ok(bytes) = fs::read(&file) else {
        return Err("its SKILL.md can't be read".into());
    };
    let Ok(content) = String::from_utf8(bytes) else {
        return Err("its SKILL.md isn't text".into());
    };
    let f = check_skill(&content).map_err(|e| e.reason)?;
    if folder_size(dir) > MAX_SKILL_BYTES {
        return Err(format!(
            "its folder is bigger than {} MB",
            MAX_SKILL_BYTES >> 20
        ));
    }
    Ok((f.name, content))
}

/// The skills in a clone (or in its folder `subdir`, a checked path), and what was left out. A folder with a
/// `SKILL.md` is a skill and its folders belong to it; other folders are looked into, to `MAX_DEPTH`. When a name
/// turns up twice the first is taken, with visible folders ahead of hidden ones.
pub fn discover(
    root: &str,
    subdir: Option<&str>,
) -> Result<(Vec<Found>, Vec<String>), SourceFailed> {
    fn walk(dir: &str, rel: &str, depth: usize, found: &mut Vec<Found>, notes: &mut Vec<String>) {
        let label = if rel.is_empty() {
            "the repository's root"
        } else {
            rel
        };
        if is_file(&format!("{dir}/SKILL.md")) {
            if found.len() >= MAX_SKILLS {
                let note = format!("only the first {MAX_SKILLS} skills are taken");
                if !notes.contains(&note) {
                    notes.push(note);
                }
                return;
            }
            match read_skill(dir) {
                Err(why) => notes.push(format!("{label}: {why}")),
                Ok((name, _)) if found.iter().any(|f| f.name == name) => {
                    notes.push(format!("{label}: another skill is named {name}"))
                }
                Ok((name, content)) => found.push(Found {
                    path: rel.to_owned(),
                    name,
                    content,
                }),
            }
            return;
        }
        if depth >= MAX_DEPTH {
            return;
        }
        let mut subs: Vec<(bool, String)> = vec![];
        for name in list(dir) {
            if name == ".git"
                || name == "node_modules"
                || (name.starts_with('.') && !HIDDEN_OK.contains(&name.as_str()))
            {
                continue;
            }
            if is_dir(&format!("{dir}/{name}")) {
                subs.push((name.starts_with('.'), name));
            }
        }
        subs.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| super::validation::js_cmp(&a.1, &b.1))
        });
        for (_, name) in subs {
            let next = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            walk(&format!("{dir}/{name}"), &next, depth + 1, found, notes);
        }
    }
    let mut found = vec![];
    let mut notes = vec![];
    match subdir {
        Some(subdir) => {
            let mut dir = root.to_owned();
            for part in subdir.split('/') {
                dir = format!("{dir}/{part}");
                if !is_dir(&dir) {
                    return Err(SourceFailed {
                        reason: format!("the repository has no folder {subdir}"),
                    });
                }
            }
            walk(&dir, subdir, 0, &mut found, &mut notes);
        }
        None => walk(root, "", 0, &mut found, &mut notes),
    }
    Ok((found, notes))
}

fn mode(path: &str) -> Option<u32> {
    fs::metadata(path).ok().map(|m| m.permissions().mode())
}

fn chmod(path: &str, mode: u32) {
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

/// Makes `to` hold the same files as the skill folder `from`, leaving files that are already right alone. Links and
/// `.git` are skipped. A change that is only to a script's permissions reaches the copy.
pub fn copy_skill(from: &str, to: &str) {
    if let Some(k) = kind(to)
        && k != Kind::Directory
    {
        let _ = fs::remove_file(to);
    }
    let _ = fs::create_dir_all(to);
    let kind_of = |name: &str| {
        if name == ".git" {
            None
        } else {
            kind(&format!("{from}/{name}"))
        }
    };
    for name in list(to) {
        let k = kind_of(&name);
        if k != Some(Kind::File) && k != Some(Kind::Directory) {
            remove_all(&format!("{to}/{name}"));
        }
    }
    for name in list(from) {
        let k = kind_of(&name);
        let src = format!("{from}/{name}");
        let dst = format!("{to}/{name}");
        if k == Some(Kind::Directory) {
            copy_skill(&src, &dst);
            continue;
        }
        if k != Some(Kind::File) {
            continue;
        }
        if let Some(d) = kind(&dst)
            && d != Kind::File
        {
            remove_all(&dst);
        }
        let Some(src_mode) = mode(&src) else { continue };
        let want = src_mode & 0o7777;
        if let (Ok(a), Ok(b)) = (fs::read(&src), fs::read(&dst))
            && a == b
        {
            if let Some(m) = mode(&dst)
                && m & 0o777 != want & 0o777
            {
                chmod(&dst, want);
            }
            continue;
        }
        let _ = fs::copy(&src, &dst);
        chmod(&dst, want);
    }
}

/// Makes `dir` hold exactly these skills. A built-in skill is its whole folder; a skill from a source is its whole
/// folder in the clone (under `sources`); one that isn't, or whose clone has gone, is its saved `SKILL.md`.
pub fn sync_skills(dir: &str, skills: &[SkillRow], sources: &str) {
    for name in list(dir) {
        if !skills.iter().any(|s| s.name == name) {
            remove_all(&format!("{dir}/{name}"));
        }
    }
    for s in skills {
        let to = format!("{dir}/{}", s.name);
        if let Some(d) = &s.dir
            && is_file(&format!("{d}/SKILL.md"))
        {
            copy_skill(d, &to);
            continue;
        }
        if let (Some(source), Some(path)) = (&s.source_id, &s.source_path) {
            let from = if path.is_empty() {
                format!("{sources}/{source}")
            } else {
                format!("{sources}/{source}/{path}")
            };
            if is_file(&format!("{from}/SKILL.md")) {
                copy_skill(&from, &to);
                continue;
            }
        }
        let file = format!("{to}/SKILL.md");
        for name in list(&to) {
            if name != "SKILL.md" {
                remove_all(&format!("{to}/{name}"));
            }
        }
        if fs::read_to_string(&file).is_ok_and(|c| c == s.content) {
            continue;
        }
        let _ = fs::create_dir_all(&to);
        let _ = fs::write(Path::new(&file), &s.content);
    }
}

#[cfg(test)]
mod tests;

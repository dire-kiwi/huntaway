//! Skills as folders: those a repository has, and those an agent is given.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::checks;
use super::repo::SkillRow;
use crate::error::{Res, external};

const MAX_DEPTH: usize = 6;
const MAX_SKILLS: usize = 200;
const MAX_SKILL_BYTES: u64 = 25 << 20;
const MAX_SKILL_MD: u64 = 256 << 10;
const HIDDEN: [&str; 3] = [".claude", ".agents", ".codex"];

/// A skill in a repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: String,
    pub name: String,
    pub content: String,
}

pub fn names(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    all.sort();
    all
}
fn is_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}
fn is_file(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_file())
}
fn size(dir: &Path) -> u64 {
    let mut total = 0;
    for name in names(dir) {
        let path = dir.join(&name);
        let Ok(about) = path.symlink_metadata() else { continue };
        if about.is_dir() && name != ".git" {
            total += size(&path);
        } else if about.is_file() {
            total += about.len();
        }
        if total > MAX_SKILL_BYTES {
            break;
        }
    }
    total
}

fn read(dir: &Path) -> Result<(String, String), String> {
    let file = dir.join("SKILL.md");
    if file.symlink_metadata().is_ok_and(|m| m.len() > MAX_SKILL_MD) {
        return Err("its SKILL.md is too big".into());
    }
    let bytes = fs::read(&file).map_err(|_| "its SKILL.md can't be read")?;
    let text = String::from_utf8(bytes).map_err(|_| "its SKILL.md isn't text")?;
    let name = checks::skill(&text).map_err(|e| e.text())?.name;
    if size(dir) > MAX_SKILL_BYTES {
        return Err(format!("its folder is bigger than {} MB", MAX_SKILL_BYTES >> 20));
    }
    Ok((name, text))
}

#[derive(Default)]
struct Walk {
    found: Vec<Found>,
    notes: Vec<String>,
}
impl Walk {
    fn down(&mut self, dir: &Path, at: &str, depth: usize) {
        let label = if at.is_empty() { "the repository's root" } else { at };
        if is_file(&dir.join("SKILL.md")) {
            if self.found.len() >= MAX_SKILLS {
                let note = format!("only the first {MAX_SKILLS} skills are taken");
                if !self.notes.contains(&note) {
                    self.notes.push(note);
                }
                return;
            }
            match read(dir) {
                Err(why) => self.notes.push(format!("{label}: {why}")),
                Ok((name, _)) if self.found.iter().any(|f| f.name == name) => self.notes.push(format!("{label}: another skill is named {name}")),
                Ok((name, content)) => self.found.push(Found { path: at.to_owned(), name, content }),
            }
            return;
        }
        if depth >= MAX_DEPTH {
            return;
        }
        let mut subs: Vec<String> = names(dir)
            .into_iter()
            .filter(|n| n != ".git" && n != "node_modules" && (!n.starts_with('.') || HIDDEN.contains(&n.as_str())) && is_dir(&dir.join(n)))
            .collect();
        subs.sort_by_key(|n| n.starts_with('.'));
        for name in subs {
            let path = if at.is_empty() { name.clone() } else { format!("{at}/{name}") };
            self.down(&dir.join(name), &path, depth + 1);
        }
    }
}

/// The skills in a folder, and what is to be said of those left out.
pub fn discover(root: &Path, subdir: Option<&str>) -> Res<(Vec<Found>, Vec<String>)> {
    let mut walk = Walk::default();
    let mut dir = root.to_path_buf();
    for part in subdir.into_iter().flat_map(|s| s.split('/')) {
        dir.push(part);
        if !is_dir(&dir) {
            return Err(external("git", format!("the repository has no folder {}", subdir.unwrap_or_default())));
        }
    }
    walk.down(&dir, subdir.unwrap_or_default(), 0);
    Ok((walk.found, walk.notes))
}

fn remove(path: &Path) {
    let _ = if is_dir(path) { fs::remove_dir_all(path) } else { fs::remove_file(path) };
}
fn mode(path: &Path) -> u32 {
    path.metadata().map_or(0, |m| m.permissions().mode() & 0o7777)
}
/// Makes a folder what another is, writing only what differs. Links aren't followed.
fn copy(from: &Path, to: &Path) {
    if to.symlink_metadata().is_ok_and(|m| !m.is_dir()) {
        remove(to);
    }
    let _ = fs::create_dir_all(to);
    let there = |name: &str| name != ".git" && (is_dir(&from.join(name)) || is_file(&from.join(name)));
    for name in names(to).iter().filter(|n| !there(n)) {
        remove(&to.join(name));
    }
    for name in names(from).iter().filter(|n| there(n)) {
        let (src, dst) = (from.join(name), to.join(name));
        if is_dir(&src) {
            copy(&src, &dst);
            continue;
        }
        if dst.symlink_metadata().is_ok_and(|m| !m.is_file()) {
            remove(&dst);
        }
        let want = mode(&src);
        if !matches!((fs::read(&src), fs::read(&dst)), (Ok(a), Ok(b)) if a == b) {
            let _ = fs::copy(&src, &dst);
        }
        if mode(&dst) & 0o777 != want & 0o777 {
            let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(want));
        }
    }
}

/// Makes a folder of an agent's skills hold these and no others.
pub fn sync(dir: &Path, skills: &[SkillRow], sources: &Path) {
    for name in names(dir).iter().filter(|n| !skills.iter().any(|s| s.name == **n)) {
        remove(&dir.join(name));
    }
    for s in skills {
        let of_source = || Some(sources.join(s.source_id.as_ref()?).join(s.source_path.as_ref()?));
        let to = dir.join(&s.name);
        if let Some(from) = s.dir.clone().or_else(of_source).filter(|d| is_file(&d.join("SKILL.md"))) {
            copy(&from, &to);
            continue;
        }
        for name in names(&to).iter().filter(|n| *n != "SKILL.md") {
            remove(&to.join(name));
        }
        let file = to.join("SKILL.md");
        if fs::read_to_string(&file).is_ok_and(|now| now == s.content) {
            continue;
        }
        if let Err(e) = fs::create_dir_all(&to).and_then(|()| fs::write(&file, &s.content)) {
            crate::warn!("agents", "writing the skill {}: {e}", s.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, text: &str) {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    fn md(name: &str) -> String {
        format!("---\nname: {name}\ndescription: {name}\n---\n")
    }

    #[test]
    fn finds_a_repositorys_skills_and_gives_them() {
        let tmp = crate::platform::text::uuid();
        let root = std::env::temp_dir().join(format!("skills-{tmp}"));
        let repo = root.join("repo");
        write(&repo, "a/SKILL.md", &md("one"));
        write(&repo, "a/scripts/run.sh", "echo hi");
        write(&repo, "b/SKILL.md", &md("one"));
        write(&repo, ".claude/skills/two/SKILL.md", &md("two"));
        write(&repo, ".hidden/SKILL.md", &md("three"));
        write(&repo, "bad/SKILL.md", "nothing");
        let (found, notes) = discover(&repo, None).unwrap();
        assert_eq!(found.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a", ".claude/skills/two"]);
        assert_eq!(notes[0], "b: another skill is named one");
        assert!(discover(&repo, Some("nope")).is_err());

        let dir = root.join("out");
        write(&dir, "old/SKILL.md", "x");
        write(&dir, "one/left.txt", "x");
        let own = SkillRow { name: "own".into(), content: md("own"), ..SkillRow::default() };
        let one = SkillRow { name: "one".into(), dir: Some(repo.join("a")), ..SkillRow::default() };
        sync(&dir, &[own, one], &root.join("sources"));
        assert_eq!(names(&dir), ["one", "own"]);
        assert_eq!(names(&dir.join("one")), ["SKILL.md", "scripts"]);
        assert_eq!(fs::read_to_string(dir.join("own/SKILL.md")).unwrap(), md("own"));
        fs::remove_dir_all(root).unwrap();
    }
}

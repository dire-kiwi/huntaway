//! The Files tab: a task's files, one of them, and where a name is in them.

use std::collections::{BTreeSet, HashSet};
use std::fs;

use super::run::{Git, canonical, git};
use super::symbols::{self, Definitions};
use super::view::{Out, Repo, bad_path, need, outside, repo_of, run};
use crate::app::Inner;
use crate::contract::types::*;
use crate::error::{Res, invalid};
use crate::platform::text::{head, some};

const MAX_FILES: usize = 50_000;
const MAX_FILE: u64 = 2 * 1024 * 1024;
const SNIFF: usize = 8000;
const MAX_HITS: usize = 1000;
/// How much of a line with a name in it is shown.
const MAX_HIT_TEXT: usize = 400;
const MAX_OPEN: usize = 200;
const MAX_IN_FOLDER: usize = 5000;
const MB: usize = 1024 * 1024;

/// Why a path isn't one of the working tree's, or of the project's.
fn hidden(p: &str, folder: Option<&str>) -> Option<String> {
    let in_git = p.split('/').any(|c| c.eq_ignore_ascii_case(".git"));
    in_git.then(|| format!("not a file of the working tree: {p}")).or_else(|| outside(p, folder?))
}

/// The entries of a list, without the last when it was cut there.
fn entries(out: &Out) -> Vec<String> {
    let text = out.text();
    let mut list: Vec<String> = text.split('\0').map(str::to_owned).collect();
    if out.truncated {
        list.pop();
    }
    list
}
async fn list(g: Git<'_>, repo: &Repo, args: &[&str], max: usize) -> Res<Out> {
    let out = run(g, &[&["--literal-pathspecs", "ls-files", "-z"], args, &repo.scope()].concat(), None, max).await?;
    if out.ok() { Ok(out) } else { Err(invalid("repository", some(&out.stderr).unwrap_or_else(|| "git ls-files failed".into()))) }
}

/// What is in an ignored folder that is open, which git doesn't list.
fn in_folder(repo: &Repo, path: &str) -> Vec<String> {
    let top = canonical(&repo.top).unwrap_or_else(|| repo.top.clone());
    let Some(real) = canonical(&format!("{}/{path}", repo.top)) else { return vec![] };
    if real.strip_prefix(&format!("{top}/")).is_none_or(|rel| hidden(rel, repo.folder.as_deref()).is_some()) {
        return vec![];
    }
    let names = fs::read_dir(&real).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
    let name = |name: String| match fs::metadata(format!("{real}/{name}")) {
        Ok(m) if m.is_dir() => Some(format!("{path}/{name}/")),
        Ok(m) if !m.is_file() => None,
        _ => Some(format!("{path}/{name}")),
    };
    names.filter(|n| !n.eq_ignore_ascii_case(".git")).take(MAX_IN_FOLDER).filter_map(name).collect()
}

pub async fn files(app: &Inner, p: &GitFilesPayload) -> Res<GitTree> {
    let Some(repo) = repo_of(app, &p.id).await? else {
        return Ok(GitTree { reason: Some("not a git repository".into()), ..GitTree::default() });
    };
    let g = git(app, &repo.top);
    let tracked = list(g, &repo, &["--cached", "--stage"], 32 * MB).await?;
    let others = list(g, &repo, &["--others", "--exclude-standard"], 32 * MB).await?;
    let gone: HashSet<String> = entries(&list(g, &repo, &["--deleted"], 32 * MB).await?).into_iter().collect();
    let mut all: BTreeSet<String> = entries(&others).into_iter().collect();
    let cached = entries(&tracked);
    all.extend(cached.iter().filter(|e| !e.starts_with("160000 ")).filter_map(|e| e.split_once('\t')).map(|(_, path)| path.to_owned()));
    all.retain(|f| !f.is_empty() && !f.ends_with('/') && !gone.contains(f));
    let mut truncated = tracked.truncated || others.truncated || all.len() > MAX_FILES;
    let mut ignored = None;
    if p.ignored.unwrap_or(false) {
        let out = list(g, &repo, &["--others", "--ignored", "--exclude-standard", "--directory"], 8 * MB).await?;
        let mut found: BTreeSet<String> = entries(&out).into_iter().filter(|f| !f.is_empty()).collect();
        let folders: Vec<String> = found.iter().filter(|f| f.ends_with('/')).cloned().collect();
        let is_open =
            |o: &&String| bad_path(o).is_none() && hidden(o, repo.folder.as_deref()).is_none() && folders.iter().any(|f| format!("{o}/").starts_with(f));
        for open in p.open.iter().flatten().filter(is_open).take(MAX_OPEN) {
            found.extend(in_folder(&repo, open));
        }
        truncated |= out.truncated || found.len() > MAX_FILES;
        ignored = Some(found.into_iter().take(MAX_FILES).collect());
    }
    Ok(GitTree { available: true, reason: None, folder: repo.folder, files: all.into_iter().take(MAX_FILES).collect(), truncated, ignored })
}

/// A file of the working tree, found through links that stay in it.
pub fn resolve(repo: &Repo, path: &str) -> Res<String> {
    let folder = repo.folder.as_deref();
    let wrong = |why: String| invalid("path", why);
    if let Some(why) = bad_path(path).or_else(|| hidden(path, folder)) {
        return Err(wrong(why));
    }
    let real = canonical(&repo.top).zip(canonical(&format!("{}/{path}", repo.top)));
    let (top, real) = real.ok_or_else(|| wrong(format!("no such file: {path}")))?;
    let Some(rel) = real.strip_prefix(&format!("{top}/")) else { return Err(wrong(format!("{path} is a link out of the repository"))) };
    if hidden(rel, folder).is_some() {
        return Err(wrong(format!("{path} is a link out of the project's files")));
    }
    Ok(real)
}

pub async fn read(app: &Inner, id: &str, path: &str) -> Res<GitFileContent> {
    let repo = need(app, id).await?;
    let real = resolve(&repo, path)?;
    let missing = |_| invalid("path", format!("no such file: {path}"));
    let about = fs::metadata(&real).map_err(missing)?;
    if !about.is_file() {
        return Err(invalid("path", format!("{path} isn't a file")));
    }
    let mut file = GitFileContent { path: path.into(), size: about.len().try_into().unwrap_or(i64::MAX), ..GitFileContent::default() };
    if about.len() > MAX_FILE {
        file.too_large = Some(true);
        return Ok(file);
    }
    let bytes = fs::read(&real).map_err(missing)?;
    if bytes[..bytes.len().min(SNIFF)].contains(&0) {
        file.binary = Some(true);
        return Ok(file);
    }
    file.text = Some(match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => {
            file.not_utf8 = Some(true);
            String::from_utf8_lossy(e.as_bytes()).into_owned()
        }
    });
    Ok(file)
}

fn chars(n: usize) -> i64 {
    n.try_into().unwrap_or(i64::MAX)
}
/// The lines `git grep -n -z` found; a long one is cut around the name. Columns count UTF-16 units, as the clients do.
fn parse_grep(out: &str, name: &str) -> Vec<GitSymbolHit> {
    let Some(defines) = Definitions::of(name) else { return vec![] };
    let hit = |row: &str| {
        let [path, line, full] = row.splitn(3, '\0').collect::<Vec<_>>()[..] else { return None };
        let units: Vec<u16> = full.encode_utf16().collect();
        let at = symbols::find(head(full, 4 * MAX_HIT_TEXT), name).map(|at| full[..at].encode_utf16().count());
        let from = at.filter(|at| *at > MAX_HIT_TEXT / 2).map_or(0, |at| at - MAX_HIT_TEXT / 4);
        Some(GitSymbolHit {
            path: path.into(),
            line: line.parse().ok()?,
            column: at.map_or(-1, |at| chars(at - from)),
            text: String::from_utf16_lossy(&units[from..units.len().min(from + MAX_HIT_TEXT)]),
            definition: units.len() <= 1000 && defines.on(full, path),
        })
    };
    out.split('\n').filter_map(hit).collect()
}

pub async fn symbol(app: &Inner, p: &GitSymbolPayload) -> Res<GitSymbol> {
    if !symbols::is_name(&p.name) {
        return Err(invalid("name", format!("not a symbol's name: {}", head(&p.name, 100))));
    }
    let repo = need(app, &p.id).await?;
    let args =
        ["--literal-pathspecs", "grep", "-n", "-z", "-I", "-w", "-F", "--untracked", "--no-color", "--no-recurse-submodules", "--no-column", "-e", &p.name];
    let out = run(git(app, &repo.top), &[&args[..], &repo.scope()].concat(), None, 4 * MB).await?;
    if !out.ok() && out.code != 1 && !out.truncated {
        return Err(invalid("repository", some(&out.stderr).unwrap_or_else(|| "git grep failed".into())));
    }
    let mut hits = parse_grep(&out.text(), &p.name);
    if out.truncated {
        hits.pop();
    }
    let truncated = out.truncated || hits.len() > MAX_HITS;
    hits.sort_by_key(|h| (!h.definition, Some(&h.path) != p.path.as_ref()));
    hits.truncate(MAX_HITS);
    Ok(GitSymbol { name: p.name.clone(), hits, truncated })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greps_lines_are_read_and_long_ones_cut_around_the_name() {
        let long = format!("{}é run {}", "x".repeat(1000), "y".repeat(1000));
        let hits = parse_grep(&format!("a.ts\x003\x00const run = 1\nb.ts\x0012\x00{long}\nbad line\n"), "run");
        assert_eq!((hits[0].path.as_str(), hits[0].line, hits[0].column, hits[0].definition), ("a.ts", 3, 6, true));
        assert_eq!((hits[1].line, hits[1].column, hits[1].text.chars().count()), (12, 100, 400));
        assert!(hits[1].text[..].chars().skip(100).collect::<String>().starts_with("run "));
        assert_eq!(hits.len(), 2);
    }
}

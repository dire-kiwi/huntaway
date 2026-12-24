//! What a new worktree gets from the project's own folder: the ignored files to copy (its list and the repository's
//! `.worktreeinclude`), and the folders to link.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::Path;

use super::run::{Git, Tried, canonical, git};
use crate::app::Inner;
use crate::contract::types::Project;
use crate::platform::text::{plural, trim_path};
use crate::projects::checks::{entries, folder_error, pattern_error};
use crate::tasks::leftovers::within;

pub const INCLUDE_FILE: &str = ".worktreeinclude";

use super::upstream::Note;

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub copied: Vec<String>,
    pub linked: Vec<String>,
    pub existing: Vec<String>,
    pub skipped: Vec<String>,
    pub include_file: bool,
}
impl Report {
    /// For the task's thread; nothing when there was nothing to bring in.
    pub fn note(&self) -> Option<Note> {
        let (c, l, s) = (self.copied.len(), self.linked.len(), self.skipped.len());
        if c + l + self.existing.len() + s == 0 && !self.include_file {
            return None;
        }
        let copied = (c > 0 || l == 0).then(|| format!("Copied {}", plural(c, "file")));
        let linked = (l > 0).then(|| format!("{} {}", if copied.is_some() { "linked" } else { "Linked" }, plural(l, "folder")));
        let what = [copied, linked].into_iter().flatten().collect::<Vec<_>>().join(" and ");
        let left = if s > 0 { format!(" ({s} left out)") } else { String::new() };
        let mut detail: Vec<String> = self.include_file.then(|| format!("Read {INCLUDE_FILE}")).into_iter().collect();
        for (how, all) in [("copied", &self.copied), ("linked", &self.linked), ("already there:", &self.existing), ("left out:", &self.skipped)] {
            detail.extend(all.iter().map(|p| format!("{how} {p}")));
        }
        Some(Note::new(if s > 0 { "warning" } else { "info" }, format!("{what} from the repository{left}")).with(detail.join("\n")))
    }
}

fn parts(p: &str) -> Vec<&str> {
    p.split('/').filter(|c| !c.is_empty() && *c != ".").collect()
}
fn link_path(p: &str) -> Tried<String> {
    folder_error(p).map_or_else(|| Ok(parts(p).join("/")), Err)
}

/// Whether a pattern without wildcards names this file, or a folder it is in.
fn literal_matches(p: &str, f: &str) -> bool {
    let name = p.trim_end_matches('/');
    let (want, file) = (parts(name), parts(f));
    if name.contains('/') { file.starts_with(&want) } else { file.windows(want.len().max(1)).any(|w| w == want) }
}

fn lstat(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn cant_read(e: impl std::fmt::Display) -> String {
    format!("can't read it ({e})")
}

/// Why a file or folder isn't the repository's own: a link on the way to it, or itself one.
fn no_symlink(top: &str, rel: &str) -> Tried<()> {
    let (mut path, all) = (top.to_owned(), parts(rel));
    for (i, part) in all.iter().enumerate() {
        path = format!("{path}/{part}");
        match lstat(Path::new(&path)).map_err(cant_read)? {
            None => return Ok(()),
            Some(m) if m.is_symlink() && i + 1 == all.len() => return Err("a symbolic link".into()),
            Some(m) if m.is_symlink() => return Err(format!("{} is a symbolic link", all[..=i].join("/"))),
            Some(_) => {}
        }
    }
    Ok(())
}

/// Goes down the folders above a file in the worktree, which must all be folders; makes the missing ones if asked.
fn parents(wt: &str, rel: &str, make: bool) -> Tried<()> {
    let all = parts(rel);
    let mut dir = wt.to_owned();
    for (i, part) in all.iter().enumerate().take(all.len().saturating_sub(1)) {
        dir = format!("{dir}/{part}");
        match lstat(Path::new(&dir)) {
            Ok(Some(m)) if m.is_dir() => {}
            Ok(Some(_)) => return Err(format!("{} in the worktree isn't a folder", all[..=i].join("/"))),
            Ok(None) if make => fs::create_dir(&dir).map_err(|e| format!("creating {dir} failed ({e})"))?,
            Err(e) if make => return Err(format!("checking {dir} failed ({e})")),
            Ok(None) | Err(_) => return Ok(()),
        }
    }
    Ok(())
}

async fn is_ignored(g: Git<'_>, rel: &str) -> bool {
    g.holds(&["check-ignore", "-q", "--", rel]).await
}
async fn ignored(g: Git<'_>, files: &[String]) -> Tried<HashSet<String>> {
    if files.is_empty() {
        return Ok(HashSet::new());
    }
    let list: String = files.iter().map(|f| format!("{f}\0")).collect();
    let out = g.command(&["check-ignore", "-z", "--stdin"]).stdin(list).run().await?;
    if !out.ok() && out.code != 1 {
        return Err(format!("git check-ignore failed: {}", out.stderr.trim()));
    }
    Ok(out.stdout.split('\0').filter(|p| !p.is_empty()).map(str::to_owned).collect())
}

fn include_file(top: &str) -> Tried<Option<String>> {
    let path = Path::new(top).join(INCLUDE_FILE);
    match lstat(&path).map_err(cant_read)? {
        None => Ok(None),
        Some(m) if m.is_symlink() => Err("a symbolic link".into()),
        Some(m) if !m.is_file() => Err("not a file".into()),
        Some(m) if m.len() > 64 * 1024 => Err("bigger than 64 KiB".into()),
        Some(_) => fs::read_to_string(&path).map(Some).map_err(cant_read),
    }
}

/// Copies a file, unless one is there already.
fn copy_one(top: &str, canon_top: &str, wt: &str, rel: &str) -> Tried<bool> {
    no_symlink(top, rel)?;
    let src = format!("{top}/{rel}");
    match lstat(Path::new(&src)).map_err(cant_read)? {
        None => return Err("can't read it (not found)".into()),
        Some(m) if !m.is_file() => return Err("not a file".into()),
        Some(_) => {}
    }
    if !canonical(&src).is_some_and(|real| within(&real, &[canon_top.to_owned()])) {
        return Err("not in the repository".into());
    }
    let dest = format!("{wt}/{rel}");
    if matches!(lstat(Path::new(&dest)), Ok(Some(_))) {
        return Ok(false);
    }
    parents(wt, rel, true)?;
    fs::copy(&src, &dest).map(|_| true).map_err(|e| format!("copying it failed ({e})"))
}

struct Places<'a> {
    top: &'a str,
    canon_top: &'a str,
    wt: &'a str,
}

async fn copy(app: &Inner, report: &mut Report, at: &Places<'_>, worktrees: Option<&str>, patterns: &[String], links: &[String]) -> Tried<()> {
    let (repo, tree) = (git(app, at.top), git(app, at.wt));
    let mut args = vec!["ls-files", "-z", "--others", "--ignored"];
    args.extend(patterns.iter().flat_map(|p| ["-x", p]));
    let listed = repo.out(&args).await?;
    let found: Vec<&str> = listed.split('\0').filter(|p| !p.is_empty() && !p.ends_with('/')).collect();
    for p in patterns.iter().filter(|p| !p.starts_with('!') && !p.contains(['*', '?', '[', '\\'])) {
        if !found.iter().any(|f| literal_matches(p, f)) {
            let there = Path::new(at.top).join(p.trim_start_matches('/')).exists();
            report.skipped.push(format!("{p}: {}", if there { "tracked by git, not copied" } else { "not in the repository" }));
        }
    }
    let mut wanted = vec![];
    for f in found {
        let linked = links.iter().any(|l| within(f, std::slice::from_ref(l)) && Path::new(at.top).join(l).is_dir());
        if linked || worktrees.is_some_and(|w| within(&format!("{}/{f}", at.canon_top), &[w.to_owned()])) {
            continue;
        }
        match parents(at.wt, f, false) {
            Ok(()) => wanted.push(f.to_owned()),
            Err(why) => report.skipped.push(format!("{f}: {why}")),
        }
    }
    let (in_repo, in_tree) = (ignored(repo, &wanted).await?, ignored(tree, &wanted).await?);
    let (wanted, open): (Vec<_>, Vec<_>) = wanted.into_iter().partition(|f| in_repo.contains(f));
    let (todo, tracked): (Vec<_>, Vec<_>) = wanted.into_iter().partition(|f| in_tree.contains(f));
    report.skipped.extend(tracked.iter().map(|f| format!("{f}: not ignored by git on the task's branch")));
    if !open.is_empty() {
        let n = open.len();
        let more = if n > 10 { format!(" and {} more", n - 10) } else { String::new() };
        let some = open[..n.min(10)].join(", ");
        report.skipped.push(format!("{} git doesn't ignore (only ignored files are copied): {some}{more}", plural(n, "matching file")));
    }
    for f in todo {
        match copy_one(at.top, at.canon_top, at.wt, &f) {
            Ok(true) => report.copied.push(f),
            Ok(false) => report.existing.push(f),
            Err(why) => report.skipped.push(format!("{f}: {why}")),
        }
    }
    Ok(())
}

const EXCLUDE_HEADER: &str = "# Folders Huntaway links into task worktrees (a project's Folders to link). Git doesn't take a
# symbolic link for a folder, so a `name/` pattern doesn't ignore the link.
";

fn append(file: &str, text: &str) -> io::Result<()> {
    fs::OpenOptions::new().append(true).create(true).open(file)?.write_all(text.as_bytes())
}

/// Tells git to ignore a link, which a pattern for a folder doesn't.
async fn exclude(g: Git<'_>, rel: &str) -> Tried<()> {
    let file = g.out(&["rev-parse", "--path-format=absolute", "--git-path", "info/exclude"]).await?.trim().to_owned();
    let mut line = "/".to_owned();
    for c in rel.chars() {
        if "\\*?[".contains(c) {
            line.push('\\');
        }
        line.push(c);
    }
    if line.ends_with(' ') {
        line.insert(line.len() - 1, '\\');
    }
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("reading {file}: {e}")),
    };
    if text.lines().any(|l| l == line) {
        return Ok(());
    }
    let start = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
    let header = if text.contains(EXCLUDE_HEADER) { "" } else { EXCLUDE_HEADER };
    if let Some(dir) = Path::new(&file).parent() {
        let _ = fs::create_dir_all(dir);
    }
    append(&file, &format!("{start}{header}{line}\n")).map_err(|e| format!("adding to {file}: {e}"))
}

/// Where the links made in a worktree are written down, so that they can be pointed elsewhere when the project moves.
async fn record_file(g: Git<'_>) -> Tried<String> {
    Ok(format!("{}/huntaway-links", g.out(&["rev-parse", "--absolute-git-dir"]).await?.trim()))
}
async fn record(g: Git<'_>, rel: &str) -> Tried<()> {
    let file = record_file(g).await?;
    if fs::read_to_string(&file).unwrap_or_default().lines().any(|l| l == rel) {
        return Ok(());
    }
    append(&file, &format!("{rel}\n")).map_err(|e| e.to_string())
}
async fn recorded(g: Git<'_>) -> Vec<String> {
    let Ok(file) = record_file(g).await else { return vec![] };
    let safe = |p: &&str| !p.is_empty() && !p.starts_with('/') && p.split('/').all(|c| !["", ".", "..", ".git"].contains(&c));
    fs::read_to_string(file).unwrap_or_default().lines().filter(safe).map(str::to_owned).collect()
}

/// Links a folder; where it goes, or nothing when something is there already.
async fn link(app: &Inner, at: &Places<'_>, rel: &str) -> Tried<Option<String>> {
    let (repo, tree) = (git(app, at.top), git(app, at.wt));
    no_symlink(at.top, rel)?;
    let src = format!("{}/{rel}", at.top);
    match lstat(Path::new(&src)).map_err(cant_read)? {
        None => return Err("not in the repository".into()),
        Some(m) if !m.is_dir() => return Err("not a folder".into()),
        Some(_) => {}
    }
    let real = canonical(&src).ok_or("can't read it")?;
    if !within(&real, &[at.canon_top.to_owned()]) || real == at.canon_top {
        return Err("not in the repository".into());
    }
    if canonical(at.wt).is_some_and(|w| within(&w, &[real])) {
        return Err("the worktree is inside it".into());
    }
    if !repo.out(&["ls-files", "-z", "--", &format!(":(literal){rel}")]).await?.is_empty() {
        return Err("git tracks files in it".into());
    }
    if !is_ignored(repo, rel).await {
        return Err("not ignored by git".into());
    }
    let dest = format!("{}/{rel}", at.wt);
    if matches!(lstat(Path::new(&dest)), Ok(Some(_))) {
        return Ok(None);
    }
    parents(at.wt, rel, true)?;
    std::os::unix::fs::symlink(&src, &dest).map_err(|e| format!("linking it failed ({e})"))?;
    if !is_ignored(tree, rel).await {
        let excluded = exclude(tree, rel).await;
        if excluded.is_err() || !is_ignored(tree, rel).await {
            let _ = fs::remove_file(&dest);
            let why = excluded.err().unwrap_or_else(|| "the repository's .gitignore files say not to ignore it".into());
            return Err(format!("the link would be an untracked file in the worktree ({why})"));
        }
    }
    if let Err(why) = record(tree, rel).await {
        crate::warn!("worktrees", "recording the link {rel} in {}: {why}", at.wt);
    }
    Ok(Some(src))
}

pub async fn bring_in(app: &Inner, project: &Project, wt: &str) -> Tried<Report> {
    let mut report = Report::default();
    let repo = app.config.expand(&project.repo_path);
    let top = git(app, &repo).out(&["rev-parse", "--show-toplevel"]).await?.trim().to_owned();
    let canon_top = canonical(&top).ok_or_else(|| format!("resolving {top}: No such file or directory"))?;
    let mut links = vec![];
    for l in entries(&project.link_folders) {
        match link_path(l) {
            Ok(path) => links.push(path),
            Err(why) => report.skipped.push(why),
        }
    }
    let mut patterns: Vec<String> = entries(&project.copy_files).map(str::to_owned).collect();
    match include_file(&top) {
        Ok(None) => {}
        Ok(Some(text)) => {
            report.include_file = true;
            patterns.extend(entries(&text).map(str::to_owned));
        }
        Err(why) => report.skipped.push(format!("{INCLUDE_FILE}: {why}, not read")),
    }
    patterns.retain(|p| {
        let wrong = pattern_error(p);
        let fine = wrong.is_none();
        report.skipped.extend(wrong);
        fine
    });
    let at = Places { top: &top, canon_top: &canon_top, wt };
    if patterns.iter().any(|p| !p.starts_with('!')) {
        let worktrees = canonical(&app.config.expand(&project.worktrees_root));
        copy(app, &mut report, &at, worktrees.as_deref(), &patterns, &links).await?;
    }
    for rel in links {
        match link(app, &at, &rel).await {
            Ok(Some(to)) => report.linked.push(format!("{rel} -> {to}")),
            Ok(None) => report.existing.push(rel),
            Err(why) => report.skipped.push(format!("{rel}: {why}")),
        }
    }
    Ok(report)
}

/// Points a worktree's links at where their folders are now.
pub async fn relink(app: &Inner, wt: &str, link_folders: &str, map: impl Fn(&str) -> Option<String>) {
    let mut links: BTreeSet<String> = recorded(git(app, wt)).await.into_iter().collect();
    links.extend(entries(link_folders).filter_map(|l| link_path(l).ok()));
    for rel in links {
        let dest = format!("{wt}/{rel}");
        let Some(old) = parents(wt, &rel, false).ok().and_then(|()| fs::read_link(&dest).ok()) else { continue };
        let old = old.to_string_lossy();
        let Some(new) = map(&old).filter(|n| trim_path(n) != trim_path(&old)) else { continue };
        if let Err(e) = fs::remove_file(&dest).and_then(|()| std::os::unix::fs::symlink(&new, &dest)) {
            crate::warn!("worktrees", "pointing {dest} at {new}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_name_is_found_in_any_folder_and_a_path_only_where_it_says() {
        assert!(literal_matches(".env", "a/b/.env") && literal_matches(".env", ".env/x") && literal_matches("/.env", ".env"));
        assert!(literal_matches("a/.env", "a/.env") && !literal_matches("a/.env", "b/a/.env") && !literal_matches("/.env", "a/.env"));
        assert_eq!(link_path("./node_modules//x/"), Ok("node_modules/x".into()));
        assert!(link_path("a/../b").is_err() && link_path("~/x").is_err() && link_path("./").is_err());
    }

    #[test]
    fn a_report_says_what_was_done() {
        let some = |n: usize| (0..n).map(|i| i.to_string()).collect::<Vec<_>>();
        assert_eq!(Report::default().note(), None);
        let read = Report { include_file: true, ..Report::default() }.note().unwrap();
        assert_eq!((read.text.as_str(), read.detail.as_str()), ("Copied 0 files from the repository", "Read .worktreeinclude"));
        let linked = Report { linked: some(1), skipped: some(2), ..Report::default() }.note().unwrap();
        assert_eq!((linked.level, linked.text.as_str()), ("warning", "Linked 1 folder from the repository (2 left out)"));
        let both = Report { copied: some(1), linked: some(2), ..Report::default() }.note().unwrap();
        assert_eq!(both.text, "Copied 1 file and linked 2 folders from the repository");
    }
}

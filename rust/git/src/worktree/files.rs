//! The repository's ignored files a project brings into each new task worktree, before its setup script runs, so the
//! script and the agent can rely on them: `.env` files, local config, credentials, big caches
//! (apps/server/src/git/worktree/files.ts; inventory 04, section 2.4).
//!
//! - `copy_files` (and the repository's `.worktreeinclude`, as Claude Code and Orca read it) are .gitignore-style
//!   patterns (`.env` at any depth, `/.env` only at the top, `config/*.local.json`, `!` to leave one out). Each
//!   untracked file of the repository folder they match is copied when git ignores it, both there and on the task's
//!   branch; a file the worktree already has is never overwritten.
//! - `link_folders` are folders, relative to the repository, symlinked into the worktree instead (a model cache, say).
//!   Each must be ignored by git with nothing tracked in it. A link isn't a folder to git, so a `node_modules/`
//!   pattern doesn't ignore it: when nothing else does, it's added to the repository's `info/exclude`, so the link
//!   isn't committed, doesn't show as untracked, and doesn't keep the worktree from being removed. Removing the
//!   worktree removes the link, not what it points to.
//!
//! Nothing is read through a symlink in the repository (one could lead out of it, to its `.git`, or to tracked files
//! under an ignored name), nor from outside it (no `..`, no absolute paths), and nothing is written through a symlink
//! in the worktree. The links made in each worktree are kept in its git folder (`huntaway-links`), so they're pointed
//! at the repository's new place if it moves, whatever the setting says by then. File names are taken as UTF-8.
//!
//! An I/O error's text is Rust's (`No such file or directory (os error 2)`), not Node's.

use std::collections::HashSet;
use std::fs::Metadata;
use std::io::{ErrorKind, Write};

use crate::git::{Git, GitOptions, canonicalize};
use crate::paths::{path_starts_with, plural_n, same_path, strip_path_prefix};
use crate::worktree::failed::{WorktreeFailed, fail};

/// The repository's own list of files to copy, as other tools read it.
pub const INCLUDE_FILE: &str = ".worktreeinclude";

/// What [`bring_in`] did, for the task's thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub copied: Vec<String>,
    pub linked: Vec<String>,
    /// Already in the worktree (checked out, or from an earlier setup), so left as they are.
    pub existing: Vec<String>,
    /// What was asked for but not brought in, and why.
    pub skipped: Vec<String>,
    /// Whether the repository's `.worktreeinclude` was read.
    pub include_file: bool,
}

/// A list setting's entries (projects/checks.ts `entries`): its lines trimmed, without blank ones and `#` comments.
pub fn entries(text: &str) -> Vec<String> {
    text.split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

fn sentence(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        None => String::new(),
        Some(f) => f.to_uppercase().chain(c).collect(),
    }
}

/// The thread event for the report (whether it's a warning, text and detail), or None when nothing was asked for.
pub fn report_event(r: &Report) -> Option<(bool, String, String)> {
    let (c, l, e, s) = (
        r.copied.len(),
        r.linked.len(),
        r.existing.len(),
        r.skipped.len(),
    );
    if c + l + e + s == 0 && !r.include_file {
        return None;
    }
    let mut parts = Vec::new();
    if c > 0 || l == 0 {
        parts.push(format!("Copied {c} file{}", plural_n(c)));
    }
    if l > 0 {
        parts.push(format!("linked {l} folder{}", plural_n(l)));
    }
    let mut text = format!("{} from the repository", sentence(&parts.join(" and ")));
    if s > 0 {
        text.push_str(&format!(" ({s} left out)"));
    }
    let mut detail: Vec<String> = Vec::new();
    if r.include_file {
        detail.push(format!("Read {INCLUDE_FILE}"));
    }
    detail.extend(r.copied.iter().map(|p| format!("copied {p}")));
    detail.extend(r.linked.iter().map(|p| format!("linked {p}")));
    detail.extend(r.existing.iter().map(|p| format!("already there: {p}")));
    detail.extend(r.skipped.iter().map(|p| format!("left out: {p}")));
    Some((s > 0, text, detail.join("\n")))
}

/// Why a `copy_files` pattern can't be used, if it can't: it mustn't climb out with `..`.
pub fn check_pattern(p: &str) -> Option<String> {
    let q = p.strip_prefix('!').unwrap_or(p);
    q.split('/')
        .any(|c| c == "..")
        .then(|| format!("{q}: patterns are relative to the repository, without .."))
}

/// A `link_folders` entry as a path relative to the repository, or why it isn't one.
pub fn link_path(p: &str) -> Result<String, String> {
    let path = p.trim_end_matches('/');
    if path.starts_with('/') || p.starts_with('~') {
        return Err(format!("{p}: folders are relative to the repository"));
    }
    let mut out = Vec::new();
    for c in path.split('/') {
        if c.is_empty() || c == "." {
            continue;
        }
        if c == ".." || c == ".git" {
            return Err(format!(
                "{p}: folders are relative to the repository, inside it, without .. or .git"
            ));
        }
        out.push(c);
    }
    if out.is_empty() {
        return Err(format!("{p}: name a folder inside the repository"));
    }
    Ok(out.join("/"))
}

/// The components of a relative path.
fn components(p: &str) -> Vec<&str> {
    p.split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect()
}

/// Whether a pattern names a path rather than matching several (no wildcards, not a negation).
fn is_literal(p: &str) -> bool {
    !p.starts_with('!') && !p.contains(['*', '?', '[', '\\'])
}

/// Whether file `f` is (or is in) what literal pattern `p` names, as git would match it: a pattern with a slash before
/// its end is anchored at the top, one without matches at any depth.
pub fn literal_matches(p: &str, f: &str) -> bool {
    let name = p.trim_end_matches('/');
    let anchored = name.contains('/');
    let want = components(name.trim_start_matches('/'));
    let fc = components(f);
    let starts = |from: usize| {
        want.len() <= fc.len().saturating_sub(from)
            && fc.len() >= from
            && want.iter().enumerate().all(|(i, c)| fc[from + i] == *c)
    };
    if anchored {
        return starts(0);
    }
    (0..fc.len()).any(starts)
}

fn join(a: &str, b: &str) -> String {
    if b.is_empty() {
        a.to_owned()
    } else {
        format!("{}/{b}", a.trim_end_matches('/'))
    }
}

fn dirname(p: &str) -> String {
    let t = p.trim_end_matches('/');
    match t.rfind('/') {
        Some(i) if i > 0 => p[..i].to_owned(),
        _ => "/".to_owned(),
    }
}

/// `lstat`, or None when nothing is there.
fn lstat(path: &str) -> Result<Option<Metadata>, std::io::Error> {
    match std::fs::symlink_metadata(path) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether `p` is a folder, through symlinks.
fn is_dir(p: &str) -> bool {
    std::fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

/// Refuses `rel` of the repository at `top` if it, or a folder it's in, is a symlink: the git checks that it's ignored
/// and untracked are of its own path, not of where a link leads. None when it isn't one.
fn symlink_in(top: &str, rel: &str) -> Option<String> {
    let mut path = top.to_owned();
    let cs = components(rel);
    for (i, c) in cs.iter().enumerate() {
        path = join(&path, c);
        match lstat(&path) {
            Err(e) => return Some(format!("can't read it ({e})")),
            Ok(None) => return None,
            Ok(Some(m)) if m.file_type().is_symlink() => {
                return Some(if i + 1 == cs.len() {
                    "a symbolic link".to_owned()
                } else {
                    format!(
                        "{} is a symbolic link",
                        strip_path_prefix(&path, top).unwrap_or_else(|| path.clone())
                    )
                });
            }
            Ok(Some(_)) => {}
        }
    }
    None
}

/// Why `rel` can't go in the worktree `wt`, if it can't: one of the folders it's in there is a symlink, or something
/// else that isn't a folder.
fn not_a_folder(wt: &str, rel: &str) -> Option<String> {
    let mut dir = wt.to_owned();
    let cs = components(rel);
    for c in &cs[..cs.len().saturating_sub(1)] {
        dir = join(&dir, c);
        match lstat(&dir) {
            Err(_) | Ok(None) => return None,
            Ok(Some(m)) if !m.file_type().is_dir() => {
                return Some(format!(
                    "{} in the worktree isn't a folder",
                    strip_path_prefix(&dir, wt).unwrap_or_else(|| dir.clone())
                ));
            }
            Ok(Some(_)) => {}
        }
    }
    None
}

/// Creates the folders `rel` is in inside the worktree `wt`, refusing to go through a symlink (or anything else that
/// isn't a folder) on the way.
fn make_parents(wt: &str, rel: &str) -> Option<String> {
    let mut dir = wt.to_owned();
    let cs = components(rel);
    for c in &cs[..cs.len().saturating_sub(1)] {
        dir = join(&dir, c);
        match lstat(&dir) {
            Err(e) => return Some(format!("checking {dir} failed ({e})")),
            Ok(None) => {
                if let Err(e) = std::fs::create_dir(&dir) {
                    return Some(format!("creating {dir} failed ({e})"));
                }
            }
            Ok(Some(m)) if !m.file_type().is_dir() => {
                return Some(format!(
                    "{} in the worktree isn't a folder",
                    strip_path_prefix(&dir, wt).unwrap_or_else(|| dir.clone())
                ));
            }
            Ok(Some(_)) => {}
        }
    }
    None
}

/// Whether git ignores `rel` in the checkout at `dir`.
async fn is_ignored(g: &Git, dir: &str, rel: &str) -> bool {
    g.run(dir, &["check-ignore", "-q", "--", rel])
        .await
        .map(|o| o.ok)
        .unwrap_or(false)
}

/// Which of `files` git ignores in the checkout at `dir` (tracked files aren't).
async fn ignored(g: &Git, dir: &str, files: &[String]) -> Result<HashSet<String>, WorktreeFailed> {
    if files.is_empty() {
        return Ok(HashSet::new());
    }
    let stdin: String = files.iter().map(|f| format!("{f}\0")).collect();
    let out = g
        .run_with(
            dir,
            &["check-ignore", "-z", "--stdin"],
            GitOptions::stdin(stdin),
        )
        .await?;
    // 1 is none of them.
    if !out.ok && out.code != 1 {
        return fail(format!("git check-ignore failed: {}", out.stderr.trim()));
    }
    Ok(out
        .stdout
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect())
}

/// The repository's `.worktreeinclude`, if it has one: a file of its own, not a symlink (which could lead anywhere,
/// and its lines end up in the thread).
fn include_file(top: &str) -> Result<Option<String>, String> {
    let path = join(top, INCLUDE_FILE);
    let meta = match lstat(&path) {
        Err(e) => return Err(format!("can't read it ({e})")),
        Ok(None) => return Ok(None),
        Ok(Some(m)) => m,
    };
    if meta.file_type().is_symlink() {
        return Err("a symbolic link".into());
    }
    if !meta.file_type().is_file() {
        return Err("not a file".into());
    }
    if meta.len() > 64 * 1024 {
        return Err("bigger than 64 KiB".into());
    }
    std::fs::read(&path)
        .map(|b| crate::git::text(&b))
        .map(Some)
        .map_err(|e| format!("can't read it ({e})"))
}

/// Copies `rel` from the repository at `top` into the worktree `wt`: true if copied, false if the worktree has it
/// already, or why it can't be.
fn copy_one(top: &str, canon_top: &str, wt: &str, rel: &str) -> Result<bool, String> {
    if let Some(sym) = symlink_in(top, rel) {
        return Err(sym);
    }
    let src = join(top, rel);
    match lstat(&src) {
        Err(e) => return Err(format!("can't read it ({e})")),
        Ok(None) => return Err("can't read it (not found)".into()),
        Ok(Some(m)) if !m.file_type().is_file() => return Err("not a file".into()),
        Ok(Some(_)) => {}
    }
    match canonicalize(&src) {
        Some(r) if path_starts_with(&r, canon_top) => {}
        _ => return Err("not in the repository".into()),
    }
    let dest = join(wt, rel);
    if let Ok(Some(_)) = lstat(&dest) {
        return Ok(false);
    }
    if let Some(why) = make_parents(wt, rel) {
        return Err(why);
    }
    std::fs::copy(&src, &dest).map_err(|e| format!("copying it failed ({e})"))?;
    Ok(true)
}

/// Copies the files `patterns` match, except those under `links` (which are linked instead) and the project's
/// worktrees folder `worktrees`.
#[allow(clippy::too_many_arguments)]
async fn copy(
    g: &Git,
    report: &mut Report,
    top: &str,
    canon_top: &str,
    worktrees: Option<&str>,
    wt: &str,
    patterns: &[String],
    links: &[String],
) -> Result<(), WorktreeFailed> {
    let mut args: Vec<&str> = vec!["ls-files", "-z", "--others", "--ignored"];
    for p in patterns {
        args.push("-x");
        args.push(p);
    }
    let out = g.ok(top, &args).await?;
    // A nested repository (a worktree kept in the repository, say) is listed as a folder.
    let found: Vec<&str> = out
        .split('\0')
        .filter(|p| !p.is_empty() && !p.ends_with('/'))
        .collect();
    for p in patterns.iter().filter(|p| is_literal(p)) {
        if !found.iter().any(|f| literal_matches(p, f)) {
            let there = std::path::Path::new(&join(top, p.trim_start_matches('/'))).exists();
            let why = if there {
                "tracked by git, not copied"
            } else {
                "not in the repository"
            };
            report.skipped.push(format!("{p}: {why}"));
        }
    }
    let mut wanted: Vec<String> = Vec::new();
    for f in &found {
        // What's in a folder that's linked comes with it.
        if links
            .iter()
            .any(|l| path_starts_with(f, l) && is_dir(&join(top, l)))
        {
            continue;
        }
        if let Some(w) = worktrees
            && path_starts_with(&join(canon_top, f), w)
        {
            continue;
        }
        // Not into the worktree through a symlink (which git can't say it ignores, either).
        match not_a_folder(wt, f) {
            Some(why) => report.skipped.push(format!("{f}: {why}")),
            None => wanted.push((*f).to_owned()),
        }
    }
    let in_repo = ignored(g, top, &wanted).await?;
    let in_wt = ignored(g, wt, &wanted).await?;
    let mut not_ignored: Vec<&str> = Vec::new();
    let mut todo: Vec<&str> = Vec::new();
    for f in &wanted {
        if !in_repo.contains(f) {
            not_ignored.push(f);
        } else if !in_wt.contains(f) {
            report
                .skipped
                .push(format!("{f}: not ignored by git on the task's branch"));
        } else {
            todo.push(f);
        }
    }
    if !not_ignored.is_empty() {
        let n = not_ignored.len();
        let more = if n > 10 {
            format!(" and {} more", n - 10)
        } else {
            String::new()
        };
        let first: Vec<&str> = not_ignored.iter().take(10).copied().collect();
        report.skipped.push(format!(
            "{n} matching file{} git doesn't ignore (only ignored files are copied): {}{more}",
            plural_n(n),
            first.join(", ")
        ));
    }
    for f in todo {
        match copy_one(top, canon_top, wt, f) {
            Err(why) => report.skipped.push(format!("{f}: {why}")),
            Ok(true) => report.copied.push(f.to_owned()),
            Ok(false) => report.existing.push(f.to_owned()),
        }
    }
    Ok(())
}

const EXCLUDE_HEADER: &str = "# Folders Huntaway links into task worktrees (a project's Folders to link). Git doesn't take a\n# symbolic link for a folder, so a `name/` pattern doesn't ignore the link.\n";

/// Adds `/<rel>` to the `info/exclude` of the repository that worktree `wt` is of (shared by all its worktrees), once.
/// Read and appended to with nothing in between that yields, so links set up at once don't lose each other's lines.
async fn exclude(g: &Git, wt: &str, rel: &str) -> Result<(), WorktreeFailed> {
    let file = g
        .ok(
            wt,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "info/exclude",
            ],
        )
        .await?
        .trim()
        .to_owned();
    let mut line = String::from("/");
    for ch in rel.chars() {
        if "\\*?[".contains(ch) {
            line.push('\\');
        }
        line.push(ch);
    }
    if line.ends_with(' ') {
        line.pop();
        line.push_str("\\ ");
    }
    let text = match std::fs::read(&file) {
        Ok(b) => crate::git::text(&b),
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return fail(format!("reading {file}: {e}")),
    };
    if text.split('\n').any(|l| l == line) {
        return Ok(());
    }
    let mut add = String::new();
    if !text.is_empty() && !text.ends_with('\n') {
        add.push('\n');
    }
    if !text.contains(EXCLUDE_HEADER) {
        add.push_str(EXCLUDE_HEADER);
    }
    add.push_str(&line);
    add.push('\n');
    let _ = std::fs::create_dir_all(dirname(&file));
    append(&file, &add).map_err(|e| WorktreeFailed::new(format!("adding to {file}: {e}")))
}

fn append(file: &str, text: &str) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)?
        .write_all(text.as_bytes())
}

/// The file in a worktree's git folder that lists the links made in it, one path per line. It goes with the worktree
/// when git removes it.
const RECORD: &str = "huntaway-links";

async fn record_file(g: &Git, wt: &str) -> Result<String, crate::git::GitFailed> {
    let d = g.ok(wt, &["rev-parse", "--absolute-git-dir"]).await?;
    Ok(join(d.trim(), RECORD))
}

/// Adds `rel` to the links recorded for worktree `wt`.
async fn record(g: &Git, wt: &str, rel: &str) -> Result<(), String> {
    let file = record_file(g, wt).await.map_err(|e| e.to_string())?;
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    if text.split('\n').any(|l| l == rel) {
        return Ok(());
    }
    append(&file, &format!("{rel}\n")).map_err(|e| e.to_string())
}

/// The links recorded for worktree `wt`, as paths inside it.
async fn recorded(g: &Git, wt: &str) -> Vec<String> {
    let Ok(file) = record_file(g, wt).await else {
        return Vec::new();
    };
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    text.split('\n')
        .filter(|p| {
            !p.is_empty()
                && !p.starts_with('/')
                && p.split('/')
                    .all(|c| !c.is_empty() && c != "." && c != ".." && c != ".git")
        })
        .map(str::to_owned)
        .collect()
}

/// Links folder `rel` of the repository at `top` into the worktree `wt`: what it links to, None if the worktree has
/// something there already, or why it can't.
async fn link(
    g: &Git,
    top: &str,
    canon_top: &str,
    wt: &str,
    rel: &str,
) -> Result<Option<String>, String> {
    if let Some(sym) = symlink_in(top, rel) {
        return Err(sym);
    }
    let src = join(top, rel);
    match lstat(&src) {
        Err(e) => return Err(format!("can't read it ({e})")),
        Ok(None) => return Err("not in the repository".into()),
        Ok(Some(m)) if !m.file_type().is_dir() => return Err("not a folder".into()),
        Ok(Some(_)) => {}
    }
    let Some(real) = canonicalize(&src) else {
        return Err("can't read it".into());
    };
    if !path_starts_with(&real, canon_top) || same_path(&real, canon_top) {
        return Err("not in the repository".into());
    }
    if let Some(w) = canonicalize(wt)
        && path_starts_with(&w, &real)
    {
        return Err("the worktree is inside it".into());
    }
    let literal = format!(":(literal){rel}");
    let tracked = g
        .run(top, &["ls-files", "-z", "--", &literal])
        .await
        .map_err(|e| e.reason)?;
    if !tracked.ok {
        return Err(format!("git ls-files failed: {}", tracked.stderr.trim()));
    }
    if !tracked.stdout.is_empty() {
        return Err("git tracks files in it".into());
    }
    if !is_ignored(g, top, rel).await {
        return Err("not ignored by git".into());
    }
    let dest = join(wt, rel);
    if let Ok(Some(_)) = lstat(&dest) {
        return Ok(None);
    }
    if let Some(why) = make_parents(wt, rel) {
        return Err(why);
    }
    std::os::unix::fs::symlink(&src, &dest).map_err(|e| format!("linking it failed ({e})"))?;
    if !is_ignored(g, wt, rel).await {
        let excluded = exclude(g, wt, rel).await;
        if excluded.is_err() || !is_ignored(g, wt, rel).await {
            let _ = std::fs::remove_file(&dest);
            let why = match excluded {
                Err(e) => e.reason,
                Ok(()) => "the repository's .gitignore files say not to ignore it".into(),
            };
            return Err(format!(
                "the link would be an untracked file in the worktree ({why})"
            ));
        }
    }
    if let Err(e) = record(g, wt, rel).await {
        tracing::warn!(module = "git", "recording the link {rel} in {wt}: {e}");
    }
    Ok(Some(src))
}

/// What [`bring_in`] reads of the project: its repository (`~` expanded), worktrees folder and the two settings.
#[derive(Debug, Clone)]
pub struct Bring<'a> {
    pub repo_path: &'a str,
    pub worktrees_root: &'a str,
    pub copy_files: &'a str,
    pub link_folders: &'a str,
}

/// Copy and link the project's files into its task worktree `wt` (see the module's documentation). Fails with why it
/// couldn't start.
pub async fn bring_in(g: &Git, project: &Bring<'_>, wt: &str) -> Result<Report, WorktreeFailed> {
    let mut report = Report::default();
    let top = g
        .ok(project.repo_path, &["rev-parse", "--show-toplevel"])
        .await?
        .trim()
        .to_owned();
    let Some(canon_top) = canonicalize(&top) else {
        return fail(format!("resolving {top}: No such file or directory"));
    };
    let mut links: Vec<String> = Vec::new();
    for l in entries(project.link_folders) {
        match link_path(&l) {
            Ok(p) => links.push(p),
            Err(e) => report.skipped.push(e),
        }
    }
    let mut patterns = entries(project.copy_files);
    match include_file(&top) {
        Ok(Some(text)) => {
            report.include_file = true;
            patterns.extend(entries(&text));
        }
        Ok(None) => {}
        Err(e) => report
            .skipped
            .push(format!("{INCLUDE_FILE}: {e}, not read")),
    }
    let mut usable = Vec::new();
    for p in patterns {
        match check_pattern(&p) {
            Some(e) => report.skipped.push(e),
            None => usable.push(p),
        }
    }
    if usable.iter().any(|p| !p.starts_with('!')) {
        let worktrees = canonicalize(project.worktrees_root);
        copy(
            g,
            &mut report,
            &top,
            &canon_top,
            worktrees.as_deref(),
            wt,
            &usable,
            &links,
        )
        .await?;
    }
    for rel in &links {
        match link(g, &top, &canon_top, wt, rel).await {
            Err(why) => report.skipped.push(format!("{rel}: {why}")),
            Ok(None) => report.existing.push(rel.clone()),
            Ok(Some(to)) => report.linked.push(format!("{rel} -> {to}")),
        }
    }
    Ok(report)
}

/// Points the folder links in worktree `wt` that lead into the repository's old folder at its new one, after the
/// repository moved and the worktree was repaired (`map` gives a path's new place): those recorded for it, and those
/// the project's `link_folders` name. For relocation (`Relocation`, 6.11).
pub async fn relink(g: &Git, wt: &str, link_folders: &str, map: impl Fn(&str) -> Option<String>) {
    let mut links = recorded(g, wt).await;
    for l in entries(link_folders) {
        if let Ok(p) = link_path(&l) {
            links.push(p);
        }
    }
    links.sort();
    links.dedup();
    for rel in links {
        // Not through a symlink in the worktree.
        if not_a_folder(wt, &rel).is_some() {
            continue;
        }
        let dest = join(wt, &rel);
        let Ok(old) = std::fs::read_link(&dest) else {
            continue;
        };
        let old = old.to_string_lossy().into_owned();
        let Some(new) = map(&old) else { continue };
        if same_path(&new, &old) {
            continue;
        }
        let moved =
            std::fs::remove_file(&dest).and_then(|()| std::os::unix::fs::symlink(&new, &dest));
        if let Err(e) = moved {
            tracing::warn!(module = "git", "pointing {dest} at {new}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // files.test.ts: checks what the settings name (the `checkFileList` cases are the projects area's).
    #[test]
    fn checks_what_the_settings_name() {
        assert_eq!(link_path("./models/cache/"), Ok("models/cache".to_owned()));
        for bad in [
            "/etc",
            "~/x",
            "../x",
            "a/../../x",
            ".",
            ".git",
            "a/.git/hooks",
        ] {
            assert!(link_path(bad).is_err(), "{bad}");
        }
        assert_eq!(check_pattern("!/config/*.json"), None);
        assert!(check_pattern("a/../b").is_some() && check_pattern("!../b").is_some());
    }

    // files.test.ts: matches literal patterns as git would.
    #[test]
    fn matches_literal_patterns_as_git_would() {
        let m = literal_matches;
        assert!(
            m(".env", ".env")
                && m(".env", "a/b/.env")
                && m("build/", "build/x")
                && m("build", "a/build/x")
        );
        assert!(
            m("/.env", ".env") && !m("/.env", "a/.env") && m("a/b", "a/b/c") && !m("a/b", "x/a/b")
        );
        assert!(!m(".env", ".env.local") && !m("build", "builder/x"));
    }

    #[test]
    fn reports_what_it_brought_in() {
        assert_eq!(report_event(&Report::default()), None);
        let r = Report {
            copied: vec!["a".into()],
            linked: vec!["n -> /r/n".into(), "c -> /r/c".into()],
            skipped: vec!["x: why".into()],
            include_file: true,
            ..Default::default()
        };
        assert_eq!(
            report_event(&r),
            Some((
                true,
                "Copied 1 file and linked 2 folders from the repository (1 left out)".into(),
                "Read .worktreeinclude\ncopied a\nlinked n -> /r/n\nlinked c -> /r/c\nleft out: x: why".into()
            ))
        );
        let only_links = Report {
            linked: vec!["n -> /r/n".into()],
            ..Default::default()
        };
        assert_eq!(
            report_event(&only_links).unwrap().1,
            "Linked 1 folder from the repository"
        );
    }
}

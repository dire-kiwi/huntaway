//! What would be lost with a worktree: changes that aren't committed, and commits on no branch.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::run::{Git, Tried, canonical, git};
use crate::platform::text::plural;
use crate::tasks::leftovers::within;

/// Whether a worktree git won't remove may be deleted as a folder: it is in the project's folder for them, and isn't a
/// repository of its own.
pub async fn removable_by_hand(g: Git<'_>, worktrees_root: &str, wt: &str) -> bool {
    let real = |p: &str| canonical(p).unwrap_or_else(|| p.to_owned());
    let (root, wt, repo) = (real(worktrees_root), real(wt), real(g.dir));
    if !within(&wt, std::slice::from_ref(&root)) || wt == root || wt == repo {
        return false;
    }
    match git(g.app, &wt).run(&["rev-parse", "--absolute-git-dir"]).await {
        Ok(out) if out.ok() => !out.stdout.trim().ends_with("/.git"),
        _ => true,
    }
}

async fn hash_object(g: Git<'_>, path: &str) -> Tried<String> {
    let out = g.command(&["hash-object", "--stdin-paths"]).env("GIT_OPTIONAL_LOCKS", "0").stdin(format!("{path}\n")).run().await?;
    if out.ok() { Ok(out.stdout.trim().to_owned()) } else { Err(format!("git hash-object -- {path} failed: {}", out.stderr.trim())) }
}

/// The files that aren't committed, a line each as `git status` writes them; with those git was told not to look at.
pub async fn uncommitted(g: Git<'_>) -> Tried<Vec<String>> {
    let read = async |args: &[&str]| {
        let out = g.command(args).env("GIT_OPTIONAL_LOCKS", "0").run().await?;
        if out.ok() { Ok(out.stdout) } else { Err(format!("git {} failed: {}", args.join(" "), out.stderr.trim())) }
    };
    let status = read(&["status", "--porcelain", "--untracked-files=all", "--ignore-submodules=none"]).await?;
    let mut found: Vec<String> = status.lines().filter(|l| !l.trim().is_empty()).map(str::to_owned).collect();
    let index = read(&["ls-files", "-v", "-s", "-z"]).await?;
    let file_mode = g.says(&["config", "--type=bool", "core.fileMode"]).await.as_deref() != Some("false");
    for entry in index.split('\0') {
        let Some((about, path)) = entry.split_once('\t') else { continue };
        let [tag, mode, object] = about.split(' ').take(3).collect::<Vec<_>>()[..] else { continue };
        let assumed = tag.chars().all(|c| c.is_ascii_lowercase());
        if !assumed && tag != "S" {
            continue;
        }
        let file = match std::fs::symlink_metadata(Path::new(g.dir).join(path)) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("checking {path}: {e}")),
        };
        let same = file.is_file()
            && ["100644", "100755"].contains(&mode)
            && (!file_mode || (file.permissions().mode() & 0o100 != 0) == (mode == "100755"))
            && hash_object(g, path).await? == object;
        if !same {
            found.push(format!(" M {path} (marked {})", if assumed { "assume-unchanged" } else { "skip-worktree" }));
        }
    }
    Ok(found)
}

/// How many commits a worktree has that no branch, tag or remote has.
pub async fn strays(g: Git<'_>) -> Tried<usize> {
    let why = |e: String| format!("checking the worktree for commits on no branch: {e}");
    let count = g.out(&["rev-list", "--count", "HEAD", "--not", "--branches", "--remotes", "--tags"]).await.map_err(why)?;
    count.trim().parse().map_err(|e| why(format!("{e}")))
}
pub async fn no_strays(g: Git<'_>) -> Tried<()> {
    match strays(g).await? {
        0 => Ok(()),
        n => Err(format!("worktree has {} on no branch (a detached HEAD), which would be lost", plural(n, "commit"))),
    }
}

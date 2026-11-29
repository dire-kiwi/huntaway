//! What removing a worktree checks first (apps/server/src/git/worktree/remove.ts; inventory 04, sections 2.6 and 9:
//! removal never loses work).

use std::os::unix::fs::PermissionsExt;

use crate::git::{Git, GitOptions, real};
use crate::paths::{path_starts_with, same_path, split_nul};
use crate::worktree::failed::{WorktreeFailed, fail};

/// Whether `wt` may be removed by hand when git won't remove it as a worktree: a folder inside the project's worktrees
/// folder `worktrees_root` that isn't the repository (or another main checkout), so a stray folder there, or a
/// misconfigured worktrees folder, can't cost work kept elsewhere.
pub async fn removable_by_hand(g: &Git, worktrees_root: &str, repo: &str, wt: &str) -> bool {
    let root = real(worktrees_root);
    let wt_c = real(wt);
    let repo_c = real(repo);
    if !path_starts_with(&wt_c, &root) || same_path(&wt_c, &root) || same_path(&wt_c, &repo_c) {
        return false;
    }
    // A main checkout's git dir is its own `.git`; a linked worktree's is under the repository's.
    match g.run(&wt_c, &["rev-parse", "--absolute-git-dir"]).await {
        Ok(o) if o.ok => !o.stdout.trim().ends_with("/.git"),
        _ => true,
    }
}

/// The object id git would give file `path` (relative to `wt`), read through `--stdin-paths`.
async fn hash_object(
    g: &Git,
    wt: &str,
    path: &str,
    no_locks: bool,
) -> Result<String, WorktreeFailed> {
    let out = g
        .run_with(
            wt,
            &["hash-object", "--stdin-paths"],
            GitOptions {
                stdin: Some(format!("{path}\n").into_bytes()),
                no_locks,
                ..Default::default()
            },
        )
        .await?;
    if !out.ok {
        return fail(format!(
            "git hash-object -- {path} failed: {}",
            out.stderr.trim()
        ));
    }
    Ok(out.stdout.trim().to_owned())
}

/// What in worktree `wt` isn't committed (`git status --porcelain`, trimmed), whatever the repository's settings hide:
/// every untracked file, every submodule change, and changes to tracked files marked assume-unchanged or
/// skip-worktree. Ignored files don't count. "" when nothing. `no_locks` for a read that polls (HE-51's mark): git then
/// doesn't take the worktree's index lock, nor write the index back with fresher stat info, so a git command run there
/// meanwhile isn't refused.
pub async fn uncommitted(g: &Git, wt: &str, no_locks: bool) -> Result<String, WorktreeFailed> {
    let status = g
        .ok_with(
            wt,
            &[
                "status",
                "--porcelain",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ],
            GitOptions::no_locks(no_locks),
        )
        .await?;
    let mut out: Vec<String> = status
        .split('\n')
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
        .collect();
    // git status skips marked files, so they're compared with the index here: content and, with core.fileMode (git's
    // default), the executable bit. One that isn't on disk (left out of a sparse checkout, say) has nothing to lose.
    let index = g
        .ok_with(
            wt,
            &["ls-files", "-v", "-s", "-z"],
            GitOptions::no_locks(no_locks),
        )
        .await?;
    let file_mode = g
        .run_with(
            wt,
            &["config", "--type=bool", "core.fileMode"],
            GitOptions::no_locks(no_locks),
        )
        .await
        .map(|o| o.stdout.trim() != "false")
        .unwrap_or(true);
    for entry in split_nul(&index) {
        // "<tag> <mode> <object> <stage>\t<path>"; a lowercase tag is assume-unchanged, S skip-worktree.
        let Some((head, path)) = entry.split_once('\t') else {
            continue;
        };
        let mut fields = head.split(' ');
        let (Some(tag), Some(mode), Some(object)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let assumed = !tag.is_empty() && tag.chars().all(|c| c.is_ascii_lowercase());
        if !(assumed || tag == "S") {
            continue;
        }
        let file = match std::fs::symlink_metadata(format!("{wt}/{path}")) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return fail(format!("checking {path}: {e}")),
        };
        // Only a regular file is compared; anything else counts as changed.
        let executable = file.permissions().mode() & 0o100 != 0;
        let same = file.file_type().is_file()
            && (mode == "100644" || mode == "100755")
            && (!file_mode || executable == (mode == "100755"))
            && hash_object(g, wt, path, no_locks).await? == object;
        if !same {
            out.push(format!(
                " M {path} (marked {})",
                if assumed {
                    "assume-unchanged"
                } else {
                    "skip-worktree"
                }
            ));
        }
    }
    Ok(out.join("\n"))
}

/// How many commits a worktree's HEAD has that no branch, remote branch or tag has: a detached HEAD's, which nothing
/// but the worktree keeps (they'd be garbage once it's gone).
pub async fn stray(g: &Git, wt: &str) -> Result<u64, WorktreeFailed> {
    let o = g
        .run(
            wt,
            &[
                "rev-list",
                "--count",
                "HEAD",
                "--not",
                "--branches",
                "--remotes",
                "--tags",
            ],
        )
        .await?;
    if !o.ok {
        return fail(format!("git rev-list failed: {}", o.stderr.trim()));
    }
    o.stdout
        .trim()
        .parse()
        .map_err(|_| WorktreeFailed::new("invalid digit found in string"))
}

/// Fails if worktree `wt` has commits on no branch (see [`stray`]), which removing it would lose.
pub async fn no_strays(g: &Git, wt: &str) -> Result<(), WorktreeFailed> {
    let n = stray(g, wt)
        .await
        .map_err(|e| e.within("checking the worktree for commits on no branch"))?;
    if n > 0 {
        return fail(format!(
            "worktree has {n} commit{} on no branch (a detached HEAD), which would be lost",
            if n == 1 { "" } else { "s" }
        ));
    }
    Ok(())
}

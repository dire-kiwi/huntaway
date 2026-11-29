//! Restoring a worktree's files to a checkpoint (apps/server/src/git/checkpoints/restore.ts). Paths are bytes; one
//! that isn't UTF-8 is left as it is.

use std::collections::HashSet;
use std::fs::Metadata;

use super::model::CheckpointError;
use super::tools::{Tools, fs_path, head, lossy, nul_list, scratch_index, split_nul};

/// What a restore did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Restored {
    pub written: i64,
    pub removed: i64,
    /// Files left as they are: submodules and other repositories, files the index marks skip-worktree or
    /// assume-unchanged, files the checkpoints don't have (see `safe_to_write`), and paths that aren't UTF-8.
    pub skipped: Vec<String>,
    /// The files written or removed.
    pub changed: HashSet<Vec<u8>>,
    /// The files marked skip-worktree or assume-unchanged.
    pub hidden: HashSet<Vec<u8>>,
}

/// The normal parts of a relative path, as Rust's `Path::components` gives them: None if it has any other (root,
/// `..`, a `.` past the first).
fn parts(rel: &[u8]) -> Option<Vec<&[u8]>> {
    if rel.starts_with(b"/") {
        return None;
    }
    let ps: Vec<&[u8]> = rel
        .split(|&b| b == b'/')
        .enumerate()
        .filter(|(i, p)| !p.is_empty() && !(*p == b"." && *i > 0))
        .map(|(_, p)| p)
        .collect();
    if ps.iter().any(|p| *p == b"." || *p == b"..") {
        return None;
    }
    Some(ps)
}

fn lstat(path: &str) -> Option<Metadata> {
    std::fs::symlink_metadata(path).ok()
}

fn join(a: &[u8], b: &[u8]) -> Vec<u8> {
    if a.is_empty() {
        return b.to_vec();
    }
    let mut out = a.to_vec();
    out.push(b'/');
    out.extend_from_slice(b);
    out
}

/// Whether the file `rel` can be written in the worktree at `top` without losing anything that isn't in the
/// checkpoint taken just before (`in_now`: that has the file): `checkout-index -f` would remove a folder in its way
/// with all that's in it, and overwrite whatever is there. So not where a folder is (one the restore didn't empty: it
/// holds ignored files, say), not inside another repository or through a symlink, and not over a file the checkpoint
/// doesn't have (one ignored since, too big, or unreadable).
fn safe_to_write(top: &str, rel: &[u8], in_now: bool) -> bool {
    let Some(ps) = parts(rel) else { return false };
    if ps.is_empty() {
        return false;
    }
    let mut dir: Vec<u8> = Vec::new();
    for d in &ps[..ps.len() - 1] {
        dir = join(&dir, d);
        let Some(path) = fs_path(top, &dir) else {
            return false;
        };
        let Some(m) = lstat(&path) else {
            // Not there: nothing below it is either.
            return true;
        };
        if !m.is_dir() {
            return false;
        }
        if lstat(&format!("{path}/.git")).is_some() {
            return false;
        }
    }
    let Some(path) = fs_path(top, rel) else {
        return false;
    };
    match lstat(&path) {
        None => true,
        Some(m) if m.is_dir() => false,
        Some(_) => in_now,
    }
}

enum Removal {
    Removed,
    Absent,
    Skipped,
}

/// Remove the file `rel` from the worktree at `top` (not a folder, and nothing through a symlink), then the folders it
/// leaves empty.
fn remove_file(top: &str, rel: &[u8]) -> Result<Removal, CheckpointError> {
    let Some(ps) = parts(rel) else {
        return Err(CheckpointError::failed(format!(
            "{} is not a path in the worktree",
            lossy(rel)
        )));
    };
    if ps.is_empty() {
        return Ok(Removal::Absent);
    }
    let mut dirs: Vec<String> = Vec::new();
    let mut dir: Vec<u8> = Vec::new();
    for d in &ps[..ps.len() - 1] {
        dir = join(&dir, d);
        let Some(path) = fs_path(top, &dir) else {
            return Ok(Removal::Skipped);
        };
        match lstat(&path) {
            Some(m) if m.is_dir() => dirs.push(path),
            _ => return Ok(Removal::Absent),
        }
    }
    let Some(path) = fs_path(top, rel) else {
        return Ok(Removal::Skipped);
    };
    match lstat(&path) {
        None => return Ok(Removal::Absent),
        Some(m) if m.is_dir() => return Ok(Removal::Absent),
        Some(_) => {}
    }
    std::fs::remove_file(&path)
        .map_err(|e| CheckpointError::failed(format!("removing {}: {e}", lossy(rel))))?;
    // The folders it was in, deepest first, up to (not including) the top, while they're empty.
    for d in dirs.iter().rev() {
        let empty = std::fs::read_dir(d).is_ok_and(|mut rd| rd.next().is_none());
        if !empty {
            break;
        }
        if std::fs::remove_dir(d).is_err() {
            break;
        }
    }
    Ok(Removal::Removed)
}

/// Make the worktree at `top`, whose files are `now` (a tree from `snapshot`), have the files of tree `to`: only the
/// files that differ are written or removed, and only where nothing else would go with them (ignored files and the
/// rest are left alone).
pub async fn restore(
    t: &Tools,
    top: &str,
    now: &str,
    to: &str,
) -> Result<Restored, CheckpointError> {
    let raw = t
        .ok0(top, &["diff-tree", "-r", "-z", "--no-renames", now, to])
        .await?;
    let mut hidden = HashSet::new();
    for e in split_nul(&t.ok0(top, &["ls-files", "-v", "-z"]).await?) {
        let tag = e[0];
        if e.len() > 2 && (tag == b'S' || tag.is_ascii_lowercase()) {
            hidden.insert(e[2..].to_vec());
        }
    }
    let mut skipped = Vec::new();
    let mut changed = HashSet::new();
    // (path, whether `now` has it)
    let mut write: Vec<(Vec<u8>, bool)> = Vec::new();
    let mut remove: Vec<Vec<u8>> = Vec::new();
    let fields: Vec<&[u8]> = raw.split(|&b| b == 0).collect();
    let mut i = 0;
    while i < fields.len() {
        let meta = fields[i];
        if meta.is_empty() {
            i += 1;
            continue;
        }
        if i + 1 >= fields.len() {
            break;
        }
        i += 1;
        let path = fields[i].to_vec();
        // `:<old mode> <new mode> <old sha> <new sha> <status>`
        let start = meta.iter().position(|&b| b != b':').unwrap_or(meta.len());
        let mut m = meta[start..].split(|&b| b == b' ');
        let old_mode = m.next().unwrap_or(b"");
        let new_mode = m.next().unwrap_or(b"");
        if old_mode == b"160000" || new_mode == b"160000" || hidden.contains(&path) {
            skipped.push(lossy(&path));
        } else if new_mode == b"000000" {
            remove.push(path);
        } else {
            write.push((path, old_mode != b"000000"));
        }
        i += 1;
    }
    let mut removed = 0;
    for p in remove {
        match remove_file(top, &p)? {
            Removal::Removed => {
                removed += 1;
                changed.insert(p);
            }
            Removal::Skipped => skipped.push(lossy(&p)),
            Removal::Absent => {}
        }
    }
    let mut ok: Vec<Vec<u8>> = Vec::new();
    for (p, in_now) in write {
        if safe_to_write(top, &p, in_now) {
            ok.push(p);
        } else {
            skipped.push(lossy(&p));
        }
    }
    if !ok.is_empty() {
        let scratch = scratch_index(t, top, false).await?;
        let env = scratch.env();
        t.ok(top, &["read-tree", to], &env, None).await?;
        t.ok(
            top,
            &["checkout-index", "-f", "-z", "--stdin"],
            &env,
            Some(nul_list(&ok)),
        )
        .await?;
        drop(scratch);
        changed.extend(ok.iter().cloned());
    }
    Ok(Restored {
        written: ok.len() as i64,
        removed,
        skipped,
        changed,
        hidden,
    })
}

/// Put `paths` back in the index as they are in HEAD.
pub async fn unstaged(
    t: &Tools,
    top: &str,
    paths: &HashSet<Vec<u8>>,
) -> Result<(), CheckpointError> {
    if paths.is_empty() || head(t, top).await.is_none() {
        return Ok(());
    }
    let mut sorted: Vec<&Vec<u8>> = paths.iter().collect();
    sorted.sort();
    t.ok(
        top,
        &[
            "--literal-pathspecs",
            "reset",
            "-q",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ],
        &vec![],
        Some(nul_list(sorted)),
    )
    .await?;
    Ok(())
}

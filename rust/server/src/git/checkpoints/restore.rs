//! Putting a worktree's files back as a checkpoint has them, touching only what differs.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::snapshot::{at, head, lossy, ok, ok_with, scratch_index, split_nul};
use crate::git::run::{Git, Tried};

#[derive(Debug, Default)]
pub struct Restored {
    pub written: usize,
    pub removed: usize,
    pub skipped: Vec<String>,
    pub changed: BTreeSet<Vec<u8>>,
    /// Files git was told not to look at.
    pub hidden: BTreeSet<Vec<u8>>,
}

/// A path's folders and name; none for one that would leave the worktree.
fn parts(rel: &[u8]) -> Option<Vec<&[u8]>> {
    if rel.starts_with(b"/") {
        return None;
    }
    let all: Vec<&[u8]> = rel.split(|b| *b == b'/').filter(|p| !p.is_empty()).collect();
    (!all.is_empty() && !all.iter().any(|p| *p == b"." || *p == b"..")).then_some(all)
}

fn safe_to_write(top: &str, rel: &[u8], in_now: bool) -> bool {
    let Some(all) = parts(rel) else { return false };
    for i in 1..all.len() {
        let dir = at(top, &all[..i].join(&b'/'));
        match fs::symlink_metadata(&dir) {
            Err(_) => return true,
            Ok(m) if !m.is_dir() || fs::symlink_metadata(dir.join(".git")).is_ok() => return false,
            Ok(_) => {}
        }
    }
    fs::symlink_metadata(at(top, rel)).map_or(true, |m| !m.is_dir() && in_now)
}

/// Whether a file was there to remove. Folders it leaves empty go with it.
fn remove(top: &str, rel: &[u8]) -> Tried<bool> {
    let all = parts(rel).ok_or_else(|| format!("{} is not a path in the worktree", lossy(rel)))?;
    let real_dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    let dirs: Vec<_> = (1..all.len()).map(|i| at(top, &all[..i].join(&b'/'))).collect();
    let path = at(top, rel);
    if !dirs.iter().all(|d| real_dir(d)) || fs::symlink_metadata(&path).map_or(true, |m| m.is_dir()) {
        return Ok(false);
    }
    fs::remove_file(&path).map_err(|e| format!("removing {}: {e}", lossy(rel)))?;
    for dir in dirs.iter().rev() {
        if fs::remove_dir(dir).is_err() {
            break;
        }
    }
    Ok(true)
}

pub async fn restore(g: Git<'_>, now: &str, to: &str) -> Tried<Restored> {
    let raw = ok(g, &["diff-tree", "-r", "-z", "--no-renames", now, to]).await?;
    let mut done = Restored::default();
    for entry in split_nul(&ok(g, &["ls-files", "-v", "-z"]).await?) {
        if entry.len() > 2 && (entry[0] == b'S' || entry[0].is_ascii_lowercase()) {
            done.hidden.insert(entry[2..].to_vec());
        }
    }
    let mut write = vec![];
    let mut fields = split_nul(&raw);
    while let (Some(about), Some(path)) = (fields.next(), fields.next()) {
        let about = lossy(about);
        let mut modes = about.trim_start_matches(':').split(' ');
        let (old, new) = (modes.next().unwrap_or_default(), modes.next().unwrap_or_default());
        if old == "160000" || new == "160000" || done.hidden.contains(path) {
            done.skipped.push(lossy(path));
        } else if new == "000000" {
            if remove(g.dir, path)? {
                done.removed += 1;
                done.changed.insert(path.to_vec());
            }
        } else {
            write.push((path, old != "000000"));
        }
    }
    let mut list = vec![];
    for (path, in_now) in write {
        if safe_to_write(g.dir, path, in_now) {
            done.written += 1;
            done.changed.insert(path.to_vec());
            list.extend([path, b"\0"].concat());
        } else {
            done.skipped.push(lossy(path));
        }
    }
    if done.written > 0 {
        let index = scratch_index(g, false).await?;
        ok_with(g, &["read-tree", to], Some(&index), vec![]).await?;
        ok_with(g, &["checkout-index", "-f", "-z", "--stdin"], Some(&index), list).await?;
    }
    Ok(done)
}

/// Takes files out of the index, which then has them as the branch does.
pub async fn unstage(g: Git<'_>, paths: &BTreeSet<Vec<u8>>) -> Tried<()> {
    if paths.is_empty() || head(g).await.is_none() {
        return Ok(());
    }
    let list = paths.iter().flat_map(|p| [p.as_slice(), b"\0"].concat()).collect();
    let args = ["--literal-pathspecs", "reset", "-q", "--pathspec-from-file=-", "--pathspec-file-nul"];
    ok_with(g, &args, None, list).await.map(drop)
}

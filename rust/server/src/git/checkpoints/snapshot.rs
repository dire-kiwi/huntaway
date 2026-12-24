//! Taking a commit of all of a worktree's files, without touching its index, branch or files.

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use crate::git::run::{Git, LOCATION_VARS, MAX_OUTPUT, Tried};
use crate::platform::proc::Proc;
use crate::platform::text::{secs, uuid};
use crate::warn;

const MAX_UNTRACKED_FILE: u64 = 50 * 1024 * 1024;
const MAX_UNTRACKED: usize = 20_000;

/// Git for a checkpoint: of this folder's repository, and without waiting for or taking its locks.
fn command(g: Git<'_>, args: &[&str], index: Option<&Index>) -> Proc {
    let mut p = LOCATION_VARS.iter().fold(g.command(args), |p, name| p.without(name)).env("GIT_OPTIONAL_LOCKS", "0").limit(secs(600));
    if let Some(index) = index {
        p = p.env("GIT_INDEX_FILE", index.0.to_string_lossy());
    }
    p
}
async fn read(p: Proc, args: &[&str]) -> Tried<Vec<u8>> {
    let what = args.iter().find(|a| !a.starts_with('-')).unwrap_or(&"");
    let (code, (out, _), err) = p.bytes(MAX_OUTPUT).await.map_err(|e| format!("git {what} failed: {e}"))?;
    if code == 0 { Ok(out) } else { Err(format!("git {what} failed: {}", err.trim())) }
}
pub async fn ok(g: Git<'_>, args: &[&str]) -> Tried<Vec<u8>> {
    read(command(g, args, None), args).await
}
pub async fn ok_with(g: Git<'_>, args: &[&str], index: Option<&Index>, stdin: Vec<u8>) -> Tried<Vec<u8>> {
    read(command(g, args, index).stdin(stdin), args).await
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_owned()
}
pub fn split_nul(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(|b| *b == 0).filter(|p| !p.is_empty())
}
pub fn lossy(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}
pub fn at(top: &str, rel: &[u8]) -> PathBuf {
    Path::new(top).join(std::ffi::OsStr::from_bytes(rel))
}

/// An index of its own, beside the worktree's: gone with this.
pub struct Index(PathBuf);
impl Drop for Index {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_file(self.0.with_extension("index.lock"));
    }
}
pub async fn scratch_index(g: Git<'_>, copy: bool) -> Tried<Index> {
    let own = PathBuf::from(text(&ok(g, &["rev-parse", "--path-format=absolute", "--git-path", "index"]).await?));
    let index = Index(own.with_file_name(format!("huntaway-checkpoint-{}.index", uuid())));
    if copy && own.exists() {
        let failed = |e: std::io::Error| format!("copying the worktree's index: {e}");
        let made = fs::metadata(&own).and_then(|m| m.modified()).map_err(failed)?;
        fs::copy(&own, &index.0).map_err(failed)?;
        // As old as the worktree's own, to the second, or git would trust a file changed in that second with its size kept.
        let whole = UNIX_EPOCH + Duration::from_secs(made.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs());
        fs::File::options().write(true).open(&index.0).and_then(|f| f.set_modified(whole)).map_err(failed)?;
    }
    Ok(index)
}

pub async fn head(g: Git<'_>) -> Option<String> {
    g.commit("HEAD").await
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snap {
    pub sha: String,
    pub tree: String,
    pub head: Option<String>,
}

const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "Huntaway"),
    ("GIT_AUTHOR_EMAIL", "huntaway@localhost"),
    ("GIT_COMMITTER_NAME", "Huntaway"),
    ("GIT_COMMITTER_EMAIL", "huntaway@localhost"),
];

async fn tree_of(g: Git<'_>) -> Tried<String> {
    let index = scratch_index(g, true).await?;
    let untracked = ok_with(g, &["ls-files", "-z", "--others", "--exclude-standard"], Some(&index), vec![]).await?;
    let n = split_nul(&untracked).count();
    if n > MAX_UNTRACKED {
        return Err(format!("the worktree has {n} untracked files, too many to take a checkpoint of (should some be ignored?)"));
    }
    let mut spec = b".\0".to_vec();
    for path in split_nul(&untracked) {
        if fs::symlink_metadata(at(g.dir, path)).is_ok_and(|m| m.is_file() && m.len() > MAX_UNTRACKED_FILE) {
            spec.extend([b":(exclude,literal)", path, b"\0"].concat());
        }
    }
    let args = ["-c", "core.splitIndex=false", "add", "-A", "--ignore-errors", "--pathspec-from-file=-", "--pathspec-file-nul"];
    let added = command(g, &args, Some(&index)).stdin(spec).run().await.map_err(|e| format!("git add failed: {e}"))?;
    if !added.ok() {
        warn!("checkpoints", "git add for a checkpoint in {}: {}", g.dir, added.stderr.trim());
    }
    Ok(text(&ok_with(g, &["write-tree"], Some(&index), vec![]).await?))
}

/// The worktree's files as a commit; the last checkpoint's when nothing has changed since.
pub async fn take(g: Git<'_>, last: Option<&super::Checkpoint>) -> Tried<Snap> {
    let head = head(g).await;
    let tree = tree_of(g).await?;
    if let Some(last) = last.filter(|l| l.tree == tree && l.head == head) {
        return Ok(Snap { sha: last.sha.clone(), tree, head });
    }
    let mut args = vec!["commit-tree", "--no-gpg-sign", "-m", "Huntaway checkpoint"];
    args.extend(head.as_deref().into_iter().flat_map(|h| ["-p", h]));
    args.push(&tree);
    let p = IDENTITY.iter().fold(command(g, &args, None), |p, (name, value)| p.env(name, *value));
    let sha = text(&read(p, &args).await?);
    Ok(Snap { sha, tree, head })
}

//! Running git for checkpoints (apps/server/src/git/checkpoints/git.ts): never with a git environment the server may
//! have been started with (`GIT_DIR` and the like cleared), never taking an optional lock (`GIT_OPTIONAL_LOCKS=0`),
//! scratch indexes, snapshots of a worktree, and the checkpoint refs.
//!
//! Paths from git are bytes, kept as bytes (the TypeScript's "byte strings"), shown decoded as UTF-8 ([`lossy`]), and
//! given to the file system as UTF-8 text ([`fs_path`]): a path that isn't UTF-8 is not touched on disk (a rewind
//! leaves it as it is, and says so).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use huntaway_store::rows::checkpoint::CheckpointRow;

use super::model::{CheckpointError, MAX_UNTRACKED, MAX_UNTRACKED_FILE, Snap};
use crate::changes::js_trim;
use crate::git::{Env, Git, GitBytes, GitFailed, GitOptions, clear_location};
use crate::paths::lines;

/// How long a checkpoint's git command may take: a snapshot of a large worktree takes what it takes.
const TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// What the checkpoint code runs git with.
#[derive(Clone)]
pub struct Tools {
    pub git: Git,
}

impl Tools {
    /// `git -C dir args` for checkpoints; fails only when git could not run.
    pub async fn run(
        &self,
        dir: &str,
        args: &[&str],
        env: &Env,
        stdin: Option<Vec<u8>>,
    ) -> Result<GitBytes, GitFailed> {
        let mut all = clear_location();
        all.extend(env.iter().cloned());
        self.git
            .bytes(
                dir,
                args,
                GitOptions {
                    env: all,
                    no_locks: true,
                    timeout: Some(TIMEOUT),
                    stdin,
                    ..Default::default()
                },
            )
            .await
    }

    /// As `run`, failing on a non-zero exit with `git <first arg> failed: <stderr>`.
    pub async fn ok(
        &self,
        dir: &str,
        args: &[&str],
        env: &Env,
        stdin: Option<Vec<u8>>,
    ) -> Result<Vec<u8>, CheckpointError> {
        let first = args.first().copied().unwrap_or("");
        let out = self
            .run(dir, args, env, stdin)
            .await
            .map_err(|e| CheckpointError::failed(format!("git {first} failed: {}", e.reason)))?;
        if !out.ok {
            return Err(CheckpointError::failed(format!(
                "git {first} failed: {}",
                js_trim(&out.stderr)
            )));
        }
        Ok(out.stdout)
    }

    /// [`Tools::ok`] with no environment or stdin.
    pub async fn ok0(&self, dir: &str, args: &[&str]) -> Result<Vec<u8>, CheckpointError> {
        self.ok(dir, args, &vec![], None).await
    }

    /// [`Tools::run`] with no environment or stdin.
    pub async fn run0(&self, dir: &str, args: &[&str]) -> Result<GitBytes, GitFailed> {
        self.run(dir, args, &vec![], None).await
    }
}

/// Output as text, trimmed.
pub fn text(bytes: &[u8]) -> String {
    js_trim(&crate::git::text(bytes)).to_owned()
}

/// NUL-separated output's non-empty parts.
pub fn split_nul(bytes: &[u8]) -> Vec<Vec<u8>> {
    bytes
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}

/// A path from git as text.
pub fn lossy(p: &[u8]) -> String {
    crate::git::text(p)
}

/// A path from git under `top`, for the file system; None when it isn't UTF-8.
pub fn fs_path(top: &str, rel: &[u8]) -> Option<String> {
    let rel = std::str::from_utf8(rel).ok()?;
    Some(format!(
        "{top}/{}",
        rel.strip_prefix('\u{feff}').unwrap_or(rel)
    ))
}

/// NUL-terminated paths, as `--stdin -z` and `--pathspec-file-nul` take them.
pub fn nul_list<'a>(paths: impl IntoIterator<Item = &'a Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    for p in paths {
        out.extend_from_slice(p);
        out.push(0);
    }
    out
}

/// The lines of text output.
pub fn output_lines(bytes: &[u8]) -> Vec<String> {
    lines(&crate::git::text(bytes))
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// The folder of a path.
fn dirname(p: &str) -> &str {
    match p.rfind('/') {
        Some(0) | None => "/",
        Some(i) => &p[..i],
    }
}

/// An index of its own in a worktree's git directory, removed when dropped.
pub struct ScratchIndex {
    pub path: String,
}

impl ScratchIndex {
    /// The environment that has git use it (`GIT_INDEX_FILE`).
    pub fn env(&self) -> Env {
        vec![("GIT_INDEX_FILE".into(), Some(self.path.clone()))]
    }
}

impl Drop for ScratchIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(format!("{}.lock", self.path));
    }
}

/// An index of its own in the worktree's git directory (`GIT_INDEX_FILE`), removed after: a copy of the worktree's
/// index (so `git add` only looks again at what changed), or an empty one (`withScratchIndex`).
pub async fn scratch_index(
    t: &Tools,
    top: &str,
    copy: bool,
) -> Result<ScratchIndex, CheckpointError> {
    let index = text(
        &t.ok0(
            top,
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        )
        .await?,
    );
    let scratch = ScratchIndex {
        path: format!(
            "{}/huntaway-checkpoint-{}.index",
            dirname(&index),
            uuid::Uuid::new_v4()
        ),
    };
    if copy && std::path::Path::new(&index).exists() {
        // The copy keeps the index's time (HA-237). Git takes an entry whose file changed in the second the index was
        // written for one that may have changed since, and reads the file; with the copy's own, later time it trusts
        // the entry, so a file rewritten in that second at the same size, as the agent's first edit after the
        // worktree's checkout can be, looks unchanged. Read before copying, so an index written meanwhile gets an
        // earlier time rather than a later one (which only means more files read), and to the second, at or before
        // git's own reading.
        let fs_failed =
            |what: &str, e: std::io::Error| CheckpointError::failed(format!("{what}: {e}"));
        let info =
            std::fs::metadata(&index).map_err(|e| fs_failed("reading the worktree's index", e))?;
        let seconds = info
            .modified()
            .ok()
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        std::fs::copy(&index, &scratch.path)
            .map_err(|e| fs_failed("copying the worktree's index", e))?;
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
        std::fs::File::options()
            .write(true)
            .open(&scratch.path)
            .and_then(|f| f.set_times(std::fs::FileTimes::new().set_accessed(at).set_modified(at)))
            .map_err(|e| fs_failed("copying the worktree's index", e))?;
    }
    Ok(scratch)
}

fn identity() -> Env {
    [
        ("GIT_AUTHOR_NAME", "Huntaway"),
        ("GIT_AUTHOR_EMAIL", "huntaway@localhost"),
        ("GIT_COMMITTER_NAME", "Huntaway"),
        ("GIT_COMMITTER_EMAIL", "huntaway@localhost"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), Some(v.to_owned())))
    .collect()
}

/// The worktree's HEAD commit, None before its first.
pub async fn head(t: &Tools, top: &str) -> Option<String> {
    let o = t
        .run0(top, &["rev-parse", "-q", "--verify", "HEAD^{commit}"])
        .await
        .ok()?;
    let h = text(&o.stdout);
    (o.ok && !h.is_empty()).then_some(h)
}

/// The tree of everything in the worktree at `top` that git doesn't ignore, and its HEAD, as a commit (`last`'s, when
/// nothing has changed since it).
pub async fn snapshot(
    t: &Tools,
    top: &str,
    last: Option<&CheckpointRow>,
) -> Result<Snap, CheckpointError> {
    // Before the files, so a commit made meanwhile shows up in the files rather than only in HEAD.
    let h = head(t, top).await;
    let tree = {
        let scratch = scratch_index(t, top, true).await?;
        let env = scratch.env();
        let untracked = split_nul(
            &t.ok(
                top,
                &["ls-files", "-z", "--others", "--exclude-standard"],
                &env,
                None,
            )
            .await?,
        );
        if untracked.len() > MAX_UNTRACKED {
            return Err(CheckpointError::failed(format!(
                "the worktree has {} untracked files, too many to take a checkpoint of (should some be ignored?)",
                untracked.len()
            )));
        }
        let mut spec = b".\0".to_vec();
        for p in &untracked {
            let big = fs_path(top, p)
                .and_then(|path| std::fs::symlink_metadata(path).ok())
                .is_some_and(|m| m.is_file() && m.len() > MAX_UNTRACKED_FILE);
            if big {
                spec.extend_from_slice(b":(exclude,literal)");
                spec.extend_from_slice(p);
                spec.push(0);
            }
        }
        // A file that can't be read is left out, rather than the whole checkpoint.
        let added = t
            .run(
                top,
                &[
                    "-c",
                    "core.splitIndex=false",
                    "add",
                    "-A",
                    "--ignore-errors",
                    "--pathspec-from-file=-",
                    "--pathspec-file-nul",
                ],
                &env,
                Some(spec),
            )
            .await
            .map_err(|e| CheckpointError::failed(format!("git add failed: {}", e.reason)))?;
        if !added.ok {
            tracing::warn!(
                module = "git",
                "git add for a checkpoint in {top}: {}",
                js_trim(&added.stderr)
            );
        }
        text(&t.ok(top, &["write-tree"], &env, None).await?)
    };
    if let Some(last) = last
        && last.tree == tree
        && last.head == h
    {
        return Ok(Snap {
            sha: last.sha.clone(),
            tree,
            head: h,
        });
    }
    let mut args = vec!["commit-tree", "--no-gpg-sign", "-m", "Huntaway checkpoint"];
    if let Some(h) = &h {
        args.extend(["-p", h]);
    }
    args.push(&tree);
    let sha = text(&t.ok(top, &args, &identity(), None).await?);
    Ok(Snap { sha, tree, head: h })
}

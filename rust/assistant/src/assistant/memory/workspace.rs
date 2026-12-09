//! The assistant's workspace on disk (apps/server/src/assistant/memory/workspace.ts): its files, and their history, a
//! git repository beside it (`<workspace>.git`) that only the board writes. Nothing here follows a symlink: a path
//! through one could lead out of the workspace, or to another assistant's. The functions run with the workspace's
//! lock held where they say (`Memory` holds it).

use std::collections::HashMap;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use huntaway_board::Fail;
use huntaway_platform::proc::{Proc, RunOptions};
use huntaway_prompts::texts::memory::{LOG_DIR, Note};
use huntaway_protocol::contracts::{MemoryFileInfo, MemoryFileKind};
use huntaway_protocol::errors::RpcError;

use super::notes::{MAX_NOTES, may_be_note, parse_note};
use super::text::{
    BRIEF_FILE, BRIEF_ITEMS_FILE, MAX_COMMITTED, MAX_DEPTH, MAX_FILE, MAX_LISTED, MAX_WALKED,
    SEEDS, Who, changed_message, char_count, compare_files, gitlinks, kind_of, loaded, path_names,
};

/// git's result: whether it succeeded, and what it wrote.
pub struct GitOut {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// The workspace's git folder: `<workspace>.git` next to it, outside it, so nothing the assistant writes in its
/// workspace is git's config, hooks or filters.
pub fn git_dir(dir: &str) -> String {
    format!("{}.git", dir.trim_end_matches('/'))
}

fn parent_of(path: &str) -> &str {
    &path[..path.rfind('/').unwrap_or(0).max(1)]
}

/// git's environment variables that would point it at another repository, index, config or diff program: unset.
const UNSET: [&str; 8] = [
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_EXTERNAL_DIFF",
];

/// None of the user's config (hooks, filters, fsmonitor, signing), and a commit's own maintenance not left running.
const FIXED: [&str; 12] = [
    "-c",
    "commit.gpgsign=false",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.quotepath=false",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "maintenance.autoDetach=false",
    "-c",
    "gc.autoDetach=false",
];

pub fn unavailable(what: &str, reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::Unavailable {
        what: what.to_owned(),
        reason: reason.into(),
    })
}

fn invalid(field: &str, reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::invalid(field, reason))
}

fn failed(what: &str, e: &std::io::Error) -> Fail {
    unavailable("assistant memory", format!("{what}: {e}"))
}

/// What's at `path`, not following a symlink there; None if nothing is.
pub fn lstat(path: &str) -> Option<Metadata> {
    std::fs::symlink_metadata(path).ok()
}

pub fn is_real_dir(path: &str) -> bool {
    lstat(path).is_some_and(|m| m.file_type().is_dir())
}

/// Make `dir` if it isn't there (but not its parents), and check it's a folder rather than a symlink to one.
pub fn real_dir(dir: &str) -> Result<(), Fail> {
    if let Err(e) = std::fs::create_dir(dir)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(failed(&format!("making {dir}"), &e));
    }
    if is_real_dir(dir) {
        return Ok(());
    }
    Err(unavailable(
        "assistant workspace",
        format!(
            "{dir} isn't a folder of its own (it's a symlink or a file), so the assistant's memory isn't used"
        ),
    ))
}

/// The files a new workspace starts with, made again if they went missing. A file (or a dangling symlink) that's
/// there is left.
pub fn seed(dir: &str) -> std::io::Result<()> {
    // Not `mkdir -p`, which would follow a symlink in its place (as is, it's left, and refused when used).
    match std::fs::create_dir(format!("{dir}/{LOG_DIR}")) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    for (name, text) in SEEDS {
        let path = format!("{dir}/{name}");
        if lstat(&path).is_some() {
            continue;
        }
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => f.write_all(text.as_bytes())?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Whether the workspace has a repository of its own: a real folder at `git_dir`, not a symlink to another's.
pub fn is_repo(dir: &str) -> bool {
    is_real_dir(&git_dir(dir))
}

/// The regular file at `path` (not a symlink, nor a FIFO), if there is one.
pub fn read_plain(path: &str) -> Option<Vec<u8>> {
    let meta = lstat(path)?;
    if !meta.file_type().is_file() {
        return None;
    }
    let mut f: File = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !f.metadata().ok()?.file_type().is_file() {
        return None;
    }
    let mut out = vec![];
    f.read_to_end(&mut out).ok()?;
    Some(out)
}

/// The file `rel` names in the workspace `dir`: a relative path of plain names, not in `.git`, with no symlink on the
/// way (any of which could lead out of the workspace). It may not exist yet.
pub fn resolve(dir: &str, rel: &str) -> Result<String, Fail> {
    let names = path_names(rel).map_err(|r| invalid("path", r))?;
    let mut out = dir.to_owned();
    for name in names {
        out = format!("{out}/{name}");
        if lstat(&out).is_some_and(|m| m.file_type().is_symlink()) {
            return Err(invalid(
                "path",
                format!("\"{rel}\" goes through a symlink, which may lead out of the workspace"),
            ));
        }
    }
    Ok(out)
}

/// A file's text for a run: None if it's missing (or isn't a regular file there).
pub fn read_for_prompt(dir: &str, rel: &str) -> Option<String> {
    let path = resolve(dir, rel).ok()?;
    read_plain(&path).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The notes by topic in the workspace's `memory/` folder (HE-36), by name: each with its text after the
/// frontmatter. Not what's through a symlink, a file over `MAX_FILE`, nor more than `MAX_NOTES` of them.
pub fn read_notes(dir: &str) -> Vec<(Note, String)> {
    let folder = format!("{dir}/{LOG_DIR}");
    let mut out = vec![];
    if !is_real_dir(&folder) {
        return out;
    }
    let mut names: Vec<String> = std::fs::read_dir(&folder)
        .map(|r| {
            r.filter_map(|e| e.ok().and_then(|e| e.file_name().into_string().ok()))
                .filter(|n| may_be_note(n))
                .collect()
        })
        .unwrap_or_default();
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    for name in names.iter().take(MAX_LISTED) {
        if out.len() >= MAX_NOTES {
            break;
        }
        let Some(meta) = lstat(&format!("{folder}/{name}")) else {
            continue;
        };
        if !meta.file_type().is_file() || meta.len() > MAX_FILE {
            continue;
        }
        let rel = format!("{LOG_DIR}/{name}");
        if let Some(text) = read_for_prompt(dir, &rel)
            && let Some(parsed) = parse_note(&rel, &text)
        {
            out.push(parsed);
        }
    }
    out
}

/// A file's text, for the API: not one that's missing, isn't a file, is too big or isn't text.
pub fn read_text(path: &str, rel: &str) -> Result<String, Fail> {
    let Some(meta) = lstat(path) else {
        return Err(Fail::Error(RpcError::not_found("file", rel)));
    };
    if !meta.file_type().is_file() {
        return Err(invalid("path", format!("{rel} isn't a file")));
    }
    if meta.len() > MAX_FILE {
        return Err(invalid("path", format!("{rel} is too big to open here")));
    }
    let Some(bytes) = read_plain(path) else {
        return Err(unavailable(
            "assistant memory",
            format!("reading {rel}: it isn't a regular file"),
        ));
    };
    String::from_utf8(bytes).map_err(|_| invalid("path", format!("{rel} isn't a text file")))
}

/// Write file `rel` (at `path`, as `resolve` checked it) in the workspace, making its folders if need be.
pub fn write_file(dir: &str, path: &str, rel: &str, content: &str) -> Result<(), Fail> {
    std::fs::create_dir_all(parent_of(path))
        .map_err(|e| failed(&format!("making the folder for {rel}"), &e))?;
    // Made just now, so the way is checked again.
    resolve(dir, rel)?;
    // Not through a symlink put there since the path was checked.
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| invalid("path", format!("writing {rel}: {e}")))?;
    f.write_all(content.as_bytes())
        .map_err(|e| invalid("path", format!("writing {rel}: {e}")))
}

/// The workspace's git, run as `who` with the board's own environment.
#[derive(Clone, Default)]
pub struct Git {
    proc: Proc,
    /// Per repository (by its real path): held by each git process while it runs, in a task of its own.
    gates: Arc<std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
}

impl Git {
    /// git in the workspace, as `who`. The workspace's own repository and files, never others: GIT_DIR (`git_dir`,
    /// which only the board writes) and GIT_WORK_TREE are the workspace's, and GIT_CEILING_DIRECTORIES stops any search
    /// at its folder. Paths are taken literally, not as patterns.
    pub async fn run(
        &self,
        dir: &str,
        who: Who,
        args: &[&str],
        stdin: Option<String>,
    ) -> Result<GitOut, Fail> {
        let (name, email) = who.name_email();
        let mut env: Vec<(String, Option<String>)> =
            UNSET.iter().map(|k| (k.to_string(), None)).collect();
        for (k, v) in [
            ("GIT_TERMINAL_PROMPT", "0"),
            // A read (log, show, a diff against the files) never takes the index's lock for its optional refresh:
            // only the workspace's writes do, under `Memory`'s lock, so a read beside a write can't make the write's
            // `git add` fail on `index.lock` (seen in CI: a Memory tab's read while a save committed).
            ("GIT_OPTIONAL_LOCKS", "0"),
            ("GIT_LITERAL_PATHSPECS", "1"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_DIR", &git_dir(dir)),
            ("GIT_WORK_TREE", dir),
            ("GIT_CEILING_DIRECTORIES", parent_of(dir)),
            ("GIT_AUTHOR_NAME", name),
            ("GIT_AUTHOR_EMAIL", email),
            ("GIT_COMMITTER_NAME", name),
            ("GIT_COMMITTER_EMAIL", email),
        ] {
            env.push((k.to_owned(), Some(v.to_owned())));
        }
        let mut all: Vec<String> = vec!["-C".to_owned(), dir.to_owned()];
        all.extend(FIXED.iter().map(|a| a.to_string()));
        all.extend(args.iter().map(|a| a.to_string()));
        // git runs to its end in a task of its own, holding the repository's gate: a request that goes away (the
        // client's interrupt, its socket closing) drops the caller, and git killed mid-write would leave index.lock
        // behind for every later write to fail on. The next git there waits for it instead.
        let (proc, gate) = (self.proc.clone(), self.gate(dir));
        let out = tokio::spawn(async move {
            let _gate = gate.lock_owned().await;
            let all: Vec<&str> = all.iter().map(String::as_str).collect();
            proc.run(
                "git",
                &all,
                RunOptions {
                    env,
                    timeout: Some(Duration::from_secs(120)),
                    stdin,
                    ..RunOptions::default()
                },
            )
            .await
        })
        .await
        .map_err(|e| unavailable("git", format!("running git: {e}")))?
        .map_err(|e| unavailable("git", format!("running git: {}", e.reason)))?;
        Ok(GitOut {
            ok: out.code == 0,
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }

    /// The gate of the repository of workspace `dir`.
    fn gate(&self, dir: &str) -> Arc<tokio::sync::Mutex<()>> {
        let real = std::fs::canonicalize(dir)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| dir.to_owned());
        self.gates
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(real)
            .or_default()
            .clone()
    }

    pub async fn ok(
        &self,
        dir: &str,
        who: Who,
        args: &[&str],
        stdin: Option<String>,
    ) -> Result<String, Fail> {
        let o = self.run(dir, who, args, stdin).await?;
        if !o.ok {
            return Err(unavailable(
                "git",
                format!(
                    "git {} failed: {}",
                    args.first().copied().unwrap_or(""),
                    o.stderr.trim()
                ),
            ));
        }
        Ok(o.stdout)
    }

    /// Take the gitlinks (repositories in the workspace) out of the index: git would run `status` in them, with their
    /// own config.
    async fn drop_gitlinks(&self, dir: &str, who: Who) -> Result<(), Fail> {
        let links = gitlinks(&self.ok(dir, who, &["ls-files", "-s", "-z"], None).await?);
        if links.is_empty() {
            return Ok(());
        }
        let stdin: String = links.iter().map(|p| format!("{p}\0")).collect();
        self.ok(
            dir,
            who,
            &["update-index", "--force-remove", "-z", "--stdin"],
            Some(stdin),
        )
        .await?;
        Ok(())
    }

    /// `git add -A` without the brief's files, files over MAX_COMMITTED, names that aren't UTF-8, and repositories in
    /// the workspace.
    async fn stage(&self, dir: &str, who: Who) -> Result<(), Fail> {
        self.drop_gitlinks(dir, who).await?;
        let listed = self
            .ok(
                dir,
                who,
                &[
                    "ls-files",
                    "-z",
                    "--others",
                    "--modified",
                    "--deleted",
                    "--exclude-standard",
                ],
                None,
            )
            .await?;
        // Not a repository in the workspace (`--others` gives it as `clone/`), which `add` would make a gitlink.
        let mut all: Vec<&str> = listed
            .split('\0')
            .filter(|p| !p.is_empty() && !p.ends_with('/'))
            .collect();
        all.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        all.dedup();
        let mut paths = vec![];
        let mut left = vec![];
        for p in all {
            // The morning brief and its items are written over each day and kept as the assistant's documents.
            if p == BRIEF_FILE || p == BRIEF_ITEMS_FILE {
                continue;
            }
            // A name that isn't UTF-8 (which reads back with U+FFFD in it) would fail the whole `add`.
            if p.contains('\u{fffd}') || too_big(dir, p) {
                left.push(p);
            } else {
                paths.push(p);
            }
        }
        if !left.is_empty() {
            tracing::info!(
                module = "assistant",
                "{dir}: not committing files over {MAX_COMMITTED} bytes, or not named in UTF-8: {}",
                left.join(", ")
            );
        }
        // Not `add -A` with no paths, which is all of them.
        if paths.is_empty() {
            return Ok(());
        }
        let stdin: String = paths.iter().map(|p| format!("{p}\0")).collect();
        self.ok(
            dir,
            who,
            &["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"],
            Some(stdin),
        )
        .await?;
        // One made a repository since it was listed.
        self.drop_gitlinks(dir, who).await
    }

    /// Commit everything that changed, if anything did, with the workspace's lock held: the commit's id.
    pub async fn commit_all_locked(
        &self,
        dir: &str,
        who: Who,
        message: Option<&str>,
    ) -> Result<Option<String>, Fail> {
        self.stage(dir, who).await?;
        let changed: Vec<String> = self
            .ok(dir, who, &["diff", "--cached", "--name-only"], None)
            .await?
            .split('\n')
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect();
        if changed.is_empty() {
            return Ok(None);
        }
        let m = message.map_or_else(|| changed_message(&changed), str::to_owned);
        self.ok(dir, who, &["commit", "-q", "--no-verify", "-m", &m], None)
            .await?;
        Ok(Some(
            self.ok(dir, who, &["rev-parse", "HEAD"], None)
                .await?
                .trim()
                .to_owned(),
        ))
    }

    /// Commit one file as it is now (other changes stay, for the next commit), with the workspace's lock held. Not one
    /// that `.gitignore` leaves out, nor one in a repository in the workspace.
    pub async fn commit_file_locked(
        &self,
        dir: &str,
        who: Who,
        rel: &str,
        message: &str,
    ) -> Result<Option<String>, Fail> {
        if !is_repo(dir) || in_nested_repo(dir, rel) {
            return Ok(None);
        }
        self.drop_gitlinks(dir, who).await?;
        let tracked = self
            .run(dir, who, &["ls-files", "--error-unmatch", "--", rel], None)
            .await?
            .ok;
        if !tracked {
            if too_big(dir, rel) {
                return Ok(None);
            }
            // (Not `check-ignore`, which doesn't take paths literally.)
            let ignored = !self
                .ok(
                    dir,
                    who,
                    &[
                        "ls-files",
                        "--others",
                        "--ignored",
                        "--exclude-standard",
                        "--",
                        rel,
                    ],
                    None,
                )
                .await?
                .trim()
                .is_empty();
            if ignored {
                return Ok(None);
            }
        }
        self.ok(dir, who, &["add", "-A", "--", rel], None).await?;
        if self
            .run(dir, who, &["diff", "--cached", "--quiet", "--", rel], None)
            .await?
            .ok
        {
            return Ok(None);
        }
        self.ok(
            dir,
            who,
            &["commit", "-q", "--no-verify", "-m", message, "--", rel],
            None,
        )
        .await?;
        Ok(Some(
            self.ok(dir, who, &["rev-parse", "HEAD"], None)
                .await?
                .trim()
                .to_owned(),
        ))
    }

    /// Whether the file `rel` is in the last commit as it is now.
    pub async fn in_history(&self, dir: &str, rel: &str) -> Result<bool, Fail> {
        Ok(self
            .run(
                dir,
                Who::User,
                &["ls-files", "--error-unmatch", "--", rel],
                None,
            )
            .await?
            .ok
            && self
                .run(
                    dir,
                    Who::User,
                    &[
                        "diff",
                        "--quiet",
                        "--no-ext-diff",
                        "--no-textconv",
                        "HEAD",
                        "--",
                        rel,
                    ],
                    None,
                )
                .await?
                .ok)
    }
}

fn too_big(dir: &str, rel: &str) -> bool {
    lstat(&format!("{dir}/{rel}"))
        .is_some_and(|m| m.file_type().is_file() && m.len() > MAX_COMMITTED)
}

/// Whether `rel` is in a repository in the workspace (a folder on the way has a `.git`), whose files the history
/// leaves out.
fn in_nested_repo(dir: &str, rel: &str) -> bool {
    let parts: Vec<&str> = rel
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    let mut p = dir.to_owned();
    for c in parts.iter().take(parts.len().saturating_sub(1)) {
        p = format!("{p}/{c}");
        if lstat(&format!("{p}/.git")).is_some() {
            return true;
        }
    }
    false
}

/// An mtime as JavaScript's `toISOString` writes it.
fn iso(meta: &Metadata) -> Option<String> {
    let ms = meta.mtime() * 1000 + meta.mtime_nsec() / 1_000_000;
    let t = jiff::Timestamp::from_millisecond(ms).ok()?;
    Some(t.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
}

/// The workspace's files (not .git, nor what's behind symlinks), as the Memory tab lists them. Only the files a run is
/// told on `today` are read, for their length in characters; the rest have their size in bytes.
pub fn list(dir: &str, today: &str) -> Vec<MemoryFileInfo> {
    let told = loaded(today);
    let mut found: Vec<(String, Metadata)> = vec![];
    let mut walked = 0;
    let mut stack: Vec<(String, String, usize)> = vec![(dir.to_owned(), String::new(), 0)];
    while let Some((d, prefix, depth)) = stack.pop() {
        let names: Vec<String> = std::fs::read_dir(&d)
            .map(|r| {
                r.filter_map(|e| e.ok().and_then(|e| e.file_name().into_string().ok()))
                    .collect()
            })
            .unwrap_or_default();
        for name in names {
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            walked += 1;
            if walked > MAX_WALKED
                && !matches!(kind_of(&rel), MemoryFileKind::User | MemoryFileKind::Memory)
            {
                continue;
            }
            // The morning brief is the assistant's document (its Brief tab), not memory.
            if prefix.is_empty() && (name == BRIEF_FILE || name == BRIEF_ITEMS_FILE) {
                continue;
            }
            let path = format!("{d}/{name}");
            let Some(meta) = lstat(&path) else { continue };
            if meta.file_type().is_dir() {
                if name != ".git" && depth < MAX_DEPTH {
                    stack.push((path, rel, depth + 1));
                }
            } else if meta.file_type().is_file() {
                found.push((rel, meta));
            }
        }
    }
    // Sorted before the cap, so it's the latest logs and USER.md and MEMORY.md that are listed.
    found.sort_by(|(a, _), (b, _)| compare_files(a, b));
    found
        .into_iter()
        .take(MAX_LISTED)
        .map(|(rel, meta)| {
            let mut chars = None;
            if told.contains(&rel) && meta.len() <= MAX_FILE {
                chars = read_plain(&format!("{dir}/{rel}"))
                    .and_then(|b| String::from_utf8(b).ok())
                    .map(|t| char_count(&t) as f64);
            }
            MemoryFileInfo {
                kind: kind_of(&rel),
                size: meta.len() as f64,
                chars,
                modified: iso(&meta),
                path: rel,
            }
        })
        .collect()
}

/// Whether a path exists, as `lstat` sees it.
pub fn exists(path: &str) -> bool {
    Path::new(path).symlink_metadata().is_ok()
}

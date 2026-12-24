//! An assistant's workspace: a folder of files that its agent can put anything in, so nothing here follows a symlink or
//! runs git configuration from it. The history of its files is in a repository beside the folder, not in it.

use std::fs::{File, Metadata, OpenOptions};
use std::io::{ErrorKind, Read, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use super::notes::{self, may_be_note};
use super::text::*;
use crate::contract::types::MemoryFileInfo;
use crate::error::{Error, Res, invalid, not_found, unavailable};
use crate::platform::proc::{Out, proc};
use crate::platform::text::secs;
use crate::platform::time;
use crate::prompts::memory::{LOG_DIR, Note};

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
const FIXED: [&str; 6] =
    ["commit.gpgsign=false", "core.hooksPath=/dev/null", "core.quotepath=false", "core.fsmonitor=false", "maintenance.autoDetach=false", "gc.autoDetach=false"];

pub fn lstat(path: &str) -> Option<Metadata> {
    std::fs::symlink_metadata(path).ok()
}
fn is_real_dir(path: &str) -> bool {
    lstat(path).is_some_and(|m| m.is_dir())
}
fn memory_failed(what: &str, e: &std::io::Error) -> Error {
    unavailable("assistant memory", format!("{what}: {e}"))
}
/// Makes a folder unless it is there; what is there in its place is refused.
pub fn real_dir(dir: &str) -> Res<()> {
    match std::fs::create_dir(dir) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(memory_failed(&format!("making {dir}"), &e)),
        _ => {}
    }
    if is_real_dir(dir) {
        return Ok(());
    }
    Err(unavailable("assistant workspace", format!("{dir} isn't a folder of its own (it's a symlink or a file), so the assistant's memory isn't used")))
}

/// A file's bytes, unless it is something other than a file.
fn read_plain(path: &str) -> Option<Vec<u8>> {
    lstat(path).filter(Metadata::is_file)?;
    let mut file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    file.metadata().ok().filter(Metadata::is_file)?;
    let mut bytes = vec![];
    file.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}
/// A file's text, or why it can't be opened.
pub fn read_text(path: &str, rel: &str) -> Res<String> {
    let meta = lstat(path).ok_or_else(|| not_found("file", rel))?;
    if !meta.is_file() {
        return Err(invalid("path", format!("{rel} isn't a file")));
    }
    if meta.len() > MAX_FILE {
        return Err(invalid("path", format!("{rel} is too big to open here")));
    }
    let bytes = read_plain(path).ok_or_else(|| unavailable("assistant memory", format!("reading {rel}: it isn't a regular file")))?;
    String::from_utf8(bytes).map_err(|_| invalid("path", format!("{rel} isn't a text file")))
}

/// The files that the pathspecs or commands read, each ended by a NUL.
fn each_ended<S: AsRef<str>>(paths: &[S]) -> String {
    paths.iter().flat_map(|p| [p.as_ref(), "\0"]).collect()
}
fn lines(said: &str) -> Vec<&str> {
    said.lines().filter(|l| !l.is_empty()).collect()
}

#[derive(Clone, Copy, Debug)]
pub struct Workspace<'a>(pub &'a str);

impl Workspace<'_> {
    pub fn git_dir(self) -> String {
        format!("{}.git", self.0.trim_end_matches('/'))
    }
    pub fn is_repo(self) -> bool {
        is_real_dir(&self.git_dir())
    }
    fn at(self, rel: &str) -> String {
        format!("{}/{rel}", self.0)
    }
    fn is_too_big(self, rel: &str) -> bool {
        lstat(&self.at(rel)).is_some_and(|m| m.is_file() && m.len() > MAX_COMMITTED)
    }

    pub async fn git(self, who: Who, args: &[&str], stdin: Option<String>) -> Res<Out> {
        let (name, email) = who.name_email();
        let above = Path::new(self.0).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let mut git = proc("git").args(["-C", self.0]).args(FIXED.iter().flat_map(|c| ["-c", *c])).args(args.iter().copied()).limit(secs(120));
        for name in UNSET {
            git = git.without(name);
        }
        for (var, value) in [
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_LITERAL_PATHSPECS", "1"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_DIR", &self.git_dir()),
            ("GIT_WORK_TREE", self.0),
            ("GIT_CEILING_DIRECTORIES", &above),
            ("GIT_AUTHOR_NAME", name),
            ("GIT_AUTHOR_EMAIL", email),
            ("GIT_COMMITTER_NAME", name),
            ("GIT_COMMITTER_EMAIL", email),
        ] {
            git = git.env(var, value);
        }
        if let Some(text) = stdin {
            git = git.stdin(text);
        }
        git.run().await.map_err(|why| unavailable("git", format!("running git: {why}")))
    }
    pub async fn git_ok(self, who: Who, args: &[&str], stdin: Option<String>) -> Res<String> {
        let out = self.git(who, args, stdin).await?;
        if out.ok() { Ok(out.stdout) } else { Err(unavailable("git", format!("git {} failed: {}", args.first().unwrap_or(&""), out.stderr.trim()))) }
    }

    /// Makes the files it starts with, apart from what is there.
    pub fn seed(self) -> Res<()> {
        let fails = |e: std::io::Error| memory_failed(&format!("making the memory files in {}", self.0), &e);
        let unless_there = |done: std::io::Result<()>| done.or_else(|e| if e.kind() == ErrorKind::AlreadyExists { Ok(()) } else { Err(e) });
        unless_there(std::fs::create_dir(self.at(LOG_DIR))).map_err(fails)?;
        for (name, text) in SEEDS {
            let path = self.at(name);
            if lstat(&path).is_none() {
                unless_there(File::create_new(&path).and_then(|mut f| f.write_all(text.as_bytes()))).map_err(fails)?;
            }
        }
        Ok(())
    }

    /// Where a path in the workspace is, unless it may lead out of it.
    pub fn resolve(self, rel: &str) -> Res<String> {
        let mut out = self.0.to_owned();
        for name in path_names(rel).map_err(|why| invalid("path", why))? {
            out = format!("{out}/{name}");
            if lstat(&out).is_some_and(|m| m.is_symlink()) {
                return Err(invalid("path", format!("\"{rel}\" goes through a symlink, which may lead out of the workspace")));
            }
        }
        Ok(out)
    }
    pub fn read_for_prompt(self, rel: &str) -> Option<String> {
        read_plain(&self.resolve(rel).ok()?).map(|b| String::from_utf8_lossy(&b).into_owned())
    }
    /// The notes by topic, each with what it says after its frontmatter.
    pub fn read_notes(self) -> Vec<(Note, String)> {
        let folder = self.at(LOG_DIR);
        let Some(there) = std::fs::read_dir(&folder).ok().filter(|_| is_real_dir(&folder)) else { return vec![] };
        let mut names: Vec<String> = there.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| may_be_note(n)).collect();
        names.sort_unstable();
        let read = |name: &String| {
            lstat(&format!("{folder}/{name}")).filter(|m| m.is_file() && m.len() <= MAX_FILE)?;
            let rel = format!("{LOG_DIR}/{name}");
            notes::parse(&rel, &self.read_for_prompt(&rel)?)
        };
        names.iter().take(MAX_LISTED).filter_map(read).take(notes::MAX_NOTES).collect()
    }
    pub fn write_file(self, path: &str, rel: &str, content: &str) -> Res<()> {
        if let Some(folder) = Path::new(path).parent() {
            std::fs::create_dir_all(folder).map_err(|e| memory_failed(&format!("making the folder for {rel}"), &e))?;
        }
        self.resolve(rel)?;
        let mut open = OpenOptions::new();
        open.write(true).create(true).truncate(true).mode(0o644).custom_flags(libc::O_NOFOLLOW);
        open.open(path).and_then(|mut f| f.write_all(content.as_bytes())).map_err(|e| invalid("path", format!("writing {rel}: {e}")))
    }

    /// Takes repositories in the workspace out of the index: git would run the configuration of theirs.
    async fn drop_gitlinks(self, who: Who) -> Res<()> {
        let listed = self.git_ok(who, &["ls-files", "-s", "-z"], None).await?;
        let links = gitlinks(&listed);
        if !links.is_empty() {
            self.git_ok(who, &["update-index", "--force-remove", "-z", "--stdin"], Some(each_ended(&links))).await?;
        }
        Ok(())
    }
    async fn stage(self, who: Who) -> Res<()> {
        self.drop_gitlinks(who).await?;
        let listed = self.git_ok(who, &["ls-files", "-z", "--others", "--modified", "--deleted", "--exclude-standard"], None).await?;
        let mut paths: Vec<&str> = listed.split('\0').filter(|p| !p.is_empty() && !p.ends_with('/') && !is_brief(p)).collect();
        paths.sort_unstable();
        paths.dedup();
        let (left, paths): (Vec<&str>, Vec<&str>) = paths.into_iter().partition(|p| p.contains('\u{fffd}') || self.is_too_big(p));
        if !left.is_empty() {
            crate::info!("assistant", "{}: not committing files over {MAX_COMMITTED} bytes, or not named in UTF-8: {}", self.0, left.join(", "));
        }
        if paths.is_empty() {
            return Ok(());
        }
        self.git_ok(who, &["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], Some(each_ended(&paths))).await?;
        self.drop_gitlinks(who).await
    }
    async fn head(self, who: Who) -> Res<String> {
        Ok(self.git_ok(who, &["rev-parse", "HEAD"], None).await?.trim().to_owned())
    }
    /// Commits what changed, all of it; none when nothing did. Under the workspace's lock, as the next.
    pub async fn commit_all(self, who: Who, message: Option<&str>) -> Res<Option<String>> {
        self.stage(who).await?;
        let staged = self.git_ok(who, &["diff", "--cached", "--name-only"], None).await?;
        let changed = lines(&staged);
        if changed.is_empty() {
            return Ok(None);
        }
        let message = message.map_or_else(|| changed_message(&changed), str::to_owned);
        self.git_ok(who, &["commit", "-q", "--no-verify", "-m", &message], None).await?;
        self.head(who).await.map(Some)
    }
    fn is_in_nested_repo(self, rel: &str) -> bool {
        let names: Vec<&str> = rel.split('/').filter(|n| !n.is_empty() && *n != ".").collect();
        let mut folder = self.0.to_owned();
        names.split_last().is_some_and(|(_, folders)| {
            folders.iter().any(|name| {
                folder = format!("{folder}/{name}");
                lstat(&format!("{folder}/.git")).is_some()
            })
        })
    }
    pub async fn commit_file(self, who: Who, rel: &str, message: &str) -> Res<Option<String>> {
        if !self.is_repo() || self.is_in_nested_repo(rel) {
            return Ok(None);
        }
        self.drop_gitlinks(who).await?;
        if !self.git(who, &["ls-files", "--error-unmatch", "--", rel], None).await?.ok() {
            let is_ignored = async || self.git_ok(who, &["ls-files", "--others", "--ignored", "--exclude-standard", "--", rel], None).await;
            if self.is_too_big(rel) || !is_ignored().await?.trim().is_empty() {
                return Ok(None);
            }
        }
        self.git_ok(who, &["add", "-A", "--", rel], None).await?;
        if self.git(who, &["diff", "--cached", "--quiet", "--", rel], None).await?.ok() {
            return Ok(None);
        }
        self.git_ok(who, &["commit", "-q", "--no-verify", "-m", message, "--", rel], None).await?;
        self.head(who).await.map(Some)
    }
    /// Whether what a file says now can be had back from the history.
    pub async fn is_in_history(self, rel: &str) -> Res<bool> {
        let is_tracked = self.git(Who::User, &["ls-files", "--error-unmatch", "--", rel], None).await?.ok();
        Ok(is_tracked && self.git(Who::User, &["diff", "--quiet", "--no-ext-diff", "--no-textconv", "HEAD", "--", rel], None).await?.ok())
    }

    /// The files for the Memory tab, the ones that are told first.
    pub fn list(self, today: &str) -> Vec<MemoryFileInfo> {
        let mut found: Vec<(String, Metadata)> = vec![];
        let mut walked = 0;
        let mut stack = vec![(self.0.to_owned(), String::new(), 0)];
        while let Some((dir, prefix, depth)) = stack.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let rel = format!("{prefix}{name}");
                walked += 1;
                if (walked > MAX_WALKED && !SEEDS[..2].iter().any(|(s, _)| *s == rel)) || is_brief(&rel) {
                    continue;
                }
                let Some(meta) = lstat(&format!("{dir}/{name}")) else { continue };
                if meta.is_dir() {
                    if name != ".git" && depth < MAX_DEPTH {
                        stack.push((format!("{dir}/{name}"), format!("{rel}/"), depth + 1));
                    }
                } else if meta.is_file() {
                    found.push((rel, meta));
                }
            }
        }
        found.sort_by(|(a, _), (b, _)| compare_files(a, b));
        found.truncate(MAX_LISTED);
        let told = loaded(today);
        #[allow(clippy::cast_precision_loss)]
        let info = |(rel, meta): (String, Metadata)| {
            let is_told = told.contains(&rel) && meta.len() <= MAX_FILE;
            let text = is_told.then(|| read_plain(&self.at(&rel))).flatten().and_then(|b| String::from_utf8(b).ok());
            let modified = meta.modified().ok().and_then(|m| jiff::Timestamp::try_from(m).ok()).map(|t| time::iso(t.as_millisecond()));
            MemoryFileInfo { kind: kind_of(&rel), size: meta.len() as f64, chars: text.map(|t| t.chars().count() as f64), modified, path: rel }
        };
        found.into_iter().map(info).collect()
    }
}

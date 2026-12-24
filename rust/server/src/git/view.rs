//! The Changes tab: what git says of a task's folder, and what the user does to it.

use std::collections::HashSet;
use std::path::Path;

use super::base::changes_dir;
use super::changes;
use super::run::{Git, LOCATION_VARS, MAX_OUTPUT, failed, git};
use crate::app::Inner;
use crate::contract::types::*;
use crate::error::{Res, conflict, invalid};
use crate::platform::text::{cut, some};

const MAX_DIFF: usize = 4 * 1024 * 1024;
const MAX_FILES: usize = 5000;
const MAX_COMMITS: usize = 300;
const BASE_COMMITS: usize = 30;
const DIFF: [&str; 4] = ["--no-color", "--no-ext-diff", "--src-prefix=a/", "--dst-prefix=b/"];

/// What git answered, and whether that was all text.
pub struct Out {
    pub code: i32,
    pub bytes: Vec<u8>,
    pub stderr: String,
    pub truncated: bool,
}
impl Out {
    pub fn ok(&self) -> bool {
        self.code == 0
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }
}

/// Runs git for a tab: in this folder's own repository, without taking its locks and with paths as they are.
pub async fn run(g: Git<'_>, args: &[&str], stdin: Option<&str>, max: usize) -> Res<Out> {
    let all = [&["-c", "core.quotePath=false"], args].concat();
    let mut p = LOCATION_VARS.iter().fold(g.command(&all), |p, name| p.without(name)).env("GIT_OPTIONAL_LOCKS", "0").env("GIT_EDITOR", "true");
    if let Some(text) = stdin {
        p = p.stdin(text);
    }
    let (code, (bytes, truncated), stderr) = p.bytes(max).await.map_err(failed)?;
    Ok(Out { code, bytes, stderr, truncated })
}
async fn said(g: Git<'_>, args: &[&str], stdin: Option<&str>) -> Res<String> {
    let out = run(g, args, stdin, MAX_OUTPUT).await?;
    if out.ok() { Ok(out.text()) } else { Err(refused(&out)) }
}
fn refused(out: &Out) -> crate::error::Error {
    let why = some(&out.stderr).or_else(|| some(&out.text())).unwrap_or_else(|| "git failed".into());
    conflict(ConflictReason::GitRefused, why)
}

pub struct Repo {
    pub top: String,
    /// The project's folder in the repository, with its slash, when it isn't the whole of it.
    pub folder: Option<String>,
    dir: String,
    task: Task,
    project: Project,
}
pub async fn repo_of(app: &Inner, id: &str) -> Res<Option<Repo>> {
    let at = changes_dir(app, id)?;
    let out = run(git(app, &at.dir), &["rev-parse", "--show-toplevel", "--show-prefix"], None, MAX_OUTPUT).await?;
    if !out.ok() {
        return Ok(None);
    }
    let text = out.text();
    let mut lines = text.lines();
    let top = lines.next().unwrap_or_default().to_owned();
    let folder = lines.next().filter(|l| !l.is_empty()).map(str::to_owned);
    Ok(Some(Repo { top, folder, dir: at.dir, task: at.task, project: at.project }))
}
pub async fn need(app: &Inner, id: &str) -> Res<Repo> {
    repo_of(app, id).await?.ok_or_else(|| invalid("repository", "not a git repository"))
}

pub fn bad_path(p: &str) -> Option<String> {
    (p.is_empty() || p.starts_with('/') || p.split('/').any(|c| c == "..")).then(|| format!("not a path in the repository: {p}"))
}
pub fn outside(p: &str, folder: &str) -> Option<String> {
    (!p.starts_with(folder) && p != folder.trim_end_matches('/')).then(|| format!("{p} isn't in the project's folder ({folder})"))
}
fn bad_rev(rev: &str) -> Res<()> {
    if (4..=64).contains(&rev.len()) && rev.bytes().all(|b| b.is_ascii_hexdigit()) { Ok(()) } else { Err(invalid("rev", format!("not a commit hash: {rev}"))) }
}
impl Repo {
    fn check(&self, paths: &[String]) -> Res<()> {
        let bad = paths.iter().find_map(|p| bad_path(p).or_else(|| outside(p, self.folder.as_deref()?)));
        bad.map_or(Ok(()), |why| Err(invalid("paths", why)))
    }
    fn whole(&self, what: &str) -> Res<()> {
        let Some(folder) = &self.folder else { return Ok(()) };
        let why = format!(
            "{what} would act on the whole repository at {}, and the project's folder is only its {folder} folder: do it in a terminal there",
            self.top
        );
        Err(conflict(ConflictReason::WholeRepository, why))
    }
    /// These paths, or all of the project's when there are none.
    fn or_all<'a>(&'a self, paths: &'a [String]) -> Vec<&'a str> {
        match &self.folder {
            Some(folder) if paths.is_empty() => vec![folder],
            _ => paths.iter().map(String::as_str).collect(),
        }
    }
    pub fn scope(&self) -> Vec<&str> {
        std::iter::once("--").chain(self.folder.as_deref()).collect()
    }
}
fn with_paths<'a>(args: &[&'a str], paths: &[&'a str]) -> Vec<&'a str> {
    [&["--literal-pathspecs"], args, &["--"], paths].concat()
}

#[derive(Debug, Default, PartialEq)]
struct Status {
    head: Option<String>,
    branch: Option<String>,
    upstream: Option<String>,
    ahead: i64,
    behind: i64,
    files: Vec<GitFile>,
    truncated: bool,
}
fn parse_status(out: &str) -> Status {
    let mut st = Status::default();
    let mut records = out.split('\0');
    while let Some(record) = records.next() {
        if let Some(header) = record.strip_prefix("# ") {
            match header.split_once(' ').unwrap_or((header, "")) {
                ("branch.oid", v) if v != "(initial)" => st.head = Some(v.into()),
                ("branch.head", v) if v != "(detached)" => st.branch = Some(v.into()),
                ("branch.upstream", v) => st.upstream = Some(v.into()),
                ("branch.ab", v) => {
                    for n in v.split(' ') {
                        if let Some(n) = n.strip_prefix('+') {
                            st.ahead = n.parse().unwrap_or(0);
                        } else if let Some(n) = n.strip_prefix('-') {
                            st.behind = n.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let mut orig = None;
        let (xy, path) = match record.as_bytes().first() {
            Some(kind @ (b'1' | b'2' | b'u')) => {
                let fields = match kind {
                    b'1' => 9,
                    b'2' => 10,
                    _ => 11,
                };
                let parts: Vec<&str> = record.splitn(fields, ' ').collect();
                let [_, xy, .., path] = parts[..] else { continue };
                if *kind == b'2' {
                    orig = records.next().map(str::to_owned);
                }
                (xy, path)
            }
            Some(b'?') => ("??", record.get(2..).unwrap_or_default()),
            _ => continue,
        };
        if st.files.len() >= MAX_FILES {
            st.truncated = true;
            continue;
        }
        let mut sides = xy.chars().map(|c| if c == '.' { ' ' } else { c }.to_string());
        let mut side = || sides.next().unwrap_or_else(|| " ".into());
        st.files.push(GitFile { path: path.into(), orig_path: orig, x: side(), y: side() });
    }
    st
}

#[allow(clippy::cast_precision_loss)] // The contract's times are numbers.
fn seconds(s: &str) -> f64 {
    s.parse::<i64>().unwrap_or(0) as f64
}
fn parse_log(out: &str, on_branch: bool, unpushed: &HashSet<&str>) -> Vec<GitCommit> {
    let commit = |l: &str| {
        let [sha, author, time, subject] = l.splitn(4, '\x1f').collect::<Vec<_>>()[..] else { return None };
        Some(GitCommit { sha: sha.into(), author: author.into(), time: seconds(time), subject: subject.into(), on_branch, unpushed: unpushed.contains(sha) })
    };
    out.lines().filter_map(commit).collect()
}

async fn commits(g: Git<'_>, start: Option<&str>, upstream: bool, folder: Option<&str>) -> Res<Vec<GitCommit>> {
    let unpushed =
        if upstream { run(g, &["rev-list", "-n", &MAX_COMMITS.to_string(), "@{upstream}..HEAD"], None, MAX_OUTPUT).await?.text() } else { String::new() };
    let unpushed = unpushed.lines().collect();
    let log = async |range: &str, n: usize| {
        let n = n.to_string();
        let args = ["--literal-pathspecs", "log", "--no-show-signature", "--format=%H%x1f%an%x1f%at%x1f%s", "-n", &n, range, "--"];
        let out = run(g, &[&args[..], folder.as_slice()].concat(), None, MAX_OUTPUT).await?;
        Ok::<_, crate::error::Error>(if out.ok() { out.text() } else { String::new() })
    };
    let Some(start) = start else { return Ok(parse_log(&log("HEAD", MAX_COMMITS).await?, false, &unpushed)) };
    let mut all = parse_log(&log(&format!("{start}..HEAD"), MAX_COMMITS).await?, true, &unpushed);
    all.extend(parse_log(&log(start, BASE_COMMITS).await?, false, &unpushed));
    Ok(all)
}

fn parse_stashes(out: &str) -> Vec<GitStash> {
    let stash = |(index, l): (usize, &str)| {
        let [sha, time, subject] = l.splitn(3, '\x1f').collect::<Vec<_>>()[..] else { return None };
        Some(GitStash { index: index.try_into().ok()?, sha: sha.into(), time: seconds(time), subject: subject.into() })
    };
    out.lines().enumerate().filter_map(stash).collect()
}

async fn state(g: Git<'_>) -> Option<RepoState> {
    let dir = g.says(&["rev-parse", "--absolute-git-dir"]).await?;
    let states = [
        ("rebase-merge", RepoState::Rebasing),
        ("rebase-apply", RepoState::Rebasing),
        ("MERGE_HEAD", RepoState::Merging),
        ("CHERRY_PICK_HEAD", RepoState::CherryPicking),
        ("REVERT_HEAD", RepoState::Reverting),
    ];
    states.into_iter().find(|(file, _)| Path::new(&dir).join(file).exists()).map(|(_, state)| state)
}

pub async fn status(app: &Inner, id: &str) -> Res<GitStatus> {
    let Some(repo) = repo_of(app, id).await? else {
        return Ok(GitStatus { reason: Some("not a git repository".into()), ..GitStatus::default() });
    };
    let g = git(app, &repo.top);
    let args = ["--literal-pathspecs", "status", "--porcelain=v2", "-z", "--branch", "--untracked-files=all"];
    let st = parse_status(&said(g, &[&args[..], &repo.scope()].concat(), None).await?);
    let base = changes::base_of(git(app, &repo.dir), &repo.task, Some(&repo.project)).await?;
    let folder = repo.folder.as_deref();
    let list = if st.head.is_some() { commits(g, base.start.as_deref(), st.upstream.is_some(), folder).await? } else { vec![] };
    let stashes = if folder.is_some() {
        vec![]
    } else {
        parse_stashes(&run(g, &["stash", "list", "--no-show-signature", "--format=%H%x1f%ct%x1f%gs"], None, MAX_OUTPUT).await?.text())
    };
    Ok(GitStatus {
        available: true,
        reason: None,
        state: state(g).await,
        head: st.head,
        branch: st.branch,
        upstream: st.upstream,
        ahead: Some(st.ahead),
        behind: Some(st.behind),
        base: base.base,
        merge_base: base.start,
        files: Some(st.files),
        truncated: Some(st.truncated),
        commits: Some(list),
        stashes: Some(stashes),
        dir: Some(repo.top),
        folder: repo.folder,
    })
}

pub async fn diff(app: &Inner, p: &GitDiffPayload) -> Res<GitFileDiff> {
    let repo = need(app, &p.id).await?;
    repo.check(std::slice::from_ref(&p.path))?;
    let untracked = p.untracked.unwrap_or(false);
    let mut args = [&["--literal-pathspecs", "diff"], &DIFF[..]].concat();
    if untracked {
        args.extend(["--no-index", "--", "/dev/null", &p.path]);
    } else {
        args.push("--no-renames");
        args.extend(p.staged.unwrap_or(false).then_some("--cached"));
        args.extend(["--", &p.path]);
    }
    let out = run(git(app, &repo.top), &args, None, MAX_DIFF + 1).await?;
    if !out.ok() && !(untracked && !out.bytes.is_empty()) {
        return Err(refused(&out));
    }
    Ok(match String::from_utf8(out.bytes) {
        _ if out.truncated => GitFileDiff { too_large: Some(true), ..GitFileDiff::default() },
        Ok(patch) => GitFileDiff { patch, ..GitFileDiff::default() },
        Err(e) => {
            let preview = String::from_utf8_lossy(e.as_bytes()).into_owned();
            GitFileDiff { not_utf8: Some(true), preview: Some(preview), ..GitFileDiff::default() }
        }
    })
}

/// A commit with its patch, or a stash's patch.
pub async fn show(app: &Inner, p: &GitShowPayload) -> Res<GitShown> {
    let rev = p.rev.as_str();
    bad_rev(rev)?;
    let repo = need(app, &p.id).await?;
    let g = git(app, &repo.top);
    if p.stash.unwrap_or(false) {
        let args = |untracked: &[&'static str]| [&["stash", "show", "-p"], untracked, &DIFF[..], &[rev]].concat();
        let mut out = run(g, &args(&["--include-untracked"]), None, MAX_OUTPUT).await?;
        if !out.ok() {
            out = run(g, &args(&[]), None, MAX_OUTPUT).await?;
        }
        if !out.ok() {
            return Err(conflict(ConflictReason::GitRefused, out.stderr.trim()));
        }
        return Ok(GitShown { patch: cut(&out.text(), MAX_DIFF), ..GitShown::default() });
    }
    let about = said(g, &["show", "-s", "--no-show-signature", "--format=%H%x1f%an%x1f%ae%x1f%at%x1f%B", rev, "--"], None).await?;
    let [sha, author, email, time, message] = about.splitn(5, '\x1f').collect::<Vec<_>>()[..] else {
        return Err(conflict(ConflictReason::GitRefused, format!("can't read commit {rev}")));
    };
    let args = [&["show", "--format=", "--no-show-signature", "-M", "-m", "--first-parent"], &DIFF[..], &[rev, "--"]].concat();
    let patch = cut(&said(g, &args, None).await?, MAX_DIFF);
    let text = |s: &str| Some(s.to_owned());
    Ok(GitShown { sha: text(sha), author: text(author), email: text(email), time: Some(seconds(time)), message: text(message.trim_end()), patch })
}

pub async fn stage(app: &Inner, id: &str, paths: &[String]) -> Res<()> {
    let repo = need(app, id).await?;
    repo.check(paths)?;
    said(git(app, &repo.top), &with_paths(&["add", "-A"], &repo.or_all(paths)), None).await.map(drop)
}

async fn has_head(g: Git<'_>) -> bool {
    g.commit("HEAD").await.is_some()
}

pub async fn unstage(app: &Inner, id: &str, paths: &[String]) -> Res<()> {
    let repo = need(app, id).await?;
    repo.check(paths)?;
    let (g, mut paths) = (git(app, &repo.top), repo.or_all(paths));
    if has_head(g).await {
        return said(g, &with_paths(&["reset", "-q", "HEAD"], &paths), None).await.map(drop);
    }
    if paths.is_empty() {
        paths.push(".");
    }
    said(g, &with_paths(&["rm", "-r", "-q", "--cached", "--ignore-unmatch"], &paths), None).await.map(drop)
}

pub async fn discard(app: &Inner, p: &GitDiscardPayload) -> Res<()> {
    if p.paths.is_empty() {
        return Err(invalid("paths", "no files to discard"));
    }
    let repo = need(app, &p.id).await?;
    repo.check(&p.paths)?;
    if let Some(folder) = p.paths.iter().find(|f| Path::new(&repo.top).join(f).is_dir()) {
        return Err(invalid("paths", format!("{folder} is a folder: discard its files")));
    }
    let (g, staged) = (git(app, &repo.top), p.staged.unwrap_or(false));
    let paths: Vec<&str> = p.paths.iter().map(String::as_str).collect();
    let listed = async |args: &[&str]| {
        let out = said(g, &with_paths(args, &paths), None).await?;
        let have: HashSet<&str> = out.split('\0').collect();
        Ok::<Vec<&str>, crate::error::Error>(paths.iter().copied().filter(|p| have.contains(p)).collect())
    };
    let in_index = listed(&["ls-files", "-z"]).await?;
    let in_head = if staged && has_head(g).await { listed(&["ls-tree", "-r", "-z", "--name-only", "HEAD"]).await? } else { vec![] };
    let untracked: Vec<&str> = paths.iter().copied().filter(|p| !in_index.contains(p) && !in_head.contains(p)).collect();
    let mut work: Vec<(&[&str], Vec<&str>)> = vec![];
    if staged {
        let added = in_index.into_iter().filter(|p| !in_head.contains(p)).collect();
        work.push((&["restore", "--source=HEAD", "--staged", "--worktree"], in_head));
        work.push((&["rm", "-q", "-f"], added));
    } else {
        work.push((&["restore", "--worktree"], in_index));
    }
    work.push((&["clean", "-f", "-q"], untracked));
    for (args, paths) in work.into_iter().filter(|(_, paths)| !paths.is_empty()) {
        said(g, &with_paths(args, &paths), None).await?;
    }
    Ok(())
}

/// The files a patch is about, a rename's both.
fn numstat_paths(out: &str) -> Vec<String> {
    let (mut paths, mut records) = (vec![], out.split('\0'));
    while let Some(record) = records.next() {
        match record.splitn(3, '\t').nth(2) {
            Some("") => paths.extend(records.by_ref().take(2).map(str::to_owned)),
            Some(path) => paths.push(path.to_owned()),
            None => {}
        }
    }
    paths
}

pub async fn apply(app: &Inner, p: &GitApplyPayload) -> Res<()> {
    let repo = need(app, &p.id).await?;
    let g = git(app, &repo.top);
    if repo.folder.is_some() {
        repo.check(&numstat_paths(&said(g, &["apply", "--numstat", "-z", "-"], Some(&p.patch)).await?))?;
    }
    let mut args = vec!["apply", "--whitespace=nowarn"];
    args.extend(p.cached.unwrap_or(false).then_some("--cached"));
    args.extend(p.reverse.unwrap_or(false).then_some("-R"));
    args.push("-");
    said(g, &args, Some(&p.patch)).await.map(drop)
}

pub async fn commit(app: &Inner, p: &GitCommitPayload) -> Res<String> {
    let (amend, reword) = (p.amend.unwrap_or(false), p.reword.unwrap_or(false));
    let repo = need(app, &p.id).await?;
    let (g, top) = (git(app, &repo.top), &repo.top);
    if amend || reword {
        repo.whole("Changing the last commit")?;
    }
    if let Some(folder) = &repo.folder {
        let not = format!(":(exclude,top,literal){folder}");
        let outside = said(g, &["diff", "--cached", "--name-only", "-z", "--", ":(top)", &not], None).await?;
        if let Some(file) = outside.split('\0').find(|p| !p.is_empty()) {
            let why = format!(
                "{file} is staged too, and isn't in the project's folder ({folder}): unstage what's outside it in a terminal at {top}, or commit it there"
            );
            return Err(conflict(ConflictReason::GitRefused, why));
        }
    }
    let message = some(&p.message);
    if message.is_none() && (!amend || reword) {
        return Err(invalid("message", "the commit needs a message"));
    }
    let mut args = vec!["commit", "-q"];
    if reword {
        args.extend(["--amend", "--only", "--allow-empty"]);
    } else if amend {
        args.push("--amend");
    }
    args.extend(if message.is_some() { &["-F", "-"][..] } else { &["--no-edit"] });
    said(g, &args, message.as_deref()).await?;
    Ok(said(g, &["rev-parse", "HEAD"], None).await?.trim().to_owned())
}

pub async fn stash(app: &Inner, p: &GitStashPayload) -> Res<String> {
    let repo = need(app, &p.id).await?;
    repo.whole("Stashing")?;
    let g = git(app, &repo.top);
    if p.action == GitStashAction::Push {
        let mut args = vec!["stash", "push"];
        args.extend(match p.mode.unwrap_or_default() {
            GitStashMode::All => &["--include-untracked"][..],
            GitStashMode::Staged => &["--staged"],
            GitStashMode::Unstaged => &["--keep-index", "--include-untracked"],
        });
        let message = p.message.as_deref().and_then(some);
        args.extend(message.as_deref().into_iter().flat_map(|m| ["-m", m]));
        return Ok(said(g, &args, None).await?.trim().to_owned());
    }
    let (Some(index), Some(sha)) = (p.index, &p.sha) else { return Err(invalid("index", "which stash?")) };
    if index < 0 {
        return Err(invalid("index", format!("not a stash: {index}")));
    }
    let name = format!("stash@{{{index}}}");
    if g.says(&["rev-parse", "-q", "--verify", &name]).await.as_ref() != Some(sha) {
        return Err(conflict(ConflictReason::ChangedMeanwhile, "the stashes have changed: refresh and try again"));
    }
    Ok(said(g, &["stash", p.action.as_str(), "-q", &name], None).await?.trim().to_owned())
}

pub async fn reset(app: &Inner, p: &GitResetPayload) -> Res<()> {
    bad_rev(&p.rev)?;
    let repo = need(app, &p.id).await?;
    repo.whole("Resetting")?;
    let (mode, to) = (format!("--{}", p.mode.as_str()), format!("{}^{{commit}}", p.rev));
    said(git(app, &repo.top), &["reset", "-q", &mode, &to], None).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_porcelain_status_is_read() {
        let out = [
            "# branch.oid abc",
            "# branch.head main",
            "# branch.upstream origin/main",
            "# branch.ab +2 -1",
            "1 .M N... 100644 100644 100644 a b src/a b.rs",
            "2 R. N... 100644 100644 100644 a b R100 new.rs",
            "old.rs",
            "u UU N... 1 2 3 4 a b c both.rs",
            "? new file",
            "",
        ]
        .join("\0");
        let st = parse_status(&out);
        assert_eq!(
            (st.head.as_deref(), st.branch.as_deref(), st.upstream.as_deref(), st.ahead, st.behind),
            (Some("abc"), Some("main"), Some("origin/main"), 2, 1)
        );
        let files: Vec<_> = st.files.iter().map(|f| (f.path.as_str(), f.orig_path.as_deref(), format!("{}{}", f.x, f.y))).collect();
        let want = [("src/a b.rs", None, " M"), ("new.rs", Some("old.rs"), "R "), ("both.rs", None, "UU"), ("new file", None, "??")];
        assert_eq!(files, want.map(|(p, o, xy)| (p, o, xy.to_owned())));
        assert_eq!(parse_status("# branch.oid (initial)\0# branch.head (detached)\0"), Status::default());
    }

    #[test]
    fn paths_and_hashes_are_checked() {
        assert!(bad_path("../a").is_some() && bad_path("/a").is_some() && bad_path("").is_some() && bad_path("a..b/c").is_none());
        assert!(outside("web/a", "web/").is_none() && outside("web", "web/").is_none() && outside("website", "web/").is_some());
        assert!(bad_rev("abc1").is_ok() && bad_rev("abc").is_err() && bad_rev("HEAD~1").is_err());
        assert_eq!(numstat_paths("1\t2\ta\t.rs\0-\t-\t\0old\0new\0"), ["a\t.rs", "old", "new"]);
    }
}

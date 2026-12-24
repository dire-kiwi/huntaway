//! What a branch follows on a remote: fetching it, and starting work from the newer of the two.

use super::run::{Git, Tried};
use crate::github::gh;
use crate::platform::text::{plural, secs, some};

#[derive(Clone, Debug, PartialEq)]
pub struct Upstream {
    pub remote: String,
    /// The branch there, as a ref.
    pub merge: String,
    /// Our copy of it, as a ref.
    pub tracking: String,
}
impl Upstream {
    pub fn name(&self) -> &str {
        let ref_ = &self.tracking;
        ref_.strip_prefix("refs/remotes/").or_else(|| ref_.strip_prefix("refs/heads/")).unwrap_or(ref_)
    }
}

/// The remote and branch that a name like `origin/x` stands for.
pub async fn remote_branch(g: Git<'_>, name: &str) -> Option<(String, String)> {
    let (remote, branch) = name.split_once('/').filter(|(r, b)| !r.is_empty() && !b.is_empty())?;
    g.remotes().await.iter().any(|r| r == remote).then(|| (remote.to_owned(), branch.to_owned()))
}

pub async fn upstream(g: Git<'_>, base: &str) -> Option<Upstream> {
    let local = format!("refs/heads/{base}");
    let has_local = g.commit(&local).await.is_some();
    if has_local {
        let config = async |key: &str| g.says(&["config", &format!("branch.{base}.{key}")]).await;
        if let (Some(remote), Some(merge)) = (config("remote").await, config("merge").await) {
            let tracking = g.says(&["for-each-ref", "--format=%(upstream)", &local]).await?;
            return Some(Upstream { remote, merge, tracking });
        }
    } else {
        if let Some((remote, branch)) = remote_branch(g, base).await {
            return Some(Upstream { remote, merge: format!("refs/heads/{branch}"), tracking: format!("refs/remotes/{base}") });
        }
        if base == "HEAD" || g.commit(base).await.is_some() {
            return None;
        }
    }
    let all = g.remotes().await;
    let remote = if all.iter().any(|r| r == "origin") { "origin".to_owned() } else { some(&all.join("\n")).filter(|_| all.len() == 1)? };
    let tracking = format!("refs/remotes/{remote}/{base}");
    if has_local && g.commit(&tracking).await.is_none() { None } else { Some(Upstream { remote, merge: local, tracking }) }
}

async fn fetch_from(g: Git<'_>, remote: &str, what: &str, account: Option<&str>, failed: &str, options: &[&str]) -> Tried<()> {
    let url = g.says(&["remote", "get-url", remote]).await;
    let env = match &url {
        Some(url) => gh::fetch_env(g.app, g.dir, account, url).await,
        None => vec![],
    };
    let args = [&["fetch", "--quiet", "--no-tags"], options, &[remote, what]].concat();
    match g.command(&args).envs(env).limit(secs(60)).run().await {
        Ok(out) if out.ok() => Ok(()),
        Ok(out) => Err(format!("{failed} failed: {}", out.stderr.trim())),
        Err(why) if why.contains("timed out") => Err(format!("git fetch {remote} timed out")),
        Err(why) => Err(format!("{failed} failed: {why}")),
    }
}

pub async fn fetch(g: Git<'_>, up: &Upstream, account: Option<&str>) -> Tried<()> {
    if up.remote == "." {
        return Ok(());
    }
    fetch_from(g, &up.remote, &format!("+{}:{}", up.merge, up.tracking), account, &format!("git fetch {}", up.remote), &[]).await
}
/// Fetches what a branch follows, and says what that is; nothing when it follows nothing.
pub async fn fetch_base(g: Git<'_>, base: &str, account: Option<&str>) -> Tried<Option<String>> {
    let Some(up) = upstream(g, base).await else { return Ok(None) };
    fetch(g, &up, account).await?;
    Ok(Some(up.name().to_owned()))
}
pub async fn fetch_commit(g: Git<'_>, remote: &str, sha: &str, account: Option<&str>) -> Tried<()> {
    if g.commit(sha).await.is_some() {
        return Ok(());
    }
    fetch_from(g, remote, sha, account, &format!("git fetch {remote} {sha}"), &["--no-write-fetch-head"]).await
}

/// What work on top of a branch is compared with: the branch, or what it follows when that has more.
pub async fn compare_ref(g: Git<'_>, base: &str) -> String {
    let Some(up) = upstream(g, base).await else { return base.to_owned() };
    let Some(theirs) = g.commit(&up.tracking).await else { return base.to_owned() };
    match g.commit(&format!("refs/heads/{base}")).await {
        Some(ours) if g.is_ancestor(&theirs, &ours).await => base.to_owned(),
        _ => up.name().to_owned(),
    }
}

/// Something to say in the task's thread.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub level: &'static str,
    pub text: String,
    pub detail: String,
}
impl Note {
    pub fn new(level: &'static str, text: impl Into<String>) -> Self {
        Self { level, text: text.into(), detail: String::new() }
    }
    pub fn with(self, detail: impl Into<String>) -> Self {
        Self { detail: detail.into(), ..self }
    }
}

#[derive(Debug)]
pub struct Start {
    pub rev: String,
    pub from: String,
    pub notes: Vec<Note>,
}

/// The newest commit of a base branch, after fetching what it follows. The branch here is brought up to it when that is
/// only a fast-forward.
pub async fn start_point(g: Git<'_>, base: &str, account: Option<&str>) -> Start {
    let mut notes = vec![];
    let here = |notes| Start { rev: base.to_owned(), from: base.to_owned(), notes };
    let Some(up) = upstream(g, base).await else { return here(notes) };
    let name = up.name().to_owned();
    if let Err(why) = fetch(g, &up, account).await {
        notes.push(Note::new("warning", format!("Could not fetch {name}; branching from the copy fetched before")).with(why));
    }
    let Some(theirs) = g.commit(&up.tracking).await else { return here(notes) };
    let local = format!("refs/heads/{base}");
    let Some(ours) = g.commit(&local).await else { return Start { rev: theirs, from: name, notes } };
    if g.is_ancestor(&theirs, &ours).await {
        return Start { rev: ours, from: base.to_owned(), notes };
    }
    let count = async |range: String| {
        let n = g.says(&["rev-list", "--count", &range]).await;
        n.and_then(|n| n.parse().ok()).map_or_else(|| "? commits".to_owned(), |n| plural(n, "commit"))
    };
    if !g.is_ancestor(&ours, &theirs).await {
        let n = count(format!("{theirs}..{ours}")).await;
        notes.push(Note::new("warning", format!("{base} has diverged from {name}; branching from {name}, without the {n} only {base} has")));
        return Start { rev: theirs, from: name, notes };
    }
    let n = count(format!("{ours}..{theirs}")).await;
    let pulled = match g.checked_out_in(&local).await {
        Some(dir) => super::run::git(g.app, &dir).out(&["merge", "--ff-only", "--quiet", &theirs]).await,
        None => g.out(&["update-ref", "-m", "huntaway: pull before worktree", &local, &theirs, &ours]).await,
    };
    match pulled {
        Ok(_) => {
            let new = n.replacen(' ', " new ", 1);
            notes.push(Note::new("info", format!("Pulled {base} from {name} ({new})")));
            Start { rev: theirs, from: base.to_owned(), notes }
        }
        Err(why) => {
            notes.push(Note::new("info", format!("Branching from {name}, {n} ahead of {base}, which couldn't be fast-forwarded")).with(why));
            Start { rev: theirs, from: name, notes }
        }
    }
}

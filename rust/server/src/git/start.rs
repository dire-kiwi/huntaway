//! What a task's branch starts from, when the task says: a branch, another task, a pull request or a commit.

use super::remote::{self, push_remote};
use super::run::{Git, Tried};
use super::stacks;
use super::upstream::{self, Note, fetch_commit, remote_branch};
use super::worktrees::{self, Setup};
use crate::contract::types::{Branch, Project, StartFrom, Task};
use crate::github::pulls;
use crate::platform::text::{head, some};
use crate::tasks::lanes::is_merged;
use crate::tasks::repo;
use crate::warn;

#[derive(Debug, Default)]
pub struct Picked {
    /// The branch the work lands on, when what it starts from says so.
    pub base: Option<String>,
    /// A commit to start from and its name; otherwise the newest of the base.
    pub commit: Option<(String, String)>,
    pub note: Option<Note>,
}
fn on(base: impl Into<String>, note: String) -> Picked {
    Picked { base: Some(base.into()), commit: None, note: Some(Note::new("info", note)) }
}

pub async fn project_base(g: Git<'_>, project: &Project) -> Option<String> {
    match project.base_branch.as_deref().and_then(some) {
        Some(base) => Some(base),
        None => g.current_branch().await,
    }
}

pub async fn pick(g: Git<'_>, task: &Task, project: &Project, from: &StartFrom, account: Option<&str>, setup: &Setup) -> Tried<Picked> {
    match from {
        StartFrom::Branch { branch } => of_branch(g, task, branch, account).await,
        StartFrom::Task { task_id } => of_task(g, task, project, task_id, setup).await,
        StartFrom::PullRequest { number, repo } => of_pull_request(g, project, *number, repo.as_deref(), account).await,
        StartFrom::Commit { commit } => of_commit(g, project, commit, account).await,
    }
}

async fn of_branch(g: Git<'_>, task: &Task, branch: &str, account: Option<&str>) -> Tried<Picked> {
    let from = |b: &str| on(b, format!("Starting from branch {b}"));
    let Some((remote, name)) = remote_branch(g, branch).await else { return Ok(from(branch)) };
    if g.commit(&format!("refs/heads/{branch}")).await.is_some() {
        return Ok(from(branch));
    }
    if upstream::upstream(g, &name).await.is_some_and(|up| up.remote == remote && up.merge == format!("refs/heads/{name}")) {
        return Ok(from(&name));
    }
    let up = upstream::upstream(g, branch).await.ok_or_else(|| format!("couldn't tell where {branch} is fetched from"))?;
    if let Err(why) = upstream::fetch(g, &up, account).await {
        warn!("worktrees", "task {}: fetching {branch}: {why}", task.id);
    }
    let tip = g.commit(&up.tracking).await.ok_or_else(|| format!("branch {branch} isn't in the repository (fetching it failed)"))?;
    let note = format!(
        "{branch} is on {remote}, which this task's pull request doesn't go to, so starting from its latest commit {}: this task's pull request targets the base branch, with its commits too",
        head(&tip, 12)
    );
    Ok(Picked { base: None, commit: Some((tip, branch.into())), note: Some(Note::new("info", note)) })
}

async fn of_task(g: Git<'_>, task: &Task, project: &Project, id: &str, setup: &Setup) -> Tried<Picked> {
    let other = g.app.read(|t| repo::get(t, id)).map_err(|e| e.text())?.ok_or("the task this one starts from was deleted")?;
    let key = &other.key;
    if is_merged(&other) {
        let base = g.app.read(|t| stacks::base(t, &other, Some(project))).map_err(|e| e.text())?;
        let note = format!("{key} is merged already, so starting from {}", base.as_deref().unwrap_or("the base branch"));
        return Ok(Picked { base, commit: None, note: Some(Note::new("info", note)) });
    }
    let branch = match other.branch {
        Some(branch) => branch,
        None if other.use_worktree => {
            worktrees::note(g.app, &task.id, &Note::new("info", format!("Setting up {key}'s worktree first, to start from its branch…")));
            let made = worktrees::setup_within(setup, id).await.map_err(|e| match e {
                crate::error::Error::NotFound { .. } => format!("setting up {key}'s worktree: the task this one starts from was deleted"),
                e => format!("setting up {key}'s worktree: {}", e.text()),
            })?;
            made.branch.ok_or_else(|| format!("{key} has no branch to start from"))?
        }
        None => return Err(format!("{key} has no branch to start from: it doesn't use a worktree")),
    };
    let note = format!("Lands after {key}: starting from its branch {branch}, which this task's pull request targets");
    Ok(on(branch, note))
}

async fn of_pull_request(g: Git<'_>, project: &Project, number: i64, named: Option<&str>, account: Option<&str>) -> Tried<Picked> {
    let base = project_base(g, project).await;
    let gh = remote::github(g.app, g.dir, base.as_deref()).await;
    let gh = gh.ok_or_else(|| format!("{} isn't on GitHub, so it has no pull request #{number}", project.repo_path))?;
    if let Some(named) = named.filter(|n| !n.eq_ignore_ascii_case(&gh.repo)) {
        return Err(format!("pull request #{number} is in {named}, not in the project's repository {}", gh.repo));
    }
    let cant = format!("couldn't read pull request #{number} of {} with gh", gh.repo);
    let pr = pulls::view(g.app, g.dir, account, &number.to_string(), Some(&gh.repo)).await.map_err(|e| format!("{cant}: {e}"))?.ok_or(cant)?;
    let (branch, base, oid) = (&pr.head_ref_name, &pr.base_ref_name, &pr.head_ref_oid);
    if branch.is_empty() || base.is_empty() || oid.is_empty() {
        return Err(format!("gh didn't say where pull request #{number} of {} is", gh.repo));
    }
    if pr.state == "MERGED" {
        return Ok(on(base, format!("Pull request #{number} is merged already, so starting from its base {base}")));
    }
    let ours = !pr.is_cross_repository;
    let follows = |up: upstream::Upstream| up.remote == gh.remote && up.merge == format!("refs/heads/{branch}");
    if pr.state == "OPEN" && ours && upstream::upstream(g, branch).await.is_some_and(follows) {
        return Ok(on(branch, format!("Starting from pull request #{number}'s branch {branch}, which this task's pull request targets")));
    }
    fetch_commit(g, &gh.remote, oid, account).await.map_err(|e| format!("fetching pull request #{number}'s head {oid}: {e}"))?;
    let why = match (pr.state.as_str(), ours) {
        ("OPEN", true) => format!("has its branch on {}, which {branch} alone doesn't follow here", gh.remote),
        ("OPEN", false) => "is from a fork".into(),
        _ => "is closed".into(),
    };
    let note = format!(
        "Pull request #{number} {why}, so starting from its head commit {} on top of {base}: this task's pull request targets {base}, with its commits too",
        head(oid, 12)
    );
    Ok(Picked { base: Some(base.clone()), commit: Some((oid.clone(), format!("pull request #{number}"))), note: Some(Note::new("info", note)) })
}

async fn of_commit(g: Git<'_>, project: &Project, sha: &str, account: Option<&str>) -> Tried<Picked> {
    let found = match g.commit(sha).await {
        Some(found) => found,
        None => {
            let base = project_base(g, project).await;
            let remote = push_remote(g.app, g.dir, base.as_deref()).await.filter(|_| sha.len() == 40);
            let (remote, _) = remote.ok_or_else(|| format!("commit {sha} isn't in the repository (give its full SHA to fetch it)"))?;
            fetch_commit(g, &remote, sha, account).await.map_err(|e| format!("fetching commit {sha}: {e}"))?;
            g.commit(sha).await.ok_or_else(|| format!("commit {sha} isn't in the repository"))?
        }
    };
    let short = head(&found, 12).to_owned();
    let note = Note::new("info", format!("Starting from commit {short}"));
    Ok(Picked { base: None, commit: Some((found, short)), note: Some(note) })
}

/// The branches a task can start from, the last changed first; one on a remote only when there is none of its name here.
pub async fn branches(g: Git<'_>) -> Vec<Branch> {
    let args = ["for-each-ref", "--sort=-committerdate", "--count=400", "--format=%(refname)", "refs/heads", "refs/remotes"];
    let listed = g.ok(&args).await.unwrap_or_default();
    let local: Vec<&str> = listed.lines().filter_map(|r| r.trim().strip_prefix("refs/heads/")).collect();
    let branch = |r: &str| {
        if let Some(name) = r.strip_prefix("refs/heads/") {
            return Some(Branch { name: name.into(), remote: false });
        }
        let name = r.strip_prefix("refs/remotes/")?;
        let (_, own) = name.split_once('/')?;
        (own != "HEAD" && !local.contains(&own)).then(|| Branch { name: name.into(), remote: true })
    };
    listed.lines().filter_map(|r| branch(r.trim())).take(200).collect()
}

/// Tells `gh pr create` which branch a pull request goes to, when it isn't the project's own base.
pub async fn set_merge_base(g: Git<'_>, branch: &str, base: Option<&str>, main: Option<&str>) {
    let key = format!("branch.{branch}.gh-merge-base");
    match base.filter(|b| Some(*b) != main) {
        Some(base) => g.holds(&["config", &key, base]).await,
        None => g.holds(&["config", "--unset", &key]).await,
    };
}

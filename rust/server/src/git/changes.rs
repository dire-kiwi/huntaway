//! What a task changed: where its own work starts, and the diff from there.

use super::run::{Git, git};
use super::stacks;
use super::upstream::compare_ref;
use crate::contract::types::{DiffResult, Project, StartFrom, Task, WorktreeState};
use crate::error::Res;
use crate::git::run::failed;
use crate::platform::text::cut;

/// Keeps the commit a task started from, for when what it started from is rebased or gone.
pub fn start_ref(task: &str) -> String {
    format!("refs/huntaway/start/{task}")
}
pub async fn forget_start(g: Git<'_>, task: &str) {
    g.holds(&["update-ref", "-d", &start_ref(task)]).await;
}

/// Moves that ref on to the newest commit of its base that the task's branch has.
pub async fn keep_start(g: Git<'_>, task: &Task, head: &str) {
    let kept = start_ref(&task.id);
    let (Some(at), Some(base)) = (g.commit(&kept).await, &task.base_branch) else { return };
    let Some(taken) = g.merge_base(&compare_ref(g, base).await, head).await else { return };
    if taken != at && g.is_ancestor(&at, &taken).await {
        g.holds(&["update-ref", &kept, &taken, &at]).await;
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChangesBase {
    pub base: Option<String>,
    pub start: Option<String>,
}

pub async fn base_at(g: Git<'_>, task: &Task, project: Option<&Project>, head: &str) -> Res<ChangesBase> {
    let base = g.app.read(|t| stacks::base(t, task, project))?;
    let mut from = vec![];
    if let Some(base) = &base {
        from.push(compare_ref(g, base).await);
    }
    match &task.start_from {
        Some(StartFrom::Task { .. }) => {
            if let Some(own) = task.base_branch.as_ref().filter(|b| Some(*b) != base.as_ref()) {
                from.push(compare_ref(g, own).await);
            }
        }
        Some(StartFrom::Commit { commit }) => from.push(commit.clone()),
        _ => {}
    }
    if task.start_from.is_some() {
        keep_start(g, task, head).await;
        let kept = start_ref(&task.id);
        if g.commit(&kept).await.is_some() {
            from.push(kept);
        }
    }
    let mut start: Option<String> = None;
    for rev in from {
        let Some(at) = g.merge_base(&rev, head).await else { continue };
        let newer = match &start {
            Some(start) => g.is_ancestor(start, &at).await,
            None => true,
        };
        if newer {
            start = Some(at);
        }
    }
    Ok(ChangesBase { base, start })
}

/// Where a task's own work starts, in its worktree.
pub async fn base_of(g: Git<'_>, task: &Task, project: Option<&Project>) -> Res<ChangesBase> {
    if task.worktree_state != WorktreeState::Ready {
        return Ok(ChangesBase { base: g.app.read(|t| stacks::base(t, task, project))?, start: None });
    }
    base_at(g, task, project, "HEAD").await
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkScope {
    /// What the task's work is told apart from.
    pub from: Option<String>,
    /// Whether that isn't simply where it left its base branch.
    pub own_start: bool,
}
pub async fn work_scope(g: Git<'_>, task: &Task, project: Option<&Project>) -> Res<WorkScope> {
    let base = match g.app.read(|t| stacks::base(t, task, project))? {
        Some(base) => Some(compare_ref(g, &base).await),
        None => None,
    };
    let start = if task.start_from.is_some() { base_of(g, task, project).await?.start } else { None };
    let Some(start) = start else { return Ok(WorkScope { from: base, own_start: false }) };
    let left = match &base {
        Some(base) => g.merge_base(base, "HEAD").await,
        None => None,
    };
    Ok(WorkScope { own_start: left.as_ref() != Some(&start), from: Some(start) })
}

const PATCH_LIMIT: usize = 2_000_000;
const DIFF: [&str; 3] = ["diff", "--no-color", "--no-ext-diff"];
const PATCH: [&str; 5] = ["diff", "--no-color", "--no-ext-diff", "--src-prefix=a/", "--dst-prefix=b/"];
/// How many files git doesn't know yet are shown whole.
const UNTRACKED_DIFFS: usize = 50;

async fn said(g: Git<'_>, args: &[&[&str]]) -> Res<String> {
    Ok(g.run(&args.concat()).await?.stdout)
}

/// What a worktree's files are, compared with where its work started.
pub async fn of_dir(g: Git<'_>, task: &Task, project: Option<&Project>) -> Res<DiffResult> {
    let ChangesBase { base, start } = base_of(g, task, project).await?;
    let from = start.as_deref().unwrap_or("HEAD");
    let place = g.run(&["rev-parse", "--show-toplevel", "--show-prefix"]).await?;
    let mut place = if place.ok() { place.stdout } else { String::new() };
    place.push('\n');
    let mut lines = place.lines();
    let top = lines.next().filter(|t| !t.is_empty()).unwrap_or(g.dir);
    let scope: &[&str] = if lines.next().unwrap_or_default().is_empty() { &[] } else { &["--", "."] };
    let stat = said(g, &[&DIFF, &["--stat=200", from], scope]).await?;
    let mut patch = said(g, &[&PATCH, &[from], scope]).await?;
    let listed = g.ok(&["ls-files", "-z", "--others", "--exclude-standard", "--full-name"]).await?;
    let untracked: Vec<String> = listed.split('\0').filter(|f| !f.is_empty()).map(str::to_owned).collect();
    let at_top = git(g.app, top);
    for f in untracked.iter().take(UNTRACKED_DIFFS) {
        patch += &said(at_top, &[&PATCH, &["--no-index", "--", "/dev/null", f]]).await?;
    }
    let commits = match &start {
        Some(start) => said(g, &[&["log", "--oneline", &format!("{start}..HEAD")]]).await?,
        None => String::new(),
    };
    Ok(DiffResult {
        available: true,
        dir: Some(g.dir.into()),
        base,
        merge_base: start,
        commits: Some(commits),
        stat: Some(stat),
        patch: Some(cut(&patch, PATCH_LIMIT)),
        untracked: Some(untracked),
        ..DiffResult::default()
    })
}

/// The same of a branch whose worktree is gone.
pub async fn of_branch(g: Git<'_>, task: &Task, project: Option<&Project>) -> Res<DiffResult> {
    let none = |reason: String| DiffResult { reason: Some(reason), ..DiffResult::default() };
    let Some(branch) = task.branch.as_deref().filter(|b| !b.is_empty()) else { return Ok(none("the task has no worktree or branch".into())) };
    let head = format!("refs/heads/{branch}");
    if !g.run(&["rev-parse", "--verify", "--quiet", &head]).await.map_err(|e| failed(e.text()))?.ok() {
        return Ok(none(format!("the task has no worktree, and its branch {branch} is gone")));
    }
    let ChangesBase { base, start } = base_at(g, task, project, &head).await?;
    let from = start.as_deref().unwrap_or(&head);
    let commits = match &start {
        Some(start) => said(g, &[&["log", "--oneline", &format!("{start}..{head}")]]).await?,
        None => String::new(),
    };
    Ok(DiffResult {
        available: true,
        dir: Some(g.dir.into()),
        stat: Some(said(g, &[&DIFF, &["--stat=200", from, &head]]).await?),
        patch: Some(cut(&said(g, &[&PATCH, &[from, &head]]).await?, PATCH_LIMIT)),
        commits: Some(commits),
        untracked: Some(vec![]),
        branch: Some(branch.into()),
        base,
        merge_base: start,
        ..DiffResult::default()
    })
}
